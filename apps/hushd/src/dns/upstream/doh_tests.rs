use super::Health;
use super::address::Address;
use super::fake_tests::*;
use super::tls_fake_tests::*;
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::server::TlsStream;

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const DATA: u8 = 0;
const HEADERS: u8 = 1;
const SETTINGS: u8 = 4;
const PING: u8 = 6;
const END_STREAM: u8 = 1;
const ACK: u8 = 1;
const END_HEADERS: u8 = 4;
const CHUNK: usize = 16_000;
const DNS_MESSAGE: &str = "application/dns-message";

#[derive(Clone, Copy)]
enum Mode {
    Answer,
    Status(u16),
    Redirect,
    Padded(usize),
    Unending(usize),
}

struct Frame {
    kind: u8,
    flags: u8,
    stream: u32,
    payload: Vec<u8>,
}

#[derive(Default)]
struct Hpack {
    added: Vec<(String, String)>,
}

impl Hpack {
    fn decode(&mut self, mut block: &[u8]) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        while let Some(&first) = block.first() {
            if first & 0x80 != 0 {
                let index = integer(&mut block, 7);
                headers.push(self.entry(index));
            } else if first & 0x40 != 0 {
                let header = self.literal(&mut block, 6);
                self.added.insert(0, header.clone());
                headers.push(header);
            } else if first & 0x20 != 0 {
                integer(&mut block, 5);
            } else {
                headers.push(self.literal(&mut block, 4));
            }
        }
        headers
    }

    fn literal(&self, block: &mut &[u8], prefix: u8) -> (String, String) {
        let index = integer(block, prefix);
        let name = if index == 0 {
            text(block)
        } else {
            self.entry(index).0
        };
        (name, text(block))
    }

    fn entry(&self, index: usize) -> (String, String) {
        let (name, value) = match index {
            1 => (":authority", ""),
            2 => (":method", "GET"),
            3 => (":method", "POST"),
            4 => (":path", "/"),
            6 => (":scheme", "http"),
            7 => (":scheme", "https"),
            19 => ("accept", ""),
            28 => ("content-length", ""),
            31 => ("content-type", ""),
            58 => ("user-agent", ""),
            62.. => return self.added[index - 62].clone(),
            _ => ("other", ""),
        };
        (name.to_string(), value.to_string())
    }
}

fn integer(block: &mut &[u8], prefix: u8) -> usize {
    let mask = (1u8 << prefix) - 1;
    let mut value = usize::from(block[0] & mask);
    *block = &block[1..];
    if value < usize::from(mask) {
        return value;
    }
    let mut shift = 0;
    loop {
        let byte = block[0];
        *block = &block[1..];
        value += usize::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return value;
        }
    }
}

