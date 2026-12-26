use super::guard::{BlockedAddress, GuardedResolver, check_literal_address};
use super::nat64::Nat64Prefixes;
use super::runtime::FetchRuntime;
use reqwest::dns::Resolve;
use reqwest::header::HeaderMap;
use reqwest::redirect::{Action, Attempt, Policy};
use reqwest::{Client, Response, StatusCode};
use rustls::{ClientConfig, RootCertStore};
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;
use ui::{Lang, Text};
use url::Url;

const MAX_REDIRECTS: usize = 5;
const MAX_IDLE_CONNECTIONS: usize = 3;
const IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADERS: usize = 128;
const MAX_HEADERS_SIZE: u32 = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const FEED_TIMEOUT: Duration = Duration::from_secs(20);
const IMAGE_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "feedd";
const IMAGE_ACCEPT: &str = "image/avif,image/webp,image/png,image/svg+xml,image/*;q=0.8";
pub const FEED_LIMIT: u64 = 10 * 1024 * 1024;
pub const HOMEPAGE_LIMIT: u64 = 256 * 1024;
pub const FAVICON_LIMIT: u64 = 102_400;
pub const IMAGE_LIMIT: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conditional {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    NotModified,
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
        final_url: Url,
        content_type: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub bytes: Vec<u8>,
    pub final_url: Url,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Blocked,
    Timeout,
    Connect,
    HostNotFound,
    TooManyRedirects,
    Tls,
    Status(u16),
    TooLarge,
    NotFeed,
    InvalidXml,
    NoFeedFound,
    Internal,
}

const STATUS_PREFIX: &str = "status-";

const WITHOUT_STATUS: [FetchError; 11] = [
    FetchError::Blocked,
    FetchError::Timeout,
    FetchError::Connect,
    FetchError::HostNotFound,
    FetchError::TooManyRedirects,
    FetchError::Tls,
    FetchError::TooLarge,
    FetchError::NotFeed,
    FetchError::InvalidXml,
    FetchError::NoFeedFound,
    FetchError::Internal,
];

impl FetchError {
    pub fn code(&self) -> String {
        let code = match self {
            FetchError::Status(status) => return format!("{STATUS_PREFIX}{status}"),
            FetchError::Blocked => "blocked",
            FetchError::Timeout => "timeout",
            FetchError::Connect => "connect",
            FetchError::HostNotFound => "host-not-found",
            FetchError::TooManyRedirects => "too-many-redirects",
            FetchError::Tls => "tls",
            FetchError::TooLarge => "too-large",
            FetchError::NotFeed => "not-feed",
            FetchError::InvalidXml => "invalid-xml",
            FetchError::NoFeedFound => "no-feed-found",
            FetchError::Internal => "internal",
        };
        code.to_owned()
    }

    pub fn from_code(code: &str) -> Option<Self> {
        if let Some(status) = code.strip_prefix(STATUS_PREFIX) {
            return status.parse().ok().map(FetchError::Status);
        }
        WITHOUT_STATUS
            .into_iter()
            .find(|error| error.code() == code)
    }

    pub fn message(&self, lang: Lang) -> String {
        let text = match self {
            FetchError::Blocked => Text {
                en: "Address not allowed (private or local network)",
                zh: "位址不允許（私有或本機網路）",
            },
            FetchError::Timeout => Text {
                en: "Connection timed out",
                zh: "連線逾時",
            },
            FetchError::Connect => Text {
                en: "Could not connect",
                zh: "無法連線",
            },
            FetchError::HostNotFound => Text {
                en: "Host not found",
                zh: "找不到主機",
            },
            FetchError::TooManyRedirects => Text {
                en: "Too many redirects",
                zh: "重新導向次數過多",
            },
            FetchError::Tls => Text {
                en: "TLS error",
                zh: "TLS 錯誤",
            },
            FetchError::Status(status) => return status_message(*status, lang),
            FetchError::TooLarge => Text {
                en: "The content is too large",
                zh: "內容超過大小上限",
            },
            FetchError::NotFeed => Text {
                en: "Not an RSS or Atom feed",
                zh: "不是 RSS 或 Atom feed",
            },
            FetchError::InvalidXml => Text {
                en: "Could not parse the XML",
                zh: "無法解析 XML",
            },
            FetchError::NoFeedFound => Text {
                en: "No RSS or Atom feed found on the page",
                zh: "網頁裡找不到 RSS 或 Atom feed",
            },
            FetchError::Internal => Text {
                en: "Internal error while processing the feed",
                zh: "處理 feed 時發生內部錯誤",
            },
        };
        text.get(lang).to_owned()
    }
}

