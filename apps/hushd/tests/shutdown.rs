mod common;

use common::{BLOCKED, LISTED, POLL, Server, TOKEN, WAIT_GUARD, question, status};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const REFUSAL_DEADLINE: Duration = Duration::from_secs(4);
const LIMIT_MIN: Duration = Duration::from_secs(4);
const DOCKER_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTTING_DOWN: &str = "shutting down";
const LIMIT_REACHED: &str = "shutdown limit reached";
const LOGIN_BODY: &str = "username=nobody&password=secret";

fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8];
        stream.read_exact(&mut byte).expect("read head byte");
        head.push(byte[0]);
    }
    String::from_utf8(head).expect("utf-8 head")
}

fn open_login(server: &Server) -> TcpStream {
    let mut stream = server.connect();
    let head = format!(
        "POST /login HTTP/1.1\r\nHost: x\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        LOGIN_BODY.len()
    );
    stream.write_all(head.as_bytes()).expect("send login head");
    let interim = read_head(&mut stream);
    assert!(interim.starts_with("HTTP/1.1 100 Continue"), "{interim}");
    stream
}

fn finish_login(mut stream: TcpStream) {
    stream.write_all(LOGIN_BODY.as_bytes()).expect("send body");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    assert!(response.starts_with("HTTP/1.1 401"), "{response}");
    assert!(response.ends_with("</html>"), "{response}");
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

fn logged_queries(server: &Server) -> i64 {
    server
        .database()
        .query_row("SELECT count(*) FROM logs", [], |row| row.get(0))
        .expect("count logs")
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
    let _silent_dns = TcpStream::connect(server.dns).expect("connect to DNS");
    server.signal("TERM");
    assert_clean_exit(&mut server);
}

#[test]
fn open_request_finishes_and_new_connections_are_refused() {
    let mut server = Server::start("open-request");
    let request = open_login(&server);
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    wait_until_refused(server.http);
    wait_until_refused(server.dns.port());
    finish_login(request);
    assert_clean_exit(&mut server);
}

#[test]
fn request_that_never_finishes_hits_the_limit() {
    let mut server = Server::start("limit");
    let _request = open_login(&server);
    let signalled = Instant::now();
    server.signal("TERM");
    let status = server.wait_for_exit();
    let waited = signalled.elapsed();
    assert!(status.success(), "{status}");
    assert!(server.has_line(LIMIT_REACHED), "{:?}", server.lines());
    assert!(
        (LIMIT_MIN..DOCKER_STOP_TIMEOUT).contains(&waited),
        "exited after {waited:?}"
    );
}

#[test]
fn queued_log_entries_are_written_on_sigterm() {
    let mut server = Server::start("queued-logs");
    for _ in 0..3 {
        server.ask_udp(BLOCKED);
    }
    assert_eq!(logged_queries(&server), 0);
    server.signal("TERM");
    assert_clean_exit(&mut server);
    assert_eq!(logged_queries(&server), 3);
}

#[test]
fn a_slow_list_download_does_not_lose_the_queued_entries() {
    let lists = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/list", lists.local_addr().expect("address"));
    let environment = [("HUSHD_TRUSTED_PROXIES", "127.0.0.1")];
    let mut server = Server::start_with("slow-list", &environment);
    server.ask_udp(BLOCKED);
    let body = format!("name=Slow&url={url}");
    let mut request = server.connect();
    let head = format!(
        "POST /lists HTTP/1.1\r\nHost: x\r\nRemote-User: alice\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    request.write_all(head.as_bytes()).expect("send");
    lists.set_nonblocking(true).expect("nonblocking");
    let deadline = Instant::now() + WAIT_GUARD;
    let _download = loop {
        if let Ok(connection) = lists.accept() {
            break connection;
        }
        assert!(Instant::now() < deadline, "no download started");
        std::thread::sleep(POLL);
    };
    server.ask_udp(BLOCKED);
    server.signal("TERM");
    let status = server.wait_for_exit();
    assert!(status.success(), "{status}");
    assert_eq!(logged_queries(&server), 2);
}

#[test]
fn the_first_answer_already_has_the_rules_and_the_devices() {
    let server = Server::start("startup");
    let reply = server.ask_udp(BLOCKED);
    assert_eq!(reply[reply.len() - 4..], [0, 0, 0, 0]);
    let listed = server.ask_udp(LISTED);
    assert_eq!(listed[listed.len() - 4..], [0, 0, 0, 0]);
    let ask = |token: &str| {
        let head =
            format!("POST /dns-query/{token} HTTP/1.1\r\nContent-Type: application/dns-message");
        status(&server.request(&head, &question(BLOCKED)))
    };
    assert_eq!(ask(TOKEN), "HTTP/1.1 200 OK");
    assert_eq!(ask("tokenOfADisabledUserXx"), "HTTP/1.1 404 Not Found");
}

#[test]
fn a_taken_dns_address_stops_the_start_with_a_clear_message() {
    let taken = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
    let address = taken.local_addr().expect("address").to_string();
    let directory = common::fresh_directory("taken");
    drop(common::prepare_database(&directory.join("hushd.sqlite3")));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_hushd"))
        .env_remove("HUSHD_TRUSTED_PROXIES")
        .env("HUSHD_ADDR", "127.0.0.1:0")
        .env("HUSHD_DNS_ADDR", &address)
        .env("HUSHD_DATABASE", directory.join("hushd.sqlite3"))
        .output()
        .expect("run hushd");
    let _ = std::fs::remove_dir_all(directory);
    assert!(!output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains(&address), "{log}");
}

fn open_doh(server: &Server) -> TcpStream {
    let mut stream = server.connect();
    let head = format!(
        "POST /dns-query/{TOKEN} HTTP/1.1\r\nHost: x\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        question(BLOCKED).len()
    );
    stream.write_all(head.as_bytes()).expect("send DoH head");
    let interim = read_head(&mut stream);
    assert!(interim.starts_with("HTTP/1.1 100 Continue"), "{interim}");
    stream
}

fn finish_doh(mut stream: TcpStream) {
    stream.write_all(&question(BLOCKED)).expect("send body");
    let answer = read_head(&mut stream);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

#[test]
fn entries_that_arrive_during_the_drain_are_written_before_the_limit() {
    let mut server = Server::start("drain");
    let _request = open_login(&server);
    let doh = open_doh(&server);
    server.ask_udp(BLOCKED);
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    wait_until_refused(server.http);
    finish_doh(doh);
    assert!(server.wait_for_exit().success());
    assert_eq!(logged_queries(&server), 2);
}

#[test]
fn a_stuck_database_does_not_hold_the_exit_past_five_seconds() {
    let mut server = Server::start("stuck-database");
    let doh = open_doh(&server);
    let lock = server.database();
    lock.execute_batch("BEGIN IMMEDIATE").expect("lock");
    server.ask_udp(BLOCKED);
    let signalled = Instant::now();
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    finish_doh(doh);
    assert!(server.wait_for_exit().success());
    let waited = signalled.elapsed();
    assert!(waited < Duration::from_secs(8), "exited after {waited:?}");
}
