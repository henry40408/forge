mod common;

use common::{CHECK, POLL, Server};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const REFUSAL_DEADLINE: Duration = Duration::from_secs(4);
const SHUTTING_DOWN: &str = "shutting down";
const LIMIT_REACHED: &str = "shutdown limit reached";
const LOG: &str = "finished";

fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8];
        stream.read_exact(&mut byte).expect("read head byte");
        head.push(byte[0]);
    }
    String::from_utf8(head).expect("utf-8 head")
}

fn open_report(server: &Server) -> TcpStream {
    let mut stream = server.connect();
    let head = format!(
        "POST /ping/{CHECK} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        LOG.len()
    );
    stream.write_all(head.as_bytes()).expect("send head");
    let interim = read_head(&mut stream);
    assert!(interim.starts_with("HTTP/1.1 100 Continue"), "{interim}");
    stream
}

fn finish_report(mut stream: TcpStream) {
    stream.write_all(LOG.as_bytes()).expect("send body");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.ends_with("OK"), "{response}");
}

fn wait_until_refused(port: u16) {
    let deadline = Instant::now() + REFUSAL_DEADLINE;
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < deadline, "connections still accepted");
        std::thread::sleep(POLL);
    }
}

fn assert_clean_exit(server: &mut Server) {
    let status = server.wait_for_exit();
    assert!(status.success(), "{status}");
    assert!(server.has_line(SHUTTING_DOWN), "{:?}", server.lines());
    assert!(!server.has_line(LIMIT_REACHED), "{:?}", server.lines());
}

#[test]
fn idle_server_exits_cleanly_on_sigterm() {
    let mut server = Server::start("term");
    server.signal("TERM");
    assert_clean_exit(&mut server);
}

#[test]
fn idle_server_exits_cleanly_on_sigint() {
    let mut server = Server::start("int");
    server.signal("INT");
    assert_clean_exit(&mut server);
}

#[test]
fn idle_connections_do_not_hold_the_exit() {
    let mut server = Server::start("idle-connections");
    let _silent = server.connect();
    server.signal("TERM");
    assert_clean_exit(&mut server);
}

#[test]
fn open_report_finishes_and_new_connections_are_refused() {
    let mut server = Server::start("open-request");
    let request = open_report(&server);
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    wait_until_refused(server.http);
    finish_report(request);
    assert_clean_exit(&mut server);
    assert_eq!(
        server.number("SELECT count(*) FROM reports WHERE log = CAST('finished' AS BLOB)"),
        1
    );
}

#[test]
fn messages_that_were_not_sent_stay() {
    let seed = "INSERT INTO deliveries (channel_id, check_id, event, at)
                VALUES (1, 1, 1, unixepoch())";
    let mut server = Server::start_seeded("unsent", &[], seed);
    server.wait_for_number("SELECT count(*) FROM channels WHERE problem = 1", 1);
    server.signal("TERM");
    assert_clean_exit(&mut server);
    assert_eq!(server.number("SELECT count(*) FROM deliveries"), 1);
}

#[test]
fn a_check_that_became_overdue_while_stopped_gets_a_new_grace_time() {
    let seed = "UPDATE checks SET last_at = unixepoch() - 90000, ended_at = unixepoch() - 90000,
                due_at = unixepoch() - 86400, deadline_at = unixepoch() - 85800 WHERE id = 1";
    let server = Server::start_seeded("restart", &[], seed);
    server.wait_for_number(
        "SELECT count(*) FROM checks WHERE id = 1 AND deadline_at > unixepoch() + 500",
        1,
    );
    assert_eq!(server.number("SELECT alerted FROM checks WHERE id = 1"), 0);
    assert_eq!(server.number("SELECT count(*) FROM deliveries"), 0);
}