fn status_message(status: u16, lang: Lang) -> String {
    match lang {
        Lang::En => format!("The server answered HTTP {status}"),
        Lang::ZhHant => format!("伺服器回應 HTTP {status}"),
    }
}

impl From<reqwest::Error> for FetchError {
    fn from(error: reqwest::Error) -> Self {
        if caused_by::<BlockedAddress>(&error) {
            return FetchError::Blocked;
        }
        if error.is_timeout() {
            return FetchError::Timeout;
        }
        if error.is_dns() {
            return FetchError::HostNotFound;
        }
        if caused_by::<TooManyRedirects>(&error) {
            return FetchError::TooManyRedirects;
        }
        if caused_by::<rustls::Error>(&error) {
            return FetchError::Tls;
        }
        FetchError::Connect
    }
}

fn caused_by<T: Error + 'static>(error: &(dyn Error + 'static)) -> bool {
    if error.is::<T>() {
        return true;
    }
    let wrapped = error
        .downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::get_ref);
    if let Some(inner) = wrapped {
        return caused_by::<T>(inner);
    }
    error.source().is_some_and(caused_by::<T>)
}

#[derive(Debug)]
struct TooManyRedirects;

impl std::fmt::Display for TooManyRedirects {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("too many redirects")
    }
}

impl Error for TooManyRedirects {}

#[derive(Clone, Copy)]
enum Overflow {
    Reject,
    Truncate,
}

struct Request<'a> {
    url: &'a Url,
    conditional: Option<&'a Conditional>,
    accept: Option<&'a str>,
    referer: Option<&'a str>,
    limit: u64,
    overflow: Overflow,
    timeout: Duration,
}

impl Request<'_> {
    fn headers(&self) -> Vec<(&'static str, &str)> {
        let (etag, modified) = self.conditional.map_or((None, None), |conditional| {
            (
                conditional.etag.as_deref(),
                conditional.last_modified.as_deref(),
            )
        });
        [
            ("If-None-Match", etag),
            ("If-Modified-Since", modified),
            ("Accept", self.accept),
            ("Referer", self.referer),
        ]
        .into_iter()
        .filter_map(|(name, value)| value.map(|value| (name, value)))
        .collect()
    }

    fn is_conditional(&self) -> bool {
        self.conditional
            .is_some_and(|conditional| conditional != &Conditional::default())
    }
}

#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    runtime: Arc<FetchRuntime>,
    prefixes: Nat64Prefixes,
}

impl Fetcher {
    pub fn new() -> Self {
        Fetcher::with_prefixes(Nat64Prefixes::system())
    }

    fn with_prefixes(prefixes: Nat64Prefixes) -> Self {
        Fetcher::with_resolver(prefixes, GuardedResolver::system)
    }

