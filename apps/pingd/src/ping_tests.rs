use crate::notify::Notifier;
use crate::ping::{self, Rates};
use crate::state::AppState;
use crate::store::channels::{self, Service};
use crate::store::checks;
use crate::store::reports::{self, LogState, Report};
use crate::store::support_tests::*;
use crate::watch::Alarm;
use auth::Auth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use std::net::SocketAddr;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

const KEPT: usize = 10_240;
const MIB: usize = 1_048_576;
const TWO_DAYS: i64 = 172_800;

struct App {
    router: Router,
    db: Arc<Mutex<rusqlite::Connection>>,
    hands: Hands,
    user: i64,
    check: i64,
    other: i64,
    address: String,
    notifier: Notifier,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl App {
    fn new() -> App {
        let mut home = home();
        add_channel(&mut home.conn, home.project, "phone");
        let check = add_check(&mut home.conn, home.project, "backup");
        let other = add_check(&mut home.conn, home.project, "photos");
        let found = checks::find(&home.conn, home.user, check).unwrap();
        let address = format!("/ping/{}", found.unwrap().uuid);
        let db = Arc::new(Mutex::new(home.conn));
        let auth = Auth::new(Arc::clone(&db), Vec::new(), crate::html::page).unwrap();
        let hands = Hands::new();
        let clock = hands.clock();
        let state = AppState {
            auth,
            db: Arc::clone(&db),
            alarm: Alarm::default(),
            notifier: Notifier::new(Arc::clone(&db), clock.clone()),
            rates: Arc::new(Rates::default()),
            clock,
        };
        App {
            notifier: state.notifier.clone(),
            router: ping::router(state),
            db,
            hands,
            user: home.user,
            check,
            other,
            address,
        }
    }

    fn conn(&self) -> MutexGuard<'_, rusqlite::Connection> {
        self.db.lock().unwrap()
    }

    async fn send(&self, method: Method, path: &str, body: impl Into<Body>) -> Answer {
        let peer: SocketAddr = "192.0.2.7:4000".parse().unwrap();
        let request = Request::builder()
            .method(method)
            .uri(path)
            .extension(ConnectInfo(peer))
            .body(body.into())
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn get(&self, path: &str) -> StatusCode {
        self.send(Method::GET, path, Body::empty()).await.status
    }

    fn reports(&self) -> Vec<Report> {
        reports::page(&self.conn(), self.check, None)
            .unwrap()
            .reports
    }

    async fn post_log(&self, body: Vec<u8>) -> Report {
        let answer = self.send(Method::POST, &self.address, body).await;
        assert_eq!(answer.status, StatusCode::OK);
        let mut stored = self.reports();
        assert_eq!(stored.len(), 1);
        stored.remove(0)
    }

    fn assert_nothing_stored(&self) {
        assert_eq!(count(&self.conn(), "reports"), 0);
        assert_eq!(times(&self.conn(), self.check).last_at, None);
    }
}

fn numbered(length: usize) -> Vec<u8> {
    (0..length).map(|number| (number % 251) as u8).collect()
}

#[tokio::test]
async fn get_and_post_report_that_the_job_is_done() {
    let app = App::new();
    for method in [Method::GET, Method::POST] {
        let answer = app.send(method, &app.address, Body::empty()).await;
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (StatusCode::OK, "OK")
        );
        assert_eq!(answer.headers[CACHE_CONTROL], "no-store");
        let kind = answer.headers[CONTENT_TYPE].to_str().unwrap();
        assert!(kind.starts_with("text/plain"), "{kind}");
    }
    let stored = app.reports();
    assert_eq!(stored.len(), 2);
    for report in stored {
        assert_eq!(
            (report.failed, report.log_state),
            (false, LogState::Complete)
        );
    }
}

#[tokio::test]
async fn a_start_opens_a_run_and_a_failure_is_stored_and_queued() {
    let app = App::new();
    let start = format!("{}/start", app.address);
    assert_eq!(app.get(&start).await, StatusCode::OK);
    assert_eq!(times(&app.conn(), app.check).open_since, Some(NOW));
    assert!(app.reports().is_empty());
    app.hands.pass(30);
    let fail = format!("{}/fail", app.address);
    assert_eq!(app.get(&fail).await, StatusCode::OK);
    let stored = app.reports();
    assert_eq!((stored[0].failed, stored[0].took), (true, Some(30)));
    assert_eq!(count(&app.conn(), "deliveries"), 1);
}

#[tokio::test]
async fn an_upper_case_address_is_accepted() {
    let app = App::new();
    let upper = app.address.to_uppercase().replace("/PING/", "/ping/");
    assert_eq!(app.get(&upper).await, StatusCode::OK);
    assert_eq!(app.reports().len(), 1);
}

#[tokio::test]
async fn other_methods_get_405_and_store_nothing() {
    let app = App::new();
    let methods = [
        Method::HEAD,
        Method::PUT,
        Method::OPTIONS,
        Method::DELETE,
        Method::PATCH,
    ];
    for method in methods {
        for suffix in ["", "/start", "/fail", "/1"] {
            let path = format!("{}{suffix}", app.address);
            let answer = app.send(method.clone(), &path, Body::empty()).await;
            assert_eq!(
                answer.status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {suffix}"
            );
        }
    }
    app.assert_nothing_stored();
}