fn text(block: &mut &[u8]) -> String {
    let compressed = block[0] & 0x80 != 0;
    let length = integer(block, 7);
    let (bytes, rest) = block.split_at(length);
    *block = rest;
    if compressed {
        return huffman(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn huffman(bytes: &[u8]) -> String {
    let mut decoded = String::new();
    let (mut code, mut length) = (0u32, 0);
    let bits = bytes
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |bit| u32::from(byte >> bit & 1)));
    for bit in bits {
        code = code << 1 | bit;
        length += 1;
        if let Some(symbol) = symbol(code, length) {
            decoded.push(symbol);
            (code, length) = (0, 0);
        }
    }
    decoded
}

fn symbol(code: u32, length: u32) -> Option<char> {
    let (first, symbols) = match length {
        5 => (0x00, "012aceiost"),
        6 => (0x14, " %-./3456789=A_bdfghlmnpru"),
        7 => (0x5c, ":BCDEFGHIJKLMNOPQRSTUVWYjkqvwxyz"),
        8 => (0xf8, "&*,;XZ"),
        _ => return None,
    };
    let position = code.checked_sub(first)?;
    symbols.chars().nth(usize::try_from(position).ok()?)
}

async fn read_frame(stream: &mut TlsStream<TcpStream>) -> io::Result<Frame> {
    let mut head = [0; 9];
    stream.read_exact(&mut head).await?;
    let mut payload = vec![0; usize::from(u16::from_be_bytes([head[1], head[2]]))];
    stream.read_exact(&mut payload).await?;
    Ok(Frame {
        kind: head[3],
        flags: head[4],
        stream: u32::from_be_bytes([head[5], head[6], head[7], head[8]]),
        payload,
    })
}

async fn write_frame(stream: &mut TlsStream<TcpStream>, frame: Frame) -> io::Result<()> {
    let length = u32::try_from(frame.payload.len()).unwrap().to_be_bytes();
    let mut bytes = length[1..].to_vec();
    bytes.extend([frame.kind, frame.flags]);
    bytes.extend(frame.stream.to_be_bytes());
    bytes.extend(frame.payload);
    stream.write_all(&bytes).await?;
    stream.flush().await
}

fn literal(block: &mut Vec<u8>, name_index: u8, value: &str) {
    if name_index < 15 {
        block.push(name_index);
    } else {
        block.extend([0x0f, name_index - 15]);
    }
    block.push(u8::try_from(value.len()).unwrap());
    block.extend(value.as_bytes());
}

fn response_head(mode: Mode) -> Vec<u8> {
    let mut block = Vec::new();
    match mode {
        Mode::Status(status) => literal(&mut block, 8, &status.to_string()),
        Mode::Redirect => {
            literal(&mut block, 8, "307");
            literal(&mut block, 46, "/elsewhere");
        }
        _ => block.push(0x88),
    }
    literal(&mut block, 31, DNS_MESSAGE);
    block
}

async fn respond(
    stream: &mut TlsStream<TcpStream>,
    number: u32,
    (request, mode): (&[u8], Mode),
) -> io::Result<()> {
    let mut body = answer_to(request);
    if let Mode::Padded(length) | Mode::Unending(length) = mode {
        body.resize(length, 0);
    }
    let head = Frame {
        kind: HEADERS,
        flags: END_HEADERS,
        stream: number,
        payload: response_head(mode),
    };
    write_frame(stream, head).await?;
    let mut chunks = body.chunks(CHUNK).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none() && !matches!(mode, Mode::Unending(_));
        let data = Frame {
            kind: DATA,
            flags: if last { END_STREAM } else { 0 },
            stream: number,
            payload: chunk.to_vec(),
        };
        write_frame(stream, data).await?;
    }
    Ok(())
}

async fn acknowledge(stream: &mut TlsStream<TcpStream>, frame: &Frame) -> io::Result<()> {
    if !matches!(frame.kind, SETTINGS | PING) || frame.flags & ACK != 0 {
        return Ok(());
    }
    let payload = if frame.kind == PING {
        frame.payload.clone()
    } else {
        Vec::new()
    };
    let reply = Frame {
        kind: frame.kind,
        flags: ACK,
        stream: 0,
        payload,
    };
    write_frame(stream, reply).await
}

async fn serve(mut stream: TlsStream<TcpStream>, session: Session<Mode>) -> Option<()> {
    let mut preface = [0; 24];
    stream.read_exact(&mut preface).await.ok()?;
    if preface != PREFACE {
        return None;
    }
    let settings = Frame {
        kind: SETTINGS,
        flags: 0,
        stream: 0,
        payload: Vec::new(),
    };
    write_frame(&mut stream, settings).await.ok()?;
    let mut hpack = Hpack::default();
    let mut headers = Vec::new();
    let mut body = Vec::new();
    loop {
        let frame = read_frame(&mut stream).await.ok()?;
        acknowledge(&mut stream, &frame).await.ok()?;
        match frame.kind {
            HEADERS => headers = hpack.decode(&frame.payload),
            DATA => body.extend(&frame.payload),
            _ => continue,
        }
        if frame.flags & END_STREAM == 0 {
            continue;
        }
        let request = std::mem::take(&mut body);
        session.log.record(Received {
            connection: session.number,
            message: request.clone(),
            headers: std::mem::take(&mut headers),
            protocol: session.protocol.clone(),
        });
        let mode = if is_probe(&request) {
            Mode::Answer
        } else {
            session.log.mode()
        };
        respond(&mut stream, frame.stream, (&request, mode))
            .await
            .ok()?;
    }
}

async fn server(certificate: Certificate, mode: Mode) -> Server<Mode> {
    Server::start(certificate, mode, serve).await
}