    fn with_resolver<R: Resolve + 'static>(
        prefixes: Nat64Prefixes,
        guarded: impl FnOnce(Nat64Prefixes) -> R,
    ) -> Self {
        let resolver = guarded(prefixes.clone());
        Fetcher {
            client: client(resolver, prefixes.clone()),
            runtime: Arc::new(FetchRuntime::new()),
            prefixes,
        }
    }

    pub fn refresh_nat64_prefixes(&self) {
        self.prefixes.refresh();
    }

    pub fn get(
        &self,
        url: &Url,
        conditional: &Conditional,
        limit: u64,
    ) -> Result<Fetched, FetchError> {
        self.fetch(&Request {
            url,
            conditional: Some(conditional),
            accept: None,
            referer: None,
            limit,
            overflow: Overflow::Reject,
            timeout: FEED_TIMEOUT,
        })
    }

    pub fn get_prefix(&self, url: &Url, limit: u64) -> Result<Page, FetchError> {
        let fetched = self.fetch(&Request {
            url,
            conditional: None,
            accept: None,
            referer: None,
            limit,
            overflow: Overflow::Truncate,
            timeout: FEED_TIMEOUT,
        })?;
        into_page(fetched)
    }

    pub fn get_image(&self, url: &Url, referer: Option<&str>) -> Result<Vec<u8>, FetchError> {
        let fetched = self.fetch(&Request {
            url,
            conditional: None,
            accept: Some(IMAGE_ACCEPT),
            referer,
            limit: IMAGE_LIMIT,
            overflow: Overflow::Reject,
            timeout: IMAGE_TIMEOUT,
        })?;
        into_page(fetched).map(|page| page.bytes)
    }

    fn fetch(&self, request: &Request) -> Result<Fetched, FetchError> {
        self.runtime.block_on(self.fetch_async(request))
    }

    async fn fetch_async(&self, request: &Request<'_>) -> Result<Fetched, FetchError> {
        let response = self.send(request).await?;
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED && request.is_conditional() {
            return Ok(Fetched::NotModified);
        }
        if !status.is_success() {
            return Err(FetchError::Status(status.as_u16()));
        }
        Ok(Fetched::Body {
            etag: header_text(response.headers(), "etag"),
            last_modified: header_text(response.headers(), "last-modified"),
            content_type: header_text(response.headers(), "content-type"),
            final_url: response.url().clone(),
            bytes: read_body(response, request).await?,
        })
    }

    async fn send(&self, request: &Request<'_>) -> Result<Response, FetchError> {
        check_literal_address(request.url, &self.prefixes).map_err(|_| FetchError::Blocked)?;
        let mut call = self
            .client
            .get(request.url.clone())
            .timeout(request.timeout);
        for (name, value) in request.headers() {
            call = call.header(name, value);
        }
        Ok(call.send().await?)
    }
}

fn client(resolver: impl Resolve + 'static, prefixes: Nat64Prefixes) -> Client {
    Client::builder()
        .tls_backend_preconfigured(tls_config())
        .dns_resolver(resolver)
        .no_proxy()
        .redirect(Policy::custom(move |attempt| follow(attempt, &prefixes)))
        .referer(false)
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(IDLE_TIMEOUT)
        .pool_max_idle_per_host(MAX_IDLE_CONNECTIONS)
        .http1_max_headers(MAX_HEADERS)
        .http2_max_header_list_size(MAX_HEADERS_SIZE)
        .user_agent(USER_AGENT)
        .build()
        .expect("the client has a fixed configuration")
}

fn follow(attempt: Attempt, prefixes: &Nat64Prefixes) -> Action {
    if attempt.previous().len() > MAX_REDIRECTS {
        return attempt.error(TooManyRedirects);
    }
    match check_literal_address(attempt.url(), prefixes) {
        Ok(()) => attempt.follow(),
        Err(blocked) => attempt.error(blocked),
    }
}