#[tokio::test]
async fn an_unknown_address_is_not_found() {
    let app = App::new();
    let unknown = "/ping/00000000-0000-4000-8000-000000000000";
    let answer = app.send(Method::POST, unknown, "log").await;
    assert_eq!(
        (answer.status, answer.body.as_str()),
        (StatusCode::NOT_FOUND, "not found")
    );
    assert_eq!(answer.headers[CACHE_CONTROL], "no-store");
    app.assert_nothing_stored();
}

#[tokio::test]
async fn a_malformed_address_is_not_found() {
    let app = App::new();
    let uuid = &app.address["/ping/".len()..];
    let paths = [
        app.address[..app.address.len() - 1].to_owned(),
        format!("{}0", app.address),
        format!("{}/", app.address),
        format!("{}/stop", app.address),
        format!("{}/start/fail", app.address),
        format!("/ping/x/{uuid}"),
        "/ping/nothing".to_owned(),
    ];
    for path in paths {
        assert_eq!(app.get(&path).await, StatusCode::NOT_FOUND, "{path}");
    }
    app.assert_nothing_stored();
}

#[tokio::test]
async fn an_address_ending_in_an_exit_code_stores_its_result_code_and_log() {
    let padded = format!("{}7", "0".repeat(100));
    let cases = [
        ("0", false, None),
        ("000", false, None),
        ("1", true, Some(1)),
        ("007", true, Some(7)),
        (padded.as_str(), true, Some(7)),
        ("255", true, Some(255)),
    ];
    for (ending, failed, exit_code) in cases {
        let app = App::new();
        let path = format!("{}/{ending}", app.address);
        let answer = app.send(Method::POST, &path, "the log").await;
        assert_eq!(answer.status, StatusCode::OK, "{ending}");
        let stored = app.reports();
        assert_eq!(
            (
                stored[0].failed,
                stored[0].exit_code,
                stored[0].log.as_slice()
            ),
            (failed, exit_code, &b"the log"[..]),
            "{ending}"
        );
    }
}

#[tokio::test]
async fn an_ending_that_is_not_an_exit_code_is_not_found() {
    let app = App::new();
    let long = "1".repeat(1_000);
    let endings = [
        "256", "+1", "-1", "1.0", "1x", "%31", "\u{ff11}", &long, "", "1/",
    ];
    for ending in endings {
        let path = format!("{}/{ending}", app.address);
        assert_eq!(app.get(&path).await, StatusCode::NOT_FOUND, "{ending}");
    }
    app.assert_nothing_stored();
}

#[tokio::test]
async fn a_renewed_address_no_longer_takes_reports() {
    let app = App::new();
    checks::renew(&app.conn(), app.check).unwrap();
    assert_eq!(app.get(&app.address).await, StatusCode::NOT_FOUND);
    app.assert_nothing_stored();
}

#[tokio::test]
async fn a_paused_check_and_a_disabled_owner_still_take_reports() {
    let app = App::new();
    pause(&mut app.conn(), app.check, NOW);
    let fail = format!("{}/fail", app.address);
    assert_eq!(app.get(&fail).await, StatusCode::OK);
    disable(&app.conn(), app.user);
    assert_eq!(app.get(&fail).await, StatusCode::OK);
    assert_eq!(app.reports().len(), 2);
    assert_eq!(count(&app.conn(), "deliveries"), 0);
    assert_eq!(channels::enabled(&app.conn(), app.check).unwrap().len(), 1);
}

#[tokio::test]
async fn a_report_right_after_a_jump_forward_raises_no_false_alarm() {
    let app = App::new();
    assert_eq!(app.get(&app.address).await, StatusCode::OK);
    app.hands.jump(TWO_DAYS);
    assert_eq!(app.get(&app.address).await, StatusCode::OK);
    assert_eq!(app.reports().len(), 2);
    assert_eq!(count(&app.conn(), "deliveries"), 0);
}

#[tokio::test]
async fn a_failure_right_after_a_jump_back_is_queued_at_the_new_time() {
    let app = App::new();
    assert_eq!(app.get(&app.address).await, StatusCode::OK);
    app.hands.jump(-TWO_DAYS);
    let fail = format!("{}/fail", app.address);
    assert_eq!(app.get(&fail).await, StatusCode::OK);
    app.hands.pass(30);
    assert_eq!(app.get(&fail).await, StatusCode::OK);
    let waiting = waiting_events(&app.conn(), Service::Ntfy);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].2, NOW - TWO_DAYS);
}

