use crate::devices::DeviceMap;
use crate::dns::name::Name;
use crate::dns::resolve::Source;
use crate::lists::fetch::Fetcher;
use crate::lists::refresh::Refresher;
use crate::logs::{Entry, Outcome, Reason, writer};
use crate::routes;
use crate::state::{AppState, lock_db, now};
use crate::support_tests::{Resolver, blocking_rules, name};
use auth::Auth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::header::{ACCEPT_LANGUAGE, CONTENT_TYPE, LOCATION};
use axum::http::request::Builder;
use axum::http::{HeaderMap, Request, StatusCode};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use tower::ServiceExt;
use ui::Lang;

pub const ADMIN: &str = "alice";
pub const USER: &str = "bob";
pub const ORIGIN: &str = "https://dns.example.com";
const PROXY: &str = "10.0.0.1:4000";
const STRANGER: &str = "192.0.2.7:4000";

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

    pub fn assert_shows(&self, wanted: &str) {
        let text = self.text();
        assert!(text.contains(wanted), "no {wanted:?} in {text}");
    }

    pub fn assert_hides(&self, unwanted: &str) {
        let text = self.text();
        assert!(!text.contains(unwanted), "{unwanted:?} in {text}");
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
        assert!(self.body.contains(r#"role="alert""#), "{}", self.body);
        self.assert_shows(message);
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

fn database() -> Arc<Mutex<rusqlite::Connection>> {
    let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
    conn.execute_batch(
        "DELETE FROM upstreams;
         INSERT INTO users (id, username, is_admin) VALUES (1, 'alice', 1), (2, 'bob', 0);",
    )
    .unwrap();
    Arc::new(Mutex::new(conn))
}

impl App {
    pub fn new() -> App {
        App::with_proxies(vec![PROXY.parse::<SocketAddr>().unwrap().ip()])
    }

    pub fn with_passwords() -> App {
        App::with_proxies(Vec::new())
    }

    fn with_proxies(proxies: Vec<std::net::IpAddr>) -> App {
        let db = database();
        let auth = Auth::new(Arc::clone(&db), proxies, crate::html::page).unwrap();
        let resolver = Resolver::new(Handle::current(), blocking_rules(&[], &[]), &[]);
        writer::spawn(Arc::clone(&db), resolver.log, now);
        let lists = Refresher::new(
            Arc::clone(&db),
            Arc::clone(&resolver.dns),
            Fetcher::new(),
            now,
        );
        let state = AppState {
            auth,
            db,
            dns: resolver.dns,
            devices: Arc::new(DeviceMap::default()),
            lists,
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
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
        let target = response.headers[LOCATION].to_str().unwrap().to_owned();
        self.get(user, &target).await
    }

    pub async fn register(&self, user: &str, name: &str) -> Page {
        let builder = request(user, "POST", "/devices", Lang::ZhHant).header("origin", ORIGIN);
        self.send(form(builder, &[("name", name)])).await
    }

    pub async fn device(&self, user: &str, name: &str) -> (i64, String) {
        let response = self.register(user, name).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
        lock_db(&self.state.db)
            .query_row(
                "SELECT id, token FROM devices WHERE name = ?1 ORDER BY id DESC",
                [name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    pub fn execute(&self, sql: &str) {
        lock_db(&self.state.db).execute_batch(sql).unwrap();
    }

    pub fn number(&self, sql: &str) -> i64 {
        lock_db(&self.state.db)
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    pub fn count(&self, table: &str) -> i64 {
        self.number(&format!("SELECT count(*) FROM {table}"))
    }

    pub fn blocks(&self, domain: &str) -> bool {
        let domain: Name = name(domain);
        self.state.dns.rules().judge(&domain).is_blocked()
    }

    pub fn log(&self, entries: &[Entry]) {
        let mut conn = lock_db(&self.state.db);
        crate::store::logs::insert(&mut conn, entries, writer::MAX_ROWS).unwrap();
    }
}

pub fn query(source: Source, domain: &str, outcome: Outcome) -> Entry {
    Entry {
        at: now() - 60,
        source,
        name: name(domain),
        outcome,
        reason: None,
    }
}

pub fn because(entry: Entry, reason: Reason) -> Entry {
    Entry {
        reason: Some(reason),
        ..entry
    }
}

pub fn unregistered(ip: &str) -> Source {
    Source::Unregistered(ip.parse().unwrap())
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

pub fn stranger(method: &str, uri: &str) -> Builder {
    let peer = STRANGER.parse::<SocketAddr>().unwrap();
    Request::builder()
        .method(method)
        .uri(uri)
        .header("sec-fetch-site", "same-origin")
        .header(ACCEPT_LANGUAGE, "zh-TW")
        .extension(ConnectInfo(peer))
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

pub struct ListServer {
    pub url: String,
    pub requests: Arc<AtomicUsize>,
    pub hold: Arc<AtomicBool>,
    reply: Arc<Mutex<(&'static str, String)>>,
}

impl ListServer {
    pub fn start(body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/list.txt", listener.local_addr().unwrap());
        let reply = Arc::new(Mutex::new(("200 OK", body.to_owned())));
        let requests = Arc::new(AtomicUsize::new(0));
        let hold = Arc::new(AtomicBool::new(false));
        let shared = (Arc::clone(&reply), Arc::clone(&requests), Arc::clone(&hold));
        std::thread::spawn(move || {
            for mut stream in listener.incoming().map_while(Result::ok) {
                let (reply, requests, hold) =
                    (shared.0.clone(), shared.1.clone(), shared.2.clone());
                std::thread::spawn(move || {
                    let mut buffer = [0_u8; 4096];
                    let _ = stream.read(&mut buffer);
                    requests.fetch_add(1, Ordering::SeqCst);
                    while hold.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let (status, body) = reply.lock().unwrap().clone();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        ListServer {
            url,
            requests,
            hold,
            reply,
        }
    }

    pub fn answer(&self, status: &'static str, body: &str) {
        *self.reply.lock().unwrap() = (status, body.to_owned());
    }
}
