mod common;

use common::{CHECK, Server, UNKNOWN, status};
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

const CONNECTIONS: usize = 256;
const STILL_WAITING: Duration = Duration::from_secs(1);
const AT_ONCE: Duration = Duration::from_secs(1);
const REQUEST: &str = "GET /login HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";

#[test]
fn the_web_port_serves_256_connections_at_once() {
    let server = Server::start("connection-limit");
    let mut open: Vec<_> = (0..CONNECTIONS).map(|_| server.connect()).collect();
    let mut extra = server.connect();
    extra.write_all(REQUEST.as_bytes()).expect("send request");
    extra
        .set_read_timeout(Some(STILL_WAITING))
        .expect("set read timeout");
    let mut first = [0_u8];
    let waiting = extra.read(&mut first).expect_err("connection 257 waits");
    assert!(matches!(
        waiting.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
    drop(open.pop());
    extra.set_read_timeout(None).expect("set read timeout");
    let mut response = Vec::new();
    extra.read_to_end(&mut response).expect("read response");
    assert!(status(&response).contains("200"), "{}", status(&response));
}

#[test]
fn an_unknown_address_is_answered_before_its_body_arrives() {
    let server = Server::start("unknown-body");
    let mut stream = server.connect();
    let head =
        format!("POST /ping/{UNKNOWN} HTTP/1.1\r\nHost: x\r\nContent-Length: 1000000\r\n\r\n");
    let sent = Instant::now();
    stream.write_all(head.as_bytes()).expect("send head");
    let mut start = [0_u8; 12];
    stream.read_exact(&mut start).expect("read status");
    assert_eq!(&start, b"HTTP/1.1 404");
    assert!(sent.elapsed() < AT_ONCE, "{:?}", sent.elapsed());
}

#[test]
fn a_connection_that_breaks_in_the_body_leaves_one_report_with_what_arrived() {
    let server = Server::start("broken-body");
    let mut stream = server.connect();
    let head =
        format!("POST /ping/{CHECK} HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf a log");
    stream.write_all(head.as_bytes()).expect("send");
    server.wait_for_number("SELECT count(*) FROM reports WHERE log_state = 2", 1);
    drop(stream);
    server.wait_for_number(
        "SELECT count(*) FROM reports WHERE log_state = 2 AND log = CAST('half a log' AS BLOB)",
        1,
    );
    assert_eq!(server.number("SELECT count(*) FROM reports"), 1);
}

#[test]
fn a_report_needs_no_session_and_no_remote_user() {
    let proxies: [&[(&str, &str)]; 3] = [
        &[],
        &[("PINGD_TRUSTED_PROXIES", "127.0.0.1")],
        &[("PINGD_TRUSTED_PROXIES", "10.9.9.9")],
    ];
    for (number, environment) in proxies.into_iter().enumerate() {
        let server = Server::start_with(&format!("open-{number}"), environment);
        for method in ["GET", "POST"] {
            let answer = server.status_of(&format!("{method} /ping/{CHECK}"));
            assert_eq!(answer, "HTTP/1.1 200 OK", "{environment:?}");
        }
        assert_eq!(server.number("SELECT count(*) FROM reports"), 2);
    }
}

#[test]
fn head_stores_nothing_on_a_real_connection() {
    let server = Server::start("head");
    let answer = server.status_of(&format!("HEAD /ping/{CHECK}"));
    assert_eq!(answer, "HTTP/1.1 405 Method Not Allowed");
    assert_eq!(server.number("SELECT count(*) FROM reports"), 0);
}
