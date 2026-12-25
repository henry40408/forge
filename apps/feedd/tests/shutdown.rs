use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(10);
const WAIT_GUARD: Duration = Duration::from_secs(30);
const REFUSAL_DEADLINE: Duration = Duration::from_secs(4);
const LIMIT_MIN: Duration = Duration::from_secs(4);
const DOCKER_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const LISTENING: &str = "listening on ";
const SHUTTING_DOWN: &str = "shutting down";
const LIMIT_REACHED: &str = "shutdown limit reached";
const LOGIN_BODY: &str = "username=nobody&password=secret";

struct Server {
    child: Child,
    log: Arc<Mutex<Vec<String>>>,
    reader: Option<JoinHandle<()>>,
    directory: PathBuf,
    port: u16,
}

impl Server {
    fn start(test: &str) -> Self {
        let directory = fresh_directory(test);
        let database = directory.join("feedd.sqlite3");
        Self::start_with(directory, &database)
    }

    fn start_with(directory: PathBuf, database: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_feedd"))
            .env("FEEDD_ADDR", "127.0.0.1:0")
            .env("FEEDD_DATABASE", database)
            .env_remove("FEEDD_TRUSTED_PROXIES")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start feedd");
        let log = Arc::new(Mutex::new(Vec::new()));
        let reader = collect_lines(child.stderr.take().expect("piped stderr"), Arc::clone(&log));
        let mut server = Server {
            child,
            log,
            reader: Some(reader),
            directory,
            port: 0,
        };
        server.port = server.wait_for_listening();
        server
    }

    fn wait_for_listening(&self) -> u16 {
        let line = self.wait_for_line(LISTENING);
        let address: SocketAddr = line
            .split(LISTENING)
            .nth(1)
            .and_then(|text| text.parse().ok())
            .expect("listen address in log");
        address.port()
    }

    fn wait_for_line(&self, wanted: &str) -> String {
        let deadline = Instant::now() + WAIT_GUARD;
        loop {
            if let Some(line) = self.find_line(wanted) {
                return line;
            }
            assert!(
                Instant::now() < deadline,
                "no log line containing {wanted:?}: {:?}",
                self.lines()
            );
            std::thread::sleep(POLL);
        }
    }

    fn find_line(&self, wanted: &str) -> Option<String> {
        self.lines().into_iter().find(|line| line.contains(wanted))
    }

    fn has_line(&self, wanted: &str) -> bool {
        self.find_line(wanted).is_some()
    }

    fn lines(&self) -> Vec<String> {
        self.log.lock().expect("log lock").clone()
    }

    fn signal(&self, name: &str) {
        let status = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.child.id().to_string())
            .stdin(Stdio::null())
            .status()
            .expect("run kill");
        assert!(status.success(), "kill -{name} failed");
    }

    fn wait_for_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT_GUARD;
        loop {
            if let Some(status) = self.child.try_wait().expect("poll feedd") {
                self.join_reader();
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "feedd did not exit within {WAIT_GUARD:?}: {:?}",
                self.lines()
            );
            std::thread::sleep(POLL);
        }
    }

    fn join_reader(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.join_reader();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn fresh_directory(test: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("feedd-shutdown-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create temporary directory");
    directory
}

fn collect_lines(stderr: ChildStderr, log: Arc<Mutex<Vec<String>>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            log.lock().expect("log lock").push(line);
        }
    })
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(WAIT_GUARD))
        .expect("set read timeout");
    stream
}

fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8];
        stream.read_exact(&mut byte).expect("read head byte");
        head.push(byte[0]);
    }
    String::from_utf8(head).expect("utf-8 head")
}

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .and_then(|value| value.trim().parse().ok())
        .expect("content-length header")
}

fn keep_alive_get(stream: &mut TcpStream, port: u16) -> String {
    let request = format!("GET /login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    stream.write_all(request.as_bytes()).expect("send get");
    let head = read_head(stream);
    let mut body = vec![0_u8; content_length(&head)];
    stream.read_exact(&mut body).expect("read get body");
    format!("{head}{}", String::from_utf8(body).expect("utf-8 body"))
}

fn open_login(port: u16) -> TcpStream {
    let mut stream = connect(port);
    let head = format!(
        "POST /login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        LOGIN_BODY.len()
    );
    stream.write_all(head.as_bytes()).expect("send login head");
    let interim = read_head(&mut stream);
    assert!(interim.starts_with("HTTP/1.1 100 Continue"), "{interim}");
    stream
}

fn finish_login(mut stream: TcpStream) -> String {
    stream
        .write_all(LOGIN_BODY.as_bytes())
        .expect("send login body");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("read login response");
    response
}

fn assert_unknown_user_answer(response: &str) {
    assert!(
        response.starts_with("HTTP/1.1 401 Unauthorized"),
        "{response}"
    );
    assert!(response.ends_with("</html>"), "{response}");
}

fn wait_until_refused(port: u16) {
    let deadline = Instant::now() + REFUSAL_DEADLINE;
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "new connections still accepted after {REFUSAL_DEADLINE:?}"
        );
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
    let mut server = Server::start("idle_server_exits_cleanly_on_sigterm");
    server.signal("TERM");
    assert_clean_exit(&mut server);
}

#[test]
fn idle_server_exits_cleanly_on_sigint() {
    let mut server = Server::start("idle_server_exits_cleanly_on_sigint");
    server.signal("INT");
    assert_clean_exit(&mut server);
}

#[test]
fn silent_and_idle_connections_do_not_hold_the_exit() {
    let mut server = Server::start("silent_and_idle_connections_do_not_hold_the_exit");
    let _silent = connect(server.port);
    let mut keep_alive = connect(server.port);
    let response = keep_alive_get(&mut keep_alive, server.port);
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    server.signal("TERM");
    assert_clean_exit(&mut server);
}

#[test]
fn open_request_finishes_after_shutdown_starts() {
    let mut server = Server::start("open_request_finishes_after_shutdown_starts");
    let request = open_login(server.port);
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    assert_unknown_user_answer(&finish_login(request));
    assert_clean_exit(&mut server);
}

#[test]
fn new_connections_are_refused_while_a_request_is_open() {
    let mut server = Server::start("new_connections_are_refused_while_a_request_is_open");
    let request = open_login(server.port);
    server.signal("TERM");
    server.wait_for_line(SHUTTING_DOWN);
    wait_until_refused(server.port);
    assert_unknown_user_answer(&finish_login(request));
    assert_clean_exit(&mut server);
}

#[test]
fn request_that_never_finishes_hits_the_limit() {
    let mut server = Server::start("request_that_never_finishes_hits_the_limit");
    let _request = open_login(server.port);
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
fn texts_missing_from_the_database_are_stored_before_the_server_listens() {
    let first = Server::start("texts-first");
    let database = first.directory.join("feedd.sqlite3");
    let conn = rusqlite::Connection::open(&database).expect("open database");
    conn.execute_batch(
        "INSERT INTO users (id, username, password_hash, is_admin) VALUES (1, 'alice', 'hash', 1);
         INSERT INTO feeds (id, user_id, url, title, site_url) VALUES (1, 1, 'http://127.0.0.1:1/', 'Blog', 'http://127.0.0.1:1/');
         INSERT INTO articles (id, feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 1, 'a', 'a', 0, 0, '<p>old  body</p>');",
    )
    .expect("insert an article without text");
    let _second = Server::start_with(fresh_directory("texts-second"), &database);
    let text: String = conn
        .query_row("SELECT text FROM article_texts", [], |row| row.get(0))
        .expect("stored text");
    assert_eq!(text, "old body");
}
