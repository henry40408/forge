use super::Health;
use super::address::Address;
use super::fake_tests::*;
use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Copy)]
enum TcpMode {
    ReadHelloAndClose,
    StaySilent,
}

#[derive(Clone, Default)]
struct Hello {
    over_ipv6: bool,
    server_name: Option<String>,
    protocols: Vec<String>,
}

type Hellos = Arc<Mutex<Vec<Hello>>>;

fn listen(listener: TcpListener, mode: TcpMode, hellos: Hellos) {
    thread::spawn(move || {
        let mut held = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let over_ipv6 = stream.local_addr().unwrap().is_ipv6();
            match mode {
                TcpMode::ReadHelloAndClose => {
                    let mut hello = read_hello(&mut stream).unwrap_or_default();
                    hello.over_ipv6 = over_ipv6;
                    hellos.lock().unwrap().push(hello);
                }
                TcpMode::StaySilent => held.push(stream),
            }
        }
    });
}

fn tcp_server(mode: TcpMode) -> (SocketAddr, Hellos) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let hellos = Hellos::default();
    listen(listener, mode, hellos.clone());
    (address, hellos)
}

fn localhost_server() -> (u16, Hellos) {
    for _ in 0..50 {
        let ipv4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ipv4.local_addr().unwrap().port();
        let Ok(ipv6) = TcpListener::bind(("::1", port)) else {
            continue;
        };
        let hellos = Hellos::default();
        listen(ipv4, TcpMode::ReadHelloAndClose, hellos.clone());
        listen(ipv6, TcpMode::ReadHelloAndClose, hellos.clone());
        return (port, hellos);
    }
    panic!("no port is free on both loopback addresses");
}

fn read_hello(stream: &mut TcpStream) -> Option<Hello> {
    let mut header = [0; 5];
    stream.read_exact(&mut header).ok()?;
    let mut record = vec![0; usize::from(u16::from_be_bytes([header[3], header[4]]))];
    stream.read_exact(&mut record).ok()?;
    parse_hello(&record)
}

fn take<'a>(bytes: &mut &'a [u8], length_bytes: usize) -> Option<&'a [u8]> {
    let (length, rest) = bytes.split_at_checked(length_bytes)?;
    let length = length
        .iter()
        .fold(0, |total, byte| total * 256 + usize::from(*byte));
    let (taken, rest) = rest.split_at_checked(length)?;
    *bytes = rest;
    Some(taken)
}

fn parse_hello(record: &[u8]) -> Option<Hello> {
    let mut rest = record.get(38..)?;
    take(&mut rest, 1)?;
    take(&mut rest, 2)?;
    take(&mut rest, 1)?;
    let mut extensions = take(&mut rest, 2)?;
    let mut hello = Hello::default();
    while let Some((kind, after)) = extensions.split_at_checked(2) {
        extensions = after;
        let body = take(&mut extensions, 2)?;
        match kind {
            [0, 0] => hello.server_name = server_name(body),
            [0, 16] => hello.protocols = protocols(body)?,
            _ => {}
        }
    }
    Some(hello)
}

fn server_name(mut body: &[u8]) -> Option<String> {
    let list = take(&mut body, 2)?;
    let mut entry = list.get(1..)?;
    String::from_utf8(take(&mut entry, 2)?.to_vec()).ok()
}

fn protocols(mut body: &[u8]) -> Option<Vec<String>> {
    let mut list = take(&mut body, 2)?;
    let mut names = Vec::new();
    while !list.is_empty() {
        names.push(String::from_utf8(take(&mut list, 1)?.to_vec()).ok()?);
    }
    Some(names)
}

fn doh(host: &str, port: u16) -> Address {
    Address::Doh {
        host: host.to_string(),
        port,
        path: "/dns-query".to_string(),
    }
}

fn dot(host: &str, port: u16) -> Address {
    Address::Dot {
        host: host.to_string(),
        port,
    }
}

async fn first_hello(address: Address, hellos: &Hellos) -> Hello {
    let upstreams = upstreams(vec![address]);
    let question = query("a.example.test");
    for _ in 0..30 {
        upstreams.ask(&question).await;
        if let Some(hello) = hellos.lock().unwrap().first() {
            return hello.clone();
        }
        tokio::time::sleep(millis(100)).await;
    }
    panic!("no connection arrived");
}

async fn falls_back_from(address: Address, limit_millis: u64) {
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![address.clone(), second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed < millis(limit_millis), "{elapsed:?}");
    wait_for_health(&upstreams, &address, Health::Down).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_dot_connection_moves_on_and_marks_at_once() {
    falls_back_from(dot("127.0.0.1", closed_port().port()), 1000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_doh_connection_moves_on_and_marks_at_once() {
    falls_back_from(doh("127.0.0.1", closed_port().port()), 1000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_dot_handshake_moves_on_and_marks() {
    let (address, _) = tcp_server(TcpMode::ReadHelloAndClose);
    falls_back_from(dot("127.0.0.1", address.port()), 1000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_doh_handshake_moves_on_and_marks() {
    let (address, _) = tcp_server(TcpMode::ReadHelloAndClose);
    falls_back_from(doh("127.0.0.1", address.port()), 1000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_dot_server_is_left_after_one_second() {
    let (address, _) = tcp_server(TcpMode::StaySilent);
    falls_back_from(dot("127.0.0.1", address.port()), 1800).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_doh_server_is_left_within_two_seconds() {
    let (address, _) = tcp_server(TcpMode::StaySilent);
    falls_back_from(doh("127.0.0.1", address.port()), 2600).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_doh_connection_error_is_repeated_once() {
    let (address, hellos) = tcp_server(TcpMode::ReadHelloAndClose);
    let address = doh("127.0.0.1", address.port());
    let upstreams = upstreams(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Down).await;
    tokio::time::sleep(millis(300)).await;
    let before = hellos.lock().unwrap().len();
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    tokio::time::sleep(millis(300)).await;
    assert_eq!(hellos.lock().unwrap().len() - before, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_offers_http2_only() {
    let (address, hellos) = tcp_server(TcpMode::ReadHelloAndClose);
    let hello = first_hello(doh("127.0.0.1", address.port()), &hellos).await;
    assert_eq!(hello.protocols, ["h2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_looks_its_host_up_and_connects_over_ipv4_first() {
    let (port, hellos) = localhost_server();
    let hello = first_hello(dot("localhost", port), &hellos).await;
    assert_eq!(hello.server_name.as_deref(), Some("localhost"));
    assert!(!hello.over_ipv6);
}

#[tokio::test(flavor = "multi_thread")]
async fn doh_looks_its_host_up_and_connects_over_ipv4_first() {
    let (port, hellos) = localhost_server();
    let hello = first_hello(doh("localhost", port), &hellos).await;
    assert_eq!(hello.server_name.as_deref(), Some("localhost"));
    assert!(!hello.over_ipv6);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upstream_without_an_address_is_skipped_at_once() {
    for address in [dot("nothing.invalid", 853), doh("nothing.invalid", 443)] {
        let second = Fake::start(Mode::Answer(2));
        let upstreams = upstreams(vec![address, second.address()]);
        let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
        assert_eq!(marker(answer), 2);
        assert!(elapsed < millis(500), "{elapsed:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_upstream_with_an_address_gives_no_answer_at_once() {
    let addresses = vec![dot("one.invalid", 853), doh("two.invalid", 443)];
    let upstreams = upstreams(addresses);
    for wait in [0, 2500] {
        tokio::time::sleep(millis(wait)).await;
        let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
        assert!(answer.is_none());
        assert!(elapsed < millis(500), "{elapsed:?}");
    }
}
