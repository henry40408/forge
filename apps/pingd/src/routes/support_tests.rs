use crate::clock::{Clock, Reading};
use crate::notify::Notifier;
use crate::ping::Rates;
use crate::routes;
use crate::state::{AppState, lock_db};
use crate::watch::Alarm;
use auth::Auth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::header::{ACCEPT_LANGUAGE, CONTENT_TYPE, LOCATION};
use axum::http::request::Builder;
use axum::http::{HeaderMap, Request, StatusCode};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use ui::Lang;

pub const ADMIN: &str = "alice";
pub const USER: &str = "bob";
pub const OTHER: &str = "carol";
pub const ORIGIN: &str = "https://pingd.example.com";
pub const NTFY: &str = "https://ntfy.example.com";
pub const NTFY_TOKEN: &str = "tk_ntfySecret0123";
pub const PUSHOVER_TOKEN: &str = "poSecret4567";
pub const USER_KEY: &str = "uQiRzpo4DXghDmr9QzzfQu27cmVRsG";
pub const NOW: i64 = 1_800_000_000;
pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;
pub const NOWHERE: &str = "http://127.0.0.1:1";
const PROXY: &str = "10.0.0.1:4000";

pub struct App {
    pub state: AppState,
    pub router: Router,
}

pub struct Page {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Page {
    pub fn text(&self) -> String {
        visible(&self.body)
    }

    pub fn assert_ok(&self) {
        assert_eq!(self.status, StatusCode::OK, "{}", self.body);
    }

    pub fn assert_shows(&self, wanted: &str) {
        let text = self.text();
        assert!(text.contains(wanted), "no {wanted:?} in {text}");
    }

    pub fn assert_hides(&self, unwanted: &str) {
        let text = self.text();
        assert!(!text.contains(unwanted), "{unwanted:?} in {text}");
    }

    pub fn assert_has(&self, markup: &str) {
        assert!(self.body.contains(markup), "no {markup:?} in {}", self.body);
    }

    pub fn assert_lacks(&self, markup: &str) {
        assert!(!self.body.contains(markup), "{markup:?} in {}", self.body);
    }

    pub fn assert_state(&self, element: &str, look: &str, text: &str) {
        self.assert_has(&format!(
            r#"<{element} class="state{look}">{text}</{element}>"#
        ));
    }

    pub fn assert_in_order(&self, wanted: &[&str]) {
        let text = self.text();
        let mut rest = text.as_str();
        for part in wanted {
            let Some(found) = rest.find(part) else {
                panic!("no {part:?} in order {wanted:?} in {text}");
            };
            rest = &rest[found + part.len()..];
        }
    }

    pub fn location(&self) -> (String, BTreeMap<String, String>) {
        assert_eq!(self.status, StatusCode::SEE_OTHER, "{}", self.body);
        let target = self.headers[LOCATION].to_str().unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let pairs = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        (path.to_owned(), pairs)
    }

    pub fn assert_redirect(&self, path: &str, pairs: &[(&str, &str)]) {
        let pairs: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        assert_eq!(self.location(), (path.to_owned(), pairs));
    }

