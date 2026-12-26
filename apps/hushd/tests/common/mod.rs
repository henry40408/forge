#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const POLL: Duration = Duration::from_millis(10);
pub const WAIT_GUARD: Duration = Duration::from_secs(30);
pub const TOKEN: &str = "s3cretTokenOfAlicesPhn";
pub const BLOCKED: &str = "blocked.example";
pub const LISTED: &str = "listed.example";
const LISTENING: &str = "listening on ";

pub fn fresh_directory(test: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("hushd-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create temporary directory");
    directory
}

pub fn prepare_database(path: &Path) -> rusqlite::Connection {
    let mut conn = rusqlite::Connection::open(path).expect("open database");
    let mut migrations = auth::MIGRATIONS.to_vec();
    migrations.push(include_str!("../../migrations/0001_hushd.sql"));
    db_migrate::migrate(&mut conn, &migrations).expect("migrate");
    conn.execute_batch(&format!(
        "DELETE FROM upstreams;
         INSERT INTO users (id, username, is_admin) VALUES (1, 'alice', 1), (2, 'bob', 0), (3, 'carol', 0);
         UPDATE users SET disabled_at = 1 WHERE id = 3;
         INSERT INTO devices (id, user_id, name, token, origin, created_at)
         VALUES (1, 1, 'Phone', '{TOKEN}', 'https://dns.example.com', 0),
                (2, 3, 'Gone', 'tokenOfADisabledUserXx', 'https://dns.example.com', 0);
         INSERT INTO domain_rules (domain, action) VALUES ('{BLOCKED}', 'block');
         INSERT INTO lists (id, name, url, fetched_at, attempted_at, rules, skipped)
         VALUES (1, 'Seed', 'http://127.0.0.1:1/list', 9999999999, 9999999999, 1, 0);
         INSERT INTO list_bodies VALUES (1, CAST('{LISTED}' AS BLOB));"
    ))
    .expect("seed database");
    conn
}

fn free_dns_address() -> SocketAddr {
    loop {
        let udp = UdpSocket::bind("127.0.0.1:0").expect("bind");
        let address = udp.local_addr().expect("address");
        if TcpListener::bind(address).is_ok() {
            return address;
        }
    }
}

pub struct Server {
    pub child: Child,
    log: Arc<Mutex<Vec<String>>>,
    reader: Option<JoinHandle<()>>,
    pub directory: PathBuf,
    pub http: u16,
    pub dns: SocketAddr,
}

impl Server {
    pub fn start(test: &str) -> Self {
        Self::start_with(test, &[])
    }

    pub fn start_with(test: &str, environment: &[(&str, &str)]) -> Self {
        let directory = fresh_directory(test);
        let database = directory.join("hushd.sqlite3");
        drop(prepare_database(&database));
        let dns = free_dns_address();
        let mut child = Command::new(env!("CARGO_BIN_EXE_hushd"))
            .env_remove("HUSHD_TRUSTED_PROXIES")
            .env("HUSHD_ADDR", "127.0.0.1:0")
            .env("HUSHD_DNS_ADDR", dns.to_string())
            .env("HUSHD_DATABASE", &database)
            .envs(environment.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start hushd");
        let log = Arc::new(Mutex::new(Vec::new()));
        let reader = collect_lines(child.stderr.take().expect("piped stderr"), Arc::clone(&log));
        let mut server = Server {
            child,
            log,
            reader: Some(reader),
            directory,
            http: 0,
            dns,
        };
        server.wait_for_line(&format!("dns listening on {dns}"));
        server.http = server.wait_for_http();
        server
    }

    pub fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.directory.join("hushd.sqlite3")).expect("open database")
    }

    fn wait_for_http(&self) -> u16 {
        self.wait_until(|line| line.contains(LISTENING) && !line.contains("dns listening"))
            .split(LISTENING)
            .nth(1)
            .and_then(|text| text.parse::<SocketAddr>().ok())
            .expect("listen address in log")
            .port()
    }

    fn wait_until(&self, wanted: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + WAIT_GUARD;
        loop {
            if let Some(line) = self.lines().into_iter().find(|line| wanted(line)) {
                return line;
            }
            assert!(
                Instant::now() < deadline,
                "missing log line: {:?}",
                self.lines()
            );
            std::thread::sleep(POLL);
        }
    }

    pub fn wait_for_line(&self, wanted: &str) -> String {
        self.wait_until(|line| line.contains(wanted))
    }

    pub fn has_line(&self, wanted: &str) -> bool {
        self.lines().iter().any(|line| line.contains(wanted))
    }

    pub fn lines(&self) -> Vec<String> {
        self.log.lock().expect("log lock").clone()
    }

    pub fn signal(&self, name: &str) {
        let status = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.child.id().to_string())
            .stdin(Stdio::null())
            .status()
            .expect("run kill");
        assert!(status.success(), "kill -{name} failed");
    }

    pub fn wait_for_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT_GUARD;
        loop {
            if let Some(status) = self.child.try_wait().expect("poll hushd") {
                self.join_reader();
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "hushd did not exit: {:?}",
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

    pub fn ask_udp(&self, name: &str) -> Vec<u8> {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("bind");
        socket.set_read_timeout(Some(WAIT_GUARD)).expect("timeout");
        socket.send_to(&question(name), self.dns).expect("send");
        let mut reply = [0_u8; 4096];
        let length = socket.recv(&mut reply).expect("a DNS reply");
        reply[..length].to_vec()
    }

    pub fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.http)).expect("connect");
        stream
            .set_read_timeout(Some(WAIT_GUARD))
            .expect("set read timeout");
        stream
    }

    pub fn request(&self, head: &str, body: &[u8]) -> Vec<u8> {
        let mut stream = self.connect();
        let head = format!(
            "{head}\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let request = [head.as_bytes(), body].concat();
        stream.write_all(&request).expect("send request");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read response");
        response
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

fn collect_lines(stderr: ChildStderr, log: Arc<Mutex<Vec<String>>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            log.lock().expect("log lock").push(line);
        }
    })
}

pub fn question(name: &str) -> Vec<u8> {
    let mut packet = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.extend_from_slice(&[0, 0, 1, 0, 1]);
    packet
}

pub fn status(response: &[u8]) -> String {
    let line = response
        .split(|byte| *byte == b'\r')
        .next()
        .unwrap_or_default();
    String::from_utf8_lossy(line).into_owned()
}