fn doh(host: &str, port: u16) -> Address {
    Address::Doh {
        host: host.to_string(),
        port,
        path: "/some/dns-query".to_string(),
    }
}

async fn ready(server: &Server<Mode>) -> (super::Upstreams, Address) {
    let address = doh("127.0.0.1", server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Up).await;
    (upstreams, address)
}

async fn answers(upstreams: &super::Upstreams, name: &str) {
    let answer = upstreams.ask(&query(name)).await;
    assert_eq!(marker(answer), name.as_bytes()[0]);
}

async fn gives_no_answer_to(mode: Mode) {
    let server = server(Certificate::Good, mode).await;
    let (upstreams, _) = ready(&server).await;
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert!(answer.is_none());
    assert!(elapsed < millis(500), "{elapsed:?}");
    assert_eq!(server.questions().len(), 1);
}

async fn refuses(certificate: Certificate, host: &str) {
    let server = server(certificate, Mode::Answer).await;
    let address = doh(host, server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Down).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    assert!(server.accepted() > 0);
    assert!(server.seen().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_posts_the_question_over_http2_to_the_path_of_the_address() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, _) = ready(&server).await;
    answers(&upstreams, "a.example.test").await;
    answers(&upstreams, "b.example.test").await;
    let questions = server.questions();
    assert_eq!(questions.len(), 2);
    for seen in &questions {
        assert_eq!(seen.protocol, b"h2");
        assert_eq!(seen.header(":method"), Some("POST"));
        assert_eq!(seen.header(":scheme"), Some("https"));
        assert_eq!(seen.header(":path"), Some("/some/dns-query"));
        assert_eq!(seen.header("content-type"), Some(DNS_MESSAGE));
    }
    assert_eq!(question_of(&questions[0].message), sent("a.example.test"));
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_answers_with_the_right_certificate_for_the_host_name() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let address = doh("localhost", server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Up).await;
    answers(&upstreams, "a.example.test").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_refuses_a_certificate_for_another_ip_address() {
    refuses(Certificate::OtherName, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_refuses_a_certificate_for_another_host_name() {
    refuses(Certificate::OtherName, "localhost").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_refuses_a_certificate_from_an_unknown_ca() {
    refuses(Certificate::UnknownCa, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_refuses_an_expired_certificate() {
    refuses(Certificate::Expired, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_accepts_no_status_but_200() {
    for status in [201, 203, 206, 404, 500] {
        gives_no_answer_to(Mode::Status(status)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_follows_no_redirect() {
    let server = server(Certificate::Good, Mode::Redirect).await;
    let (upstreams, _) = ready(&server).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    tokio::time::sleep(millis(200)).await;
    let paths: Vec<_> = server
        .questions()
        .iter()
        .map(|seen| seen.header(":path").unwrap().to_string())
        .collect();
    assert_eq!(paths, ["/some/dns-query"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_accepts_a_body_of_65535_bytes() {
    let server = server(Certificate::Good, Mode::Padded(65_535)).await;
    let (upstreams, _) = ready(&server).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_refuses_a_body_of_65536_bytes() {
    gives_no_answer_to(Mode::Padded(65_536)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_stops_reading_a_body_once_it_is_too_long() {
    gives_no_answer_to(Mode::Unending(65_536)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_closes_the_doh_connection_of_a_removed_address_and_keeps_the_other() {
    let removed = server(Certificate::Good, Mode::Answer).await;
    let kept = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, removed_address) = ready(&removed).await;
    answers(&upstreams, "a.example.test").await;
    let kept_address = doh("127.0.0.1", kept.port);
    upstreams.replace(vec![kept_address.clone(), removed_address]);
    wait_for_health(&upstreams, &kept_address, Health::Up).await;
    answers(&upstreams, "b.example.test").await;
    let old = removed.questions()[0].connection;
    let open = kept.questions()[0].connection;
    assert!(!removed.is_closed(old));

    upstreams.replace(vec![kept_address]);

    wait_until("the removed connection to close", millis(500), || {
        removed.is_closed(old)
    })
    .await;
    answers(&upstreams, "c.example.test").await;
    let used: Vec<_> = kept
        .questions()
        .iter()
        .map(|seen| seen.connection)
        .collect();
    assert_eq!(used, [open, open]);
    assert!(!kept.is_closed(open));
}