    pub fn assert_rejected(&self, message: &str) {
        assert_eq!(self.status, StatusCode::BAD_REQUEST, "{}", self.body);
        self.assert_has(r#"role="alert""#);
        self.assert_shows(message);
    }

    pub fn tag(&self, element: &str, wanted: &[(&str, &str)]) -> Option<&str> {
        let wanted: Vec<String> = wanted
            .iter()
            .map(|(name, value)| format!(r#" {name}="{value}""#))
            .collect();
        self.body
            .split(&format!("<{element}"))
            .skip(1)
            .filter_map(|rest| rest.split_once('>').map(|(tag, _)| tag))
            .find(|tag| wanted.iter().all(|part| tag.contains(part.as_str())))
    }

    pub fn assert_field(&self, name: &str, typed: &str) {
        let tag = self.tag("input", &[("name", name)]);
        let tag = tag.unwrap_or_else(|| panic!("no field {name} in {}", self.body));
        let value = format!(r#" value="{}""#, ui::escape(typed));
        assert!(tag.contains(&value), "{name} is not {typed:?} in {tag}");
    }
}

pub fn visible(html: &str) -> String {
    let mut text = String::new();
    let mut inside = false;
    for character in html.chars() {
        match character {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => text.push(character),
            _ => {}
        }
    }
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub fn moment(unix: i64) -> String {
    visible(&ui::time_element(unix))
}

pub fn uuid_text(check: i64) -> String {
    format!("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaa{check:02x}")
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    New,
    Normal,
    Running,
    RanLong,
    Failed,
    Late,
    Paused,
}

#[derive(Default)]
struct Times {
    last_at: Option<i64>,
    ended_at: Option<i64>,
    failed: bool,
    open_since: Option<i64>,
    due_at: Option<i64>,
    deadline_at: Option<i64>,
    alerted: bool,
    paused: bool,
}

fn ended(at: i64) -> Times {
    Times {
        last_at: Some(at),
        ended_at: Some(at),
        due_at: Some(at + DAY),
        deadline_at: Some(at + DAY + HOUR),
        ..Times::default()
    }
}

fn open(since: i64) -> Times {
    Times {
        last_at: Some(since),
        ended_at: Some(since - DAY),
        open_since: Some(since),
        due_at: Some(since),
        deadline_at: Some(since + HOUR),
        ..Times::default()
    }
}

fn times(state: State) -> Times {
    match state {
        State::New => Times::default(),
        State::Normal => ended(NOW - HOUR),
        State::Running => open(NOW - 10 * MINUTE),
        State::RanLong => Times {
            alerted: true,
            ..open(NOW - 2 * HOUR)
        },
        State::Failed => Times {
            failed: true,
            alerted: true,
            ..ended(NOW - HOUR)
        },
        State::Late => Times {
            alerted: true,
            ..ended(NOW - 2 * DAY)
        },
        State::Paused => Times {
            paused: true,
            ..ended(NOW - HOUR)
        },
    }
}

pub struct Report<'a> {
    pub at: i64,
    pub failed: bool,
    pub exit_code: Option<u8>,
    pub took: Option<i64>,
    pub log: &'a [u8],
    pub log_state: i64,
}

impl Default for Report<'_> {
    fn default() -> Self {
        Report {
            at: NOW - HOUR,
            failed: false,
            exit_code: None,
            took: None,
            log: b"",
            log_state: 0,
        }
    }
}

fn database() -> Arc<Mutex<Connection>> {
    let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
    conn.execute_batch(
        "INSERT INTO users (id, username, is_admin)
         VALUES (1, 'alice', 1), (2, 'bob', 0), (3, 'carol', 0);",
    )
    .unwrap();
    Arc::new(Mutex::new(conn))
}

fn fixed_clock() -> Clock {
    Clock::with(|| Reading {
        wall: NOW,
        monotonic: 0,
    })
}

impl App {
    pub fn new() -> App {
        App::with_pushover(NOWHERE)
    }

    pub fn with_pushover(url: &str) -> App {
        App::build(vec![PROXY.parse::<SocketAddr>().unwrap().ip()], url)
    }

    pub fn with_passwords() -> App {
        App::build(Vec::new(), NOWHERE)
    }

    fn build(proxies: Vec<std::net::IpAddr>, pushover_url: &str) -> App {
        let db = database();
        let auth = Auth::new(Arc::clone(&db), proxies, crate::html::page).unwrap();
        let clock = fixed_clock();
        let notifier =
            Notifier::new(Arc::clone(&db), clock.clone()).with_pushover_url(pushover_url);
        let state = AppState {
            auth,
            db,
            alarm: Alarm::default(),
            notifier,
            rates: Arc::new(Rates::default()),
            clock,
        };
        let router = routes::router(state.clone());
        App { state, router }
    }

    pub async fn send(&self, request: Request<Body>) -> Page {
        send(self.router.clone(), request).await
    }

    pub async fn get(&self, user: &str, uri: &str) -> Page {
        self.get_in(user, uri, Lang::ZhHant).await
    }

    pub async fn get_in(&self, user: &str, uri: &str, lang: Lang) -> Page {
        let builder = request(user, "GET", uri, lang);
        self.send(builder.body(Body::empty()).unwrap()).await
    }

    pub async fn post(&self, user: &str, uri: &str, fields: &[(&str, &str)]) -> Page {
        self.post_in(user, uri, fields, Lang::ZhHant).await
    }

    pub async fn post_in(
        &self,
        user: &str,
        uri: &str,
        fields: &[(&str, &str)],
        lang: Lang,
    ) -> Page {
        let builder = request(user, "POST", uri, lang);
        self.send(form(builder, fields)).await
    }

    pub async fn follow(&self, user: &str, response: &Page) -> Page {
        self.follow_in(user, response, Lang::ZhHant).await
    }

    pub async fn follow_in(&self, user: &str, response: &Page, lang: Lang) -> Page {
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
        let target = response.headers[LOCATION].to_str().unwrap().to_owned();
        self.get_in(user, &target, lang).await
    }

    pub fn execute(&self, sql: &str) {
        lock_db(&self.state.db).execute_batch(sql).unwrap();
    }

    pub fn number(&self, sql: &str) -> i64 {
        lock_db(&self.state.db)
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    pub fn string(&self, sql: &str) -> Option<String> {
        lock_db(&self.state.db)
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    pub fn count(&self, table: &str) -> i64 {
        self.number(&format!("SELECT count(*) FROM {table}"))
    }

    pub fn snapshot(&self) -> String {
        let conn = lock_db(&self.state.db);
        [
            "settings",
            "projects",
            "channels",
            "checks",
            "check_channels",
            "reports",
            "deliveries",
        ]
        .map(|table| dump(&conn, table))
        .join("\n")
    }

    pub fn services(&self) {
        self.execute(&format!(
            "UPDATE settings SET base_url = '{ORIGIN}', ntfy_url = '{NTFY}',
             ntfy_token = '{NTFY_TOKEN}', pushover_token = '{PUSHOVER_TOKEN}'"
        ));
    }

    pub fn project(&self, owner: &str, name: &str) -> i64 {
        let conn = lock_db(&self.state.db);
        conn.execute(
            "INSERT INTO projects (user_id, name)
             SELECT id, ?2 FROM users WHERE username = ?1",
            params![owner, name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    pub fn ntfy(&self, project: i64, name: &str) -> i64 {
        self.channel(project, name, (1, "nas-alerts"))
    }

    pub fn pushover(&self, project: i64, name: &str) -> i64 {
        self.channel(project, name, (2, USER_KEY))
    }

    fn channel(&self, project: i64, name: &str, (kind, target): (i64, &str)) -> i64 {
        let conn = lock_db(&self.state.db);
        conn.execute(
            "INSERT INTO channels (project_id, name, kind, target, lang)
             VALUES (?1, ?2, ?3, ?4, 2)",
            params![project, name, kind, target],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    pub fn check(&self, project: i64, name: &str, state: State) -> i64 {
        let times = times(state);
        let conn = lock_db(&self.state.db);
        let id: i64 = conn
            .query_row("SELECT count(*) + 1 FROM checks", [], |row| row.get(0))
            .unwrap();
        let uuid = u128::from_str_radix(&uuid_text(id).replace('-', ""), 16).unwrap();
        conn.execute(
            "INSERT INTO checks (id, project_id, name, uuid, by_cron, every, cron, zone,
             grace, run_limit, paused, last_at, ended_at, failed, started_at, open_since,
             due_at, deadline_at, alerted)
             VALUES (?1, ?2, ?3, ?4, 0, 86400, '0 3 * * *', 'Asia/Taipei', 3600, 3600,
             ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?11, ?12)",
            params![
                id,
                project,
                name,
                uuid.to_be_bytes(),
                times.paused,
                times.last_at,
                times.ended_at,
                times.failed,
                times.open_since,
                times.due_at,
                times.deadline_at,
                times.alerted,
            ],
        )
        .unwrap();
        id
    }

    pub fn enable(&self, check: i64, channel: i64) {
        self.execute(&format!(
            "INSERT INTO check_channels (check_id, channel_id) VALUES ({check}, {channel})"
        ));
    }

    pub fn report(&self, check: i64, report: &Report) -> i64 {
        let conn = lock_db(&self.state.db);
        conn.execute(
            "INSERT INTO reports (check_id, at, failed, took, log, log_state, exit_code)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                check,
                report.at,
                report.failed,
                report.took,
                report.log,
                report.log_state,
                report.exit_code
            ],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    pub fn delivery(&self, channel: i64, check: i64) {
        self.execute(&format!(
            "INSERT INTO deliveries (channel_id, check_id, event, at)
             VALUES ({channel}, {check}, 3, {NOW})"
        ));
    }

    pub fn problem(&self, channel: i64, code: i64) {
        self.execute(&format!(
            "UPDATE channels SET problem = {code}, problem_at = {NOW} WHERE id = {channel}"
        ));
    }
}

fn dump(conn: &Connection, table: &str) -> String {
    let mut statement = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
    let columns = statement.column_count();
    let rows = statement
        .query_map([], |row| {
            (0..columns)
                .map(|column| row.get::<_, rusqlite::types::Value>(column))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    format!("{table}: {rows:?}")
}

pub fn request(user: &str, method: &str, uri: &str, lang: Lang) -> Builder {
    let proxy = PROXY.parse::<SocketAddr>().unwrap();
    let language = match lang {
        Lang::En => "en",
        Lang::ZhHant => "zh-TW",
    };
    Request::builder()
        .method(method)
        .uri(uri)
        .header("remote-user", user)
        .header("sec-fetch-site", "same-origin")
        .header(ACCEPT_LANGUAGE, language)
        .extension(ConnectInfo(proxy))
}

pub fn form(builder: Builder, fields: &[(&str, &str)]) -> Request<Body> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    builder
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

pub async fn send(router: Router, request: Request<Body>) -> Page {
    let english = request
        .headers()
        .get(ACCEPT_LANGUAGE)
        .is_some_and(|v| v == "en");
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8_lossy(&bytes).into_owned();
    let is_page = headers
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"));
    if is_page {
        ui::assert_contract(&body);
        if english {
            ui::assert_no_chinese(&body);
        }
    }
    Page {
        status,
        headers,
        body,
    }
}

pub fn answering(status: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            std::thread::spawn(move || answer(stream, status));
        }
    });
    url
}

fn answer(mut stream: TcpStream, status: &str) {
    read_request(&mut stream);
    let body = r#"{"status":1}"#;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn read_request(stream: &mut TcpStream) {
    let mut received = Vec::new();
    let mut buffer = [0_u8; 4096];
    while !is_whole(&received) {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(length) => received.extend_from_slice(&buffer[..length]),
        }
    }
}

fn is_whole(received: &[u8]) -> bool {
    let text = String::from_utf8_lossy(received).to_ascii_lowercase();
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok());
    body.len() >= length.unwrap_or_default()
}