#[tokio::test]
async fn the_61st_report_of_a_check_in_a_minute_is_refused() {
    let app = App::new();
    for _ in 0..60 {
        assert_eq!(app.get(&app.address).await, StatusCode::OK);
    }
    let answer = app.send(Method::GET, &app.address, Body::empty()).await;
    assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = answer.headers[RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    assert_eq!(count(&app.conn(), "reports"), 60);
    let found = checks::find(&app.conn(), app.user, app.other).unwrap();
    let other = format!("/ping/{}", found.unwrap().uuid);
    assert_eq!(app.get(&other).await, StatusCode::OK);
}

#[test]
fn a_refused_report_may_be_sent_after_the_named_wait() {
    let rates = Rates::default();
    let start = Instant::now();
    for _ in 0..60 {
        assert_eq!(rates.allows(1, start), Ok(()));
    }
    let wait = rates
        .allows(1, start + Duration::from_secs(20))
        .unwrap_err();
    assert!((1..=41).contains(&wait), "{wait}");
    let later = start + Duration::from_secs(20 + wait);
    assert_eq!(rates.allows(1, later), Ok(()));
    assert_eq!(rates.allows(2, start), Ok(()));
}

#[test]
fn checks_without_a_recent_report_are_forgotten() {
    let rates = Rates::default();
    let start = Instant::now();
    for check in 0..10 {
        assert_eq!(rates.allows(check, start), Ok(()));
    }
    assert_eq!(rates.kept(), 10);
    assert_eq!(rates.allows(10, start + Duration::from_secs(60)), Ok(()));
    assert_eq!(rates.kept(), 1);
}

#[tokio::test]
async fn a_report_whose_caller_leaves_early_still_wakes_the_senders() {
    let app = App::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    app.conn()
        .execute("UPDATE settings SET ntfy_url = ?1", [url])
        .unwrap();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let sender = tokio::spawn(app.notifier.clone().run(Service::Ntfy, stopped));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (release, held) = hold(app.db.clone());
    let peer: SocketAddr = "192.0.2.7:4000".parse().unwrap();
    let request = Request::builder()
        .uri(format!("{}/fail", app.address))
        .extension(ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    let caller = tokio::spawn(app.router.clone().oneshot(request));
    tokio::time::sleep(Duration::from_millis(100)).await;
    caller.abort();
    assert!(caller.await.is_err());
    release.send(()).unwrap();
    held.join().unwrap();
    let connected = async {
        while listener.accept().is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(3), connected).await;
    stop.send_replace(true);
    sender.abort();
    assert!(waited.is_ok(), "nothing was sent");
}

fn hold(db: Arc<Mutex<rusqlite::Connection>>) -> (Sender<()>, JoinHandle<()>) {
    let (release, released) = channel();
    let (locked, is_locked) = channel();
    let held = std::thread::spawn(move || {
        let _conn = db.lock().unwrap();
        locked.send(()).unwrap();
        released.recv().unwrap();
    });
    is_locked.recv().unwrap();
    (release, held)
}

#[tokio::test]
async fn a_log_is_not_written_to_a_report_of_another_check() {
    let app = App::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = app.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nConnection: close\r\n\r\nab",
        app.address
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    while count(&app.conn(), "reports") == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    app.conn().execute("DELETE FROM reports", []).unwrap();
    insert_report(&app.conn(), app.other, 0);
    stream.write_all(b"cde").await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let others = reports::page(&app.conn(), app.other, None).unwrap().reports;
    assert!(others[0].log.is_empty(), "{:?}", others[0].log);
}

#[test]
fn the_limit_holds_in_any_60_seconds() {
    let rates = Rates::default();
    let start = Instant::now();
    let half = start + Duration::from_secs(30);
    for moment in [start, half] {
        for _ in 0..30 {
            assert_eq!(rates.allows(1, moment), Ok(()));
        }
    }
    assert!(rates.allows(1, start + Duration::from_secs(59)).is_err());
    let next = start + Duration::from_secs(61);
    for _ in 0..30 {
        assert_eq!(rates.allows(1, next), Ok(()));
    }
    assert!(rates.allows(1, next).is_err());
}

#[tokio::test]
async fn a_log_of_10_kb_is_kept_whole() {
    let app = App::new();
    let body = numbered(KEPT);
    let stored = app.post_log(body.clone()).await;
    assert_eq!(stored.log_state, LogState::Complete);
    assert_eq!(stored.log, body);
}

#[tokio::test]
async fn of_a_log_of_1_mib_only_the_last_10_kb_are_kept() {
    let app = App::new();
    let body = numbered(MIB);
    let stored = app.post_log(body.clone()).await;
    assert_eq!(stored.log_state, LogState::Complete);
    assert!(stored.log == body[MIB - KEPT..], "{}", stored.log.len());
}

#[tokio::test]
async fn a_log_over_1_mib_counts_as_a_report_but_is_not_kept() {
    let app = App::new();
    let stored = app.post_log(numbered(MIB + 1)).await;
    assert_eq!(stored.log_state, LogState::TooLarge);
    assert!(stored.log.is_empty(), "{}", stored.log.len());
    assert_eq!(times(&app.conn(), app.check).ended_at, Some(NOW));
}

#[tokio::test]
async fn the_body_of_a_start_is_not_kept() {
    let app = App::new();
    let start = format!("{}/start", app.address);
    let answer = app.send(Method::POST, &start, "starting").await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(count(&app.conn(), "reports"), 0);
}
