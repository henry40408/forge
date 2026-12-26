#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const POLL: Duration = Duration::from_millis(10);
pub const WAIT_GUARD: Duration = Duration::from_secs(30);
pub const CHECK: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
pub const QUIET: &str = "f9e8d7c6-b5a4-4938-a716-253443526170";
pub const UNKNOWN: &str = "0badc0de-0bad-4bad-8bad-0badc0debad0";
pub const NTFY_TOKEN: &str = "tk_secretNtfyToken";
pub const PUSHOVER_TOKEN: &str = "secretPushoverApiToken";
pub const TOPIC: &str = "secretTopicOfAlice";
pub const USER_KEY: &str = "uSeCrEtUsErKeYoFaLiCe123456789";
const LISTENING: &str = "listening on ";

pub fn fresh_directory(test: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("pingd-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create temporary directory");
    directory
}

pub fn prepare_database(path: &Path) -> rusqlite::Connection {
    let mut conn = rusqlite::Connection::open(path).expect("open database");
    let mut migrations = auth::MIGRATIONS.to_vec();
    migrations.push(include_str!("../../migrations/0001_pingd.sql"));
    db_migrate::migrate(&mut conn, &migrations).expect("migrate");
    let check = CHECK.replace('-', "");
    let quiet = QUIET.replace('-', "");
    conn.execute_batch(&format!(
        "INSERT INTO users (id, username, is_admin) VALUES (1, 'alice', 1), (2, 'bob', 0);
         UPDATE settings SET ntfy_url = 'http://127.0.0.1:1', ntfy_token = '{NTFY_TOKEN}',
             pushover_token = '{PUSHOVER_TOKEN}';
         INSERT INTO projects (id, user_id, name) VALUES (1, 1, 'Home');
         INSERT INTO channels (id, project_id, name, kind, target, lang)
         VALUES (1, 1, 'ntfy', 1, '{TOPIC}', 1), (2, 1, 'pushover', 2, '{USER_KEY}', 1);
         INSERT INTO checks (id, project_id, name, uuid, by_cron, every, cron, zone, grace, run_limit)
         VALUES (1, 1, 'backup', X'{check}', 0, 3600, '', 'UTC', 600, 600),
                (2, 1, 'photos', X'{quiet}', 0, 3600, '', 'UTC', 600, 600);
         INSERT INTO check_channels (check_id, channel_id) VALUES (1, 1);"
    ))
    .expect("seed database");
    conn
}

pub struct Server {
    pub child: Child,
    log: Arc<Mutex<Vec<String>>>,
    reader: Option<JoinHandle<()>>,
    pub directory: PathBuf,
    pub http: u16,
}

impl Server {
    pub fn start(test: &str) -> Self {
        Self::start_with(test, &[])
    }

    pub fn start_with(test: &str, environment: &[(&str, &str)]) -> Self {
        Self::start_seeded(test, environment, "")
    }

    pub fn start_seeded(test: &str, environment: &[(&str, &str)], seed: &str) -> Self {
        let directory = fresh_directory(test);
        let database = directory.join("pingd.sqlite3");
        prepare_database(&database)
            .execute_batch(seed)
            .expect("extra seed");
        let mut child = Command::new(env!("CARGO_BIN_EXE_pingd"))
            .env_remove("PINGD_TRUSTED_PROXIES")
            .env("PINGD_ADDR", "127.0.0.1:0")
            .env("PINGD_DATABASE", &database)
            .envs(environment.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start pingd");
        let log = Arc::new(Mutex::new(Vec::new()));
        let reader = collect_lines(child.stderr.take().expect("piped stderr"), Arc::clone(&log));
        let mut server = Server {
            child,
            log,
            reader: Some(reader),
            directory,
            http: 0,
        };
        server.http = server.wait_for_http();
        server
    }

    pub fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.directory.join("pingd.sqlite3")).expect("open database")
    }

    pub fn number(&self, sql: &str) -> i64 {
        self.database()
            .query_row(sql, [], |row| row.get(0))
            .expect("query a number")
    }

    pub fn wait_for_number(&self, sql: &str, wanted: i64) {
        let deadline = Instant::now() + WAIT_GUARD;
        while self.number(sql) != wanted {
            assert!(Instant::now() < deadline, "{sql} is not {wanted}");
            std::thread::sleep(POLL);
        }
    }

    fn wait_for_http(&self) -> u16 {
        self.wait_for_line(LISTENING)
            .split(LISTENING)
            .nth(1)
            .and_then(|text| text.parse::<SocketAddr>().ok())
            .expect("listen address in log")
            .port()
    }

    pub fn wait_for_line(&self, wanted: &str) -> String {
        let deadline = Instant::now() + WAIT_GUARD;
        loop {
            if let Some(line) = self.lines().into_iter().find(|line| line.contains(wanted)) {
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
            if let Some(status) = self.child.try_wait().expect("poll pingd") {
                self.join_reader();
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "pingd did not exit: {:?}",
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

    pub fn status_of(&self, line: &str) -> String {
        status(&self.request(&format!("{line} HTTP/1.1"), &[]))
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

pub fn status(response: &[u8]) -> String {
    let line = response
        .split(|byte| *byte == b'\r')
        .next()
        .unwrap_or_default();
    String::from_utf8_lossy(line).into_owned()
}