fn tls_config() -> ClientConfig {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

fn into_page(fetched: Fetched) -> Result<Page, FetchError> {
    match fetched {
        Fetched::Body {
            bytes, final_url, ..
        } => Ok(Page { bytes, final_url }),
        Fetched::NotModified => Err(FetchError::Status(304)),
    }
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?;
    value.to_str().ok().map(str::to_owned)
}

async fn read_body(mut response: Response, request: &Request<'_>) -> Result<Vec<u8>, FetchError> {
    let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
    let reject = matches!(request.overflow, Overflow::Reject);
    if reject
        && response
            .content_length()
            .is_some_and(|length| length > request.limit)
    {
        return Err(FetchError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let room = limit - body.len();
        if chunk.len() > room && reject {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() == limit && !reject {
            break;
        }
    }
    Ok(body)
}

#[cfg(test)]
impl Fetcher {
    pub fn with_test_origin(origin: std::net::SocketAddr) -> Self {
        Fetcher::with_resolver(Nat64Prefixes::well_known_only(), |prefixes| {
            super::test_server::TestOriginResolver::new(origin, prefixes)
        })
    }

    pub fn without_discovery() -> Self {
        Fetcher::with_prefixes(Nat64Prefixes::well_known_only())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{
        FixedResolver, Reply, TestOriginResolver, TestServer, chunked_response, endless, redirect,
        response,
    };
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    const MODIFIED: &str = "Wed, 01 Jan 2025 00:00:00 GMT";

    fn conditional() -> Conditional {
        Conditional {
            etag: Some("\"v1\"".to_owned()),
            last_modified: Some(MODIFIED.to_owned()),
        }
    }

    fn body_of(length: u64) -> Vec<u8> {
        vec![b'x'; usize::try_from(length).unwrap()]
    }

    fn fetch_body(server: &TestServer, path: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        let fetched = server
            .fetcher()
            .get(&server.url(path), &Conditional::default(), limit)?;
        match fetched {
            Fetched::Body { bytes, .. } => Ok(bytes),
            Fetched::NotModified => panic!("unexpected 304"),
        }
    }

    fn sized_server(length: u64) -> TestServer {
        TestServer::start(move |request| match request.path.as_str() {
            "/chunked" => chunked_response("200 OK", &[], &body_of(length)),
            _ => response("200 OK", &[], &body_of(length)),
        })
    }

    fn two_hop_server() -> TestServer {
        let port = Arc::new(AtomicUsize::new(0));
        let shared = Arc::clone(&port);
        let server = TestServer::start(move |request| match request.path.as_str() {
            "/old" => redirect(&format!(
                "http://origin.test:{}/new",
                shared.load(Ordering::SeqCst)
            )),
            _ => response("200 OK", &[("Set-Cookie", "session=1")], b"moved"),
        });
        port.store(usize::from(server.address().port()), Ordering::SeqCst);
        server
    }

    fn wait_for_server_to_stop(sent: &AtomicUsize) {
        let mut previous = usize::MAX;
        while previous != sent.load(Ordering::SeqCst) {
            previous = sent.load(Ordering::SeqCst);
            thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    fn get_returns_body_validators_and_final_url() {
        let server = TestServer::start(|_| {
            response(
                "200 OK",
                &[("ETag", "\"v1\""), ("Last-Modified", MODIFIED)],
                b"<rss/>",
            )
        });
        let fetched = server
            .fetcher()
            .get(
                &server.url("/feed.xml"),
                &Conditional::default(),
                FEED_LIMIT,
            )
            .unwrap();
        let expected = Fetched::Body {
            bytes: b"<rss/>".to_vec(),
            etag: Some("\"v1\"".to_owned()),
            last_modified: Some(MODIFIED.to_owned()),
            final_url: server.url("/feed.xml"),
            content_type: None,
        };
        assert_eq!(fetched, expected);
    }

    #[test]
    fn get_reports_the_content_type_header() {
        let server = TestServer::start(|_| {
            response(
                "200 OK",
                &[("Content-Type", "application/rss+xml; charset=utf-8")],
                b"<rss/>",
            )
        });
        let fetched = server
            .fetcher()
            .get(&server.url("/"), &Conditional::default(), FEED_LIMIT)
            .unwrap();
        let Fetched::Body { content_type, .. } = fetched else {
            panic!("expected a body");
        };
        assert_eq!(
            content_type.as_deref(),
            Some("application/rss+xml; charset=utf-8")
        );
    }

    #[test]
    fn conditional_headers_are_sent_and_304_is_not_modified() {
        let server = TestServer::start(|_| response("304 Not Modified", &[], b""));
        let fetched = server
            .fetcher()
            .get(&server.url("/"), &conditional(), FEED_LIMIT)
            .unwrap();
        assert_eq!(fetched, Fetched::NotModified);
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].header("If-None-Match"), Some("\"v1\""));
        assert_eq!(requests[0].header("If-Modified-Since"), Some(MODIFIED));
    }

    #[test]
    fn only_known_validators_are_sent() {
        let server = TestServer::start(|_| response("304 Not Modified", &[], b""));
        let only_etag = Conditional {
            etag: Some("W/\"weak\"".to_owned()),
            last_modified: None,
        };
        server
            .fetcher()
            .get(&server.url("/"), &only_etag, FEED_LIMIT)
            .unwrap();
        let requests = server.requests();
        assert_eq!(requests[0].header("If-None-Match"), Some("W/\"weak\""));
        assert_eq!(requests[0].header("If-Modified-Since"), None);
    }

    #[test]
    fn unconditional_request_sends_no_validators_and_rejects_304() {
        let server = TestServer::start(|_| response("304 Not Modified", &[], b""));
        let result = server
            .fetcher()
            .get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::Status(304)));
        let requests = server.requests();
        assert_eq!(requests[0].header("If-None-Match"), None);
        assert_eq!(requests[0].header("If-Modified-Since"), None);
    }

    #[test]
    fn requests_carry_user_agent_but_no_referer_or_cookie_on_every_hop() {
        let server = two_hop_server();
        for _ in 0..2 {
            server
                .fetcher()
                .get(&server.url("/old"), &Conditional::default(), FEED_LIMIT)
                .unwrap();
        }
        let requests = server.requests();
        assert_eq!(requests.len(), 4);
        for request in requests {
            assert_eq!(request.header("User-Agent"), Some("feedd"));
            assert_eq!(request.header("Referer"), None);
            assert_eq!(request.header("Cookie"), None);
        }
    }

    #[test]
    fn proxy_from_the_environment_is_ignored() {
        let direct = "net::fetcher::tests::get_returns_body_validators_and_final_url";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([direct, "--exact"])
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains("1 passed"), "{report}");
    }

    #[test]
    fn unsuccessful_statuses_are_reported() {
        for code in [400, 403, 404, 410, 429, 500, 503] {
            let server = TestServer::start(move |_| response(&format!("{code} X"), &[], b""));
            let result =
                server
                    .fetcher()
                    .get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
            assert_eq!(result, Err(FetchError::Status(code)), "status {code}");
        }
    }

    #[test]
    fn redirect_to_an_allowed_host_is_followed_and_reported_as_final_url() {
        let server = two_hop_server();
        let fetched = server
            .fetcher()
            .get(&server.url("/old"), &Conditional::default(), FEED_LIMIT)
            .unwrap();
        let Fetched::Body {
            bytes, final_url, ..
        } = fetched
        else {
            panic!("expected a body");
        };
        assert_eq!(bytes, b"moved");
        assert_eq!(final_url, server.url("/new"));
    }

    #[test]
    fn redirect_to_a_blocked_address_is_rejected_without_connecting() {
        let targets = [
            "http://127.0.0.1:9/",
            "http://localhost:9/",
            "http://[::1]:9/",
            "http://[::ffff:127.0.0.1]:9/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.1.2.3/",
            "http://192.168.0.1/",
            "http://100.64.0.1/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://0.0.0.0/",
            "http://2130706433/",
            "http://127.1/",
            "http://0x7f.0.0.1/",
            "http://[::7f00:1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[64:ff9b:1::1]/",
            "http://[2002:7f00:1::1]/",
            "http://[fec0::1]/",
            "http://[ff02::1]/",
            "http://198.18.0.1/",
            "http://192.0.0.1/",
            "http://224.0.0.1/",
            "http://240.0.0.1/",
            "http://255.255.255.255/",
        ];
        for target in targets {
            let server = TestServer::start(move |_| redirect(target));
            let result =
                server
                    .fetcher()
                    .get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
            assert_eq!(result, Err(FetchError::Blocked), "redirect to {target}");
        }
    }

    #[test]
    fn redirect_to_an_address_behind_a_discovered_nat64_prefix_is_blocked() {
        let server = TestServer::start(|_| redirect("http://[2a00:1234::a00:1]:9/"));
        let prefixes = Nat64Prefixes::discover(|| Ok(vec!["2a00:1234::c000:aa".parse().unwrap()]));
        let fetcher = Fetcher::with_resolver(prefixes, |prefixes| {
            TestOriginResolver::new(server.address(), prefixes)
        });
        let result = fetcher.get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::Blocked));
    }

    #[test]
    fn redirect_to_a_listening_loopback_server_never_reaches_it() {
        let canary = TestServer::start(|_| response("200 OK", &[], b"canary"));
        let location = format!("http://{}/secret", canary.address());
        let server = TestServer::start(move |_| redirect(&location));
        let result = server
            .fetcher()
            .get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::Blocked));
        assert!(canary.requests().is_empty());
    }

    #[test]
    fn direct_requests_to_blocked_literals_are_rejected() {
        let server = TestServer::start(|_| response("200 OK", &[], b"ok"));
        for target in [
            "http://127.0.0.1:1/",
            "http://[::1]:1/",
            "http://169.254.169.254/",
            "http://10.1.2.3/",
            "http://[::ffff:10.0.0.1]/",
            "http://localhost:1/",
        ] {
            let url = Url::parse(target).unwrap();
            let result = server
                .fetcher()
                .get(&url, &Conditional::default(), FEED_LIMIT);
            assert_eq!(result, Err(FetchError::Blocked), "direct {target}");
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn name_resolving_to_a_private_address_is_blocked_and_never_contacted() {
        let server = TestServer::start(|_| response("200 OK", &[], b"ok"));
        let fetcher = Fetcher::with_resolver(Nat64Prefixes::well_known_only(), |prefixes| {
            GuardedResolver::new(FixedResolver(vec![server.address()]), prefixes)
        });
        let url = Url::parse(&format!("http://rebind.test:{}/", server.address().port())).unwrap();
        let result = fetcher.get(&url, &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::Blocked));
        assert!(server.requests().is_empty());
    }

    #[test]
    fn unresolvable_host_is_reported() {
        let fetcher = Fetcher::with_resolver(Nat64Prefixes::well_known_only(), |prefixes| {
            GuardedResolver::new(FixedResolver(Vec::new()), prefixes)
        });
        let url = Url::parse("http://nowhere.test/").unwrap();
        let result = fetcher.get(&url, &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::HostNotFound));
    }

    #[test]
    fn refused_connection_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let url = Url::parse(&format!("http://origin.test:{}/", address.port())).unwrap();
        let result =
            Fetcher::with_test_origin(address).get(&url, &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::Connect));
    }

    #[test]
    fn redirect_loop_stops_after_five_redirects() {
        let port = Arc::new(AtomicUsize::new(0));
        let shared = Arc::clone(&port);
        let server = TestServer::start(move |_| {
            redirect(&format!(
                "http://origin.test:{}/again",
                shared.load(Ordering::SeqCst)
            ))
        });
        port.store(usize::from(server.address().port()), Ordering::SeqCst);
        let result = server
            .fetcher()
            .get(&server.url("/"), &Conditional::default(), FEED_LIMIT);
        assert_eq!(result, Err(FetchError::TooManyRedirects));
        assert_eq!(server.requests().len(), 6);
    }

    #[test]
    fn body_exactly_at_the_limit_is_accepted() {
        let server = sized_server(1000);
        assert_eq!(fetch_body(&server, "/length", 1000).unwrap().len(), 1000);
        assert_eq!(fetch_body(&server, "/chunked", 1000).unwrap().len(), 1000);
    }

    #[test]
    fn body_one_byte_over_the_limit_is_rejected() {
        let server = sized_server(1001);
        assert_eq!(
            fetch_body(&server, "/length", 1000),
            Err(FetchError::TooLarge)
        );
        assert_eq!(
            fetch_body(&server, "/chunked", 1000),
            Err(FetchError::TooLarge)
        );
    }

    #[test]
    fn feed_limit_accepts_six_mebibytes_and_rejects_one_more_byte() {
        let at_six_mebibytes = sized_server(6 * 1024 * 1024);
        for path in ["/length", "/chunked"] {
            let bytes = fetch_body(&at_six_mebibytes, path, FEED_LIMIT).unwrap();
            assert_eq!(bytes.len(), 6 * 1024 * 1024, "path {path}");
        }
        let over_limit = sized_server(FEED_LIMIT + 1);
        for path in ["/length", "/chunked"] {
            let result = fetch_body(&over_limit, path, FEED_LIMIT);
            assert_eq!(result, Err(FetchError::TooLarge), "path {path}");
        }
    }

    #[test]
    fn declared_content_length_over_the_limit_is_rejected_without_reading() {
        let head = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 10485760\r\n\r\nshort";
        let server = TestServer::start(|_| Reply::Bytes(head.to_vec()));
        assert_eq!(fetch_body(&server, "/", 1000), Err(FetchError::TooLarge));
    }

    #[test]
    fn endless_stream_is_cut_off_at_the_limit() {
        for chunked in [false, true] {
            let sent = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&sent);
            let server = TestServer::start(move |_| endless(chunked, &counter));
            let result = fetch_body(&server, "/", 1024 * 1024);
            assert_eq!(result, Err(FetchError::TooLarge), "chunked {chunked}");
            wait_for_server_to_stop(&sent);
            assert!(sent.load(Ordering::SeqCst) < 64 * 1024 * 1024);
        }
    }

    #[test]
    fn prefix_read_truncates_at_the_limit_without_failing() {
        let server = sized_server(1000);
        let page = server
            .fetcher()
            .get_prefix(&server.url("/length"), 100)
            .unwrap();
        assert_eq!(page.bytes, body_of(100));
        assert_eq!(page.final_url, server.url("/length"));
        let whole = server
            .fetcher()
            .get_prefix(&server.url("/chunked"), 5000)
            .unwrap();
        assert_eq!(whole.bytes.len(), 1000);
    }

    #[test]
    fn prefix_read_stops_an_endless_stream() {
        let sent = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&sent);
        let server = TestServer::start(move |_| endless(true, &counter));
        let page = server
            .fetcher()
            .get_prefix(&server.url("/"), HOMEPAGE_LIMIT)
            .unwrap();
        assert_eq!(page.bytes.len(), usize::try_from(HOMEPAGE_LIMIT).unwrap());
        wait_for_server_to_stop(&sent);
        assert!(sent.load(Ordering::SeqCst) < 64 * 1024 * 1024);
    }

    #[test]
    fn prefix_read_reports_status_errors() {
        let server = TestServer::start(|_| response("404 Not Found", &[], b""));
        let result = server.fetcher().get_prefix(&server.url("/"), 100);
        assert_eq!(result, Err(FetchError::Status(404)));
    }

    #[test]
    fn image_fetch_sends_accept_and_nothing_identifying() {
        let server = TestServer::start(|_| response("200 OK", &[], b"\x89PNG"));
        let bytes = server
            .fetcher()
            .get_image(&server.url("/a.png"), None)
            .unwrap();
        assert_eq!(bytes, b"\x89PNG");
        let request = &server.requests()[0];
        assert_eq!(request.header("Accept"), Some(IMAGE_ACCEPT));
        assert_eq!(request.header("If-None-Match"), None);
        assert_eq!(request.header("If-Modified-Since"), None);
        assert_eq!(request.header("Referer"), None);
        assert_eq!(request.header("Cookie"), None);
    }

    #[test]
    fn image_fetch_sends_the_given_referer_on_every_hop() {
        let server = two_hop_server();
        server
            .fetcher()
            .get_image(&server.url("/old"), Some("https://blog.example:8443/"))
            .unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert_eq!(
                request.header("Referer"),
                Some("https://blog.example:8443/")
            );
            assert_eq!(request.header("Cookie"), None);
        }
    }

    #[test]
    fn get_prefix_sends_no_referer() {
        let server = TestServer::start(|_| response("200 OK", &[], b"<html>"));
        server
            .fetcher()
            .get_prefix(&server.url("/"), FEED_LIMIT)
            .unwrap();
        assert_eq!(server.requests()[0].header("Referer"), None);
    }

    #[test]
    fn image_fetch_accepts_five_mebibytes_and_rejects_one_more_byte() {
        let at_limit = sized_server(IMAGE_LIMIT);
        for path in ["/length", "/chunked"] {
            let bytes = at_limit
                .fetcher()
                .get_image(&at_limit.url(path), None)
                .unwrap();
            assert_eq!(bytes.len(), 5_242_880);
        }
        let over_limit = sized_server(IMAGE_LIMIT + 1);
        for path in ["/length", "/chunked"] {
            let result = over_limit.fetcher().get_image(&over_limit.url(path), None);
            assert_eq!(result, Err(FetchError::TooLarge), "path {path}");
        }
    }

    #[test]
    fn image_fetch_reports_status_errors_and_blocked_redirects() {
        let missing = TestServer::start(|_| response("404 Not Found", &[], b""));
        let result = missing.fetcher().get_image(&missing.url("/"), None);
        assert_eq!(result, Err(FetchError::Status(404)));
        let redirecting = TestServer::start(|_| redirect("http://[::1]:9/x.png"));
        let result = redirecting.fetcher().get_image(&redirecting.url("/"), None);
        assert_eq!(result, Err(FetchError::Blocked));
    }

    #[test]
    fn every_request_has_its_own_timeout() {
        let server = TestServer::start(|_| Reply::Hang);
        let url = server.url("/");
        let request = Request {
            url: &url,
            conditional: None,
            accept: None,
            referer: None,
            limit: 10,
            overflow: Overflow::Reject,
            timeout: Duration::from_millis(200),
        };
        let result = server.fetcher().fetch(&request);
        assert_eq!(result, Err(FetchError::Timeout));
    }

    #[test]
    fn error_messages_are_short_and_fixed() {
        let cases = [
            (FetchError::Blocked, "位址不允許（私有或本機網路）"),
            (FetchError::Timeout, "連線逾時"),
            (FetchError::Connect, "無法連線"),
            (FetchError::HostNotFound, "找不到主機"),
            (FetchError::TooManyRedirects, "重新導向次數過多"),
            (FetchError::Tls, "TLS 錯誤"),
            (FetchError::Status(503), "伺服器回應 HTTP 503"),
            (FetchError::TooLarge, "內容超過大小上限"),
            (FetchError::NotFeed, "不是 RSS 或 Atom feed"),
            (FetchError::InvalidXml, "無法解析 XML"),
            (FetchError::NoFeedFound, "網頁裡找不到 RSS 或 Atom feed"),
        ];
        for (error, expected) in cases {
            assert_eq!(error.message(Lang::ZhHant), expected);
        }
    }

    #[test]
    fn every_fetch_error_survives_its_code() {
        let errors = WITHOUT_STATUS.into_iter().chain([FetchError::Status(404)]);
        for error in errors {
            assert_eq!(FetchError::from_code(&error.code()), Some(error));
        }
    }

    #[test]
    fn an_old_sentence_or_a_bad_status_is_not_a_code() {
        for stored in ["找不到主機", "status-", "status-x", ""] {
            assert_eq!(FetchError::from_code(stored), None, "{stored}");
        }
    }

    fn gzip(body: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(body).unwrap();
        encoder.finish().unwrap()
    }

    fn gzip_server(body: Vec<u8>) -> TestServer {
        TestServer::start(move |_| response("200 OK", &[("Content-Encoding", "gzip")], &body))
    }

    #[test]
    fn limit_counts_the_bytes_after_decompression() {
        let compressed = gzip(&body_of(FEED_LIMIT + 1));
        assert!(compressed.len() < 100_000);
        let server = gzip_server(compressed);
        assert_eq!(
            fetch_body(&server, "/", FEED_LIMIT),
            Err(FetchError::TooLarge)
        );
        let page = server.fetcher().get_prefix(&server.url("/"), 100).unwrap();
        assert_eq!(page.bytes, body_of(100));
    }

    #[test]
    fn a_server_without_tls_is_a_tls_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
                let _ = stream.read(&mut [0; 1024]);
            }
        });
        let url = Url::parse(&format!("https://origin.test:{}/", address.port())).unwrap();
        let result = Fetcher::with_test_origin(address).get_prefix(&url, 100);
        assert_eq!(result, Err(FetchError::Tls));
    }

    #[test]
    fn time_limits_match_the_user_story() {
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(FEED_TIMEOUT, Duration::from_secs(20));
        assert_eq!(IMAGE_TIMEOUT, Duration::from_secs(10));
    }

    #[tokio::test]
    async fn the_last_fetcher_can_be_dropped_in_async_code() {
        drop(Fetcher::without_discovery());
    }
}
