use super::fetch::{FetchError, Fetched, Fetcher, MAX_BODY};
use super::server_tests::{Reply, Server};
use std::time::{Duration, Instant};

async fn get(url: &str) -> Result<Fetched, FetchError> {
    Fetcher::new().get(url, None).await
}

fn body_of(fetched: Result<Fetched, FetchError>) -> (Vec<u8>, Option<String>) {
    match fetched {
        Ok(Fetched::Body { bytes, etag }) => (bytes, etag),
        other => panic!("no body: {:?}", other.map(|_| "unchanged")),
    }
}

fn hops(total: u32) -> Server {
    Server::start(move |request| {
        let hop: u32 = request.path[1..].parse().unwrap();
        if hop == total {
            return Reply::ok("a.example\n");
        }
        Reply::status("302 Found").header("Location", &format!("/{}", hop + 1))
    })
}

#[tokio::test]
async fn a_body_comes_with_its_etag() {
    let server = Server::start(|_| Reply::ok("a.example\n").header("ETag", "\"v1\""));
    let (bytes, etag) = body_of(get(&server.url("/list")).await);
    assert_eq!(bytes, b"a.example\n");
    assert_eq!(etag.as_deref(), Some("\"v1\""));
    assert_eq!(server.requests()[0].if_none_match, None);
}

#[tokio::test]
async fn a_known_etag_is_sent_and_304_means_unchanged() {
    let server = Server::start(|_| Reply::status("304 Not Modified"));
    let fetched = Fetcher::new()
        .get(&server.url("/list"), Some("\"v1\""))
        .await;
    assert!(matches!(fetched, Ok(Fetched::Unchanged)), "{fetched:?}");
    assert_eq!(
        server.requests()[0].if_none_match.as_deref(),
        Some("\"v1\"")
    );
}

#[tokio::test]
async fn an_error_status_is_reported_without_the_body() {
    for (status, code) in [("404 Not Found", 404), ("500 Internal Server Error", 500)] {
        let server = Server::start(move |_| Reply::status(status));
        let error = get(&server.url("/list")).await.unwrap_err();
        assert_eq!(error, FetchError::Status(code));
    }
}

#[tokio::test]
async fn five_redirects_are_followed() {
    let server = hops(5);
    let (bytes, _) = body_of(get(&server.url("/0")).await);
    assert_eq!(bytes, b"a.example\n");
}

#[tokio::test]
async fn a_sixth_redirect_is_an_error() {
    let server = hops(6);
    let error = get(&server.url("/0")).await.unwrap_err();
    assert_eq!(error, FetchError::Redirects);
}

#[tokio::test]
async fn a_closed_port_is_a_connect_error() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let error = get(&format!("http://127.0.0.1:{port}/list"))
        .await
        .unwrap_err();
    assert_eq!(error, FetchError::Connect);
}

#[tokio::test]
async fn an_unknown_host_is_reported() {
    let error = get("http://no-such-host.invalid/list").await.unwrap_err();
    assert_eq!(error, FetchError::HostNotFound);
}

#[tokio::test]
async fn a_body_of_32_mib_is_accepted() {
    assert_eq!(MAX_BODY, 33_554_432);
    let server = Server::start(|_| Reply::ok(vec![b'a'; MAX_BODY]));
    let (bytes, _) = body_of(get(&server.url("/list")).await);
    assert_eq!(bytes.len(), MAX_BODY);
}

#[tokio::test]
async fn one_byte_more_is_too_large_with_or_without_a_length() {
    for chunked in [false, true] {
        let server = Server::start(move |_| {
            let reply = Reply::ok(vec![b'a'; MAX_BODY + 1]);
            if chunked { reply.chunked() } else { reply }
        });
        let error = get(&server.url("/list")).await.unwrap_err();
        assert_eq!(error, FetchError::TooLarge, "chunked {chunked}");
    }
}

struct Bits {
    bytes: Vec<u8>,
    used: u32,
}

impl Bits {
    fn push(&mut self, value: u32, width: u32) {
        for bit in 0..width {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let last = self.bytes.last_mut().unwrap();
            *last |= (((value >> bit) & 1) as u8) << (self.used % 8);
            self.used += 1;
        }
    }

    fn code(&mut self, code: u32, width: u32) {
        self.push(code.reverse_bits() >> (32 - width), width);
    }
}

fn crc32_of_zeros(length: usize) -> u32 {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        *entry = (0..8).fold(index as u32, |c, _| {
            if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            }
        });
    }
    !(0..length).fold(u32::MAX, |c, _| table[(c & 0xff) as usize] ^ (c >> 8))
}

fn gzip_of_zeros(matches: usize) -> (Vec<u8>, usize) {
    let mut bits = Bits {
        bytes: vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255],
        used: 0,
    };
    bits.push(0b011, 3);
    bits.code(0x30, 8);
    for _ in 0..matches {
        bits.code(0xc5, 8);
        bits.code(0, 5);
    }
    bits.code(0, 7);
    let length = 1 + matches * 258;
    bits.bytes
        .extend_from_slice(&crc32_of_zeros(length).to_le_bytes());
    bits.bytes.extend_from_slice(&(length as u32).to_le_bytes());
    (bits.bytes, length)
}

async fn get_gzip(body: Vec<u8>) -> Result<Fetched, FetchError> {
    let server = Server::start(move |_| Reply::ok(body.clone()).header("Content-Encoding", "gzip"));
    get(&server.url("/list")).await
}

#[tokio::test]
async fn a_compressed_list_is_decompressed() {
    let (body, length) = gzip_of_zeros(10);
    let (bytes, _) = body_of(get_gzip(body).await);
    assert_eq!(bytes, vec![0; length]);
}

#[tokio::test]
async fn the_limit_counts_bytes_after_decompression() {
    let (body, length) = gzip_of_zeros(MAX_BODY / 258 + 1);
    assert!(length > MAX_BODY && body.len() < 1024 * 1024);
    let error = get_gzip(body).await.unwrap_err();
    assert_eq!(error, FetchError::TooLarge);
}

#[tokio::test]
async fn a_download_ends_after_30_seconds() {
    let server = Server::start(|_| Reply::ok("late").delayed(Duration::from_secs(45)));
    let started = Instant::now();
    let error = get(&server.url("/list")).await.unwrap_err();
    assert_eq!(error, FetchError::Timeout);
    let waited = started.elapsed().as_secs();
    assert!((29..40).contains(&waited), "{waited}");
}
