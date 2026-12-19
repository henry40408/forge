use super::fetcher::Fetcher;
use super::guard::GuardedResolver;
use super::nat64::Nat64Prefixes;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use ureq::Error;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

const TEST_ORIGIN_HOST: &str = "origin.test";
const ENDLESS_CHUNK: usize = 64 * 1024;
const ENDLESS_CAP: usize = 256 * 1024 * 1024;
const HANG_DURATION: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub struct TestOriginResolver {
    guarded: GuardedResolver<DefaultResolver>,
    origin: SocketAddr,
}

impl TestOriginResolver {
    pub fn new(origin: SocketAddr, prefixes: Nat64Prefixes) -> Self {
        TestOriginResolver {
            guarded: GuardedResolver::system(prefixes),
            origin,
        }
    }
}

impl Resolver for TestOriginResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        if uri.host() != Some(TEST_ORIGIN_HOST) {
            return self.guarded.resolve(uri, config, timeout);
        }
        let mut addresses = self.empty();
        addresses.push(self.origin);
        Ok(addresses)
    }
}

#[derive(Debug)]
pub struct FixedResolver(pub Vec<SocketAddr>);

impl Resolver for FixedResolver {
    fn resolve(
        &self,
        _uri: &Uri,
        _config: &Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        if self.0.is_empty() {
            return Err(Error::HostNotFound);
        }
        let mut addresses = self.empty();
        for address in &self.0 {
            addresses.push(*address);
        }
        Ok(addresses)
    }
}

#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub path: String,
    headers: Vec<(String, String)>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

pub enum Reply {
    Bytes(Vec<u8>),
    Endless {
        head: String,
        chunked: bool,
        sent: Arc<AtomicUsize>,
    },
    Hang,
}

pub fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut bytes = head(status, headers, &format!("Content-Length: {}", body.len()));
    bytes.extend_from_slice(body);
    Reply::Bytes(bytes)
}

pub fn chunked_response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut bytes = head(status, headers, "Transfer-Encoding: chunked");
    bytes.extend_from_slice(&chunk_frame(body));
    bytes.extend_from_slice(b"0\r\n\r\n");
    Reply::Bytes(bytes)
}

pub fn redirect(location: &str) -> Reply {
    response("302 Found", &[("Location", location)], b"")
}

pub fn endless(chunked: bool, sent: &Arc<AtomicUsize>) -> Reply {
    let framing = if chunked {
        "Transfer-Encoding: chunked"
    } else {
        "X-Unframed: close-delimited"
    };
    Reply::Endless {
        head: String::from_utf8(head("200 OK", &[], framing)).unwrap(),
        chunked,
        sent: Arc::clone(sent),
    }
}

fn head(status: &str, headers: &[(&str, &str)], framing: &str) -> Vec<u8> {
    let mut text = format!("HTTP/1.1 {status}\r\nConnection: close\r\n{framing}\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    text.into_bytes()
}

fn chunk_frame(data: &[u8]) -> Vec<u8> {
    let mut frame = format!("{:x}\r\n", data.len()).into_bytes();
    frame.extend_from_slice(data);
    frame.extend_from_slice(b"\r\n");
    frame
}

pub struct TestServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl TestServer {
    pub fn start(handler: impl Fn(&RecordedRequest) -> Reply + Send + 'static) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        thread::spawn(move || accept_loop(&listener, &handler, &log));
        TestServer { address, requests }
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn fetcher(&self) -> Fetcher {
        Fetcher::with_test_origin(self.address)
    }

    pub fn url(&self, path: &str) -> url::Url {
        url::Url::parse(&format!(
            "http://{TEST_ORIGIN_HOST}:{}{path}",
            self.address.port()
        ))
        .unwrap()
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

fn accept_loop(
    listener: &TcpListener,
    handler: &impl Fn(&RecordedRequest) -> Reply,
    log: &Mutex<Vec<RecordedRequest>>,
) {
    for stream in listener.incoming().flatten() {
        serve_connection(stream, handler, log);
    }
}

fn serve_connection(
    mut stream: TcpStream,
    handler: &impl Fn(&RecordedRequest) -> Reply,
    log: &Mutex<Vec<RecordedRequest>>,
) {
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let reply = handler(&request);
    log.lock().unwrap().push(request);
    write_reply(&mut stream, reply);
}

fn read_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut received = Vec::new();
    let mut buffer = [0u8; 2048];
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        received.extend_from_slice(&buffer[..count]);
    }
    parse_request(&String::from_utf8_lossy(&received))
}

fn parse_request(text: &str) -> Option<RecordedRequest> {
    let mut lines = text.split("\r\n");
    let path = lines.next()?.split(' ').nth(1)?.to_owned();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    Some(RecordedRequest { path, headers })
}

fn write_reply(stream: &mut TcpStream, reply: Reply) {
    match reply {
        Reply::Bytes(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Endless {
            head,
            chunked,
            sent,
        } => write_endless(stream, &head, chunked, &sent),
        Reply::Hang => thread::sleep(HANG_DURATION),
    }
}

fn write_endless(stream: &mut TcpStream, head: &str, chunked: bool, sent: &AtomicUsize) {
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let data = vec![b'x'; ENDLESS_CHUNK];
    let frame = if chunked { chunk_frame(&data) } else { data };
    while sent.load(Ordering::SeqCst) < ENDLESS_CAP {
        if stream.write_all(&frame).is_err() {
            return;
        }
        sent.fetch_add(ENDLESS_CHUNK, Ordering::SeqCst);
    }
}
