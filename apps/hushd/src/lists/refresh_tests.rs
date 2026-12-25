use super::fetch::{FetchError, Fetcher, MAX_BODY};
use super::parse::ParseError;
use super::refresh::{AddError, MAX_LISTS, MAX_RULES_TOGETHER, Refresher};
use super::server_tests::{Reply, Server};
use crate::dns::resolve::Dns;
use crate::dns::rules::{Keys, Rules};
use crate::dns::upstream::Upstreams;
use crate::logs::queue;
use crate::state::lock_db;
use crate::store::lists::{self, List};
use crate::store::support_tests::{NOW, count, name, open};
use rusqlite::{Connection, params};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HOUR: i64 = 3_600;

fn clock() -> i64 {
    NOW
}

struct App {
    db: Arc<Mutex<Connection>>,
    dns: Arc<Dns>,
    lists: Refresher,
}

impl App {
    fn new() -> App {
        let db = Arc::new(Mutex::new(open()));
        let upstreams = Upstreams::new(tokio::runtime::Handle::current(), Vec::new());
        let rules = Rules::new(Keys::default());
        let dns = Arc::new(Dns::new(rules, upstreams, queue(10).0));
        let lists = Refresher::new(Arc::clone(&db), Arc::clone(&dns), Fetcher::new(), clock);
        App { db, dns, lists }
    }

    fn blocks(&self, domain: &str) -> bool {
        self.dns.rules().judge(&name(domain)).is_blocked()
    }

    fn stored(&self) -> Vec<List> {
        lists::all(&lock_db(&self.db)).unwrap()
    }

    fn body(&self, id: i64) -> Vec<u8> {
        lists::body(&lock_db(&self.db), id).unwrap().unwrap()
    }

    fn assert_empty(&self) {
        assert_eq!(self.stored(), []);
        assert_eq!(count(&lock_db(&self.db), "list_bodies"), 0);
    }

    fn insert_list(&self, url: &str, fetched_at: i64, attempted_at: i64, failed: bool) {
        lock_db(&self.db)
            .execute(
                "INSERT INTO lists (name, url, fetched_at, attempted_at, failed, rules, skipped) VALUES (?1, ?1, ?2, ?3, ?4, 1, 0)",
                params![url, fetched_at, attempted_at, failed],
            )
            .unwrap();
        lock_db(&self.db)
            .execute(
                "INSERT INTO list_bodies VALUES (last_insert_rowid(), CAST('a.example' AS BLOB))",
                [],
            )
            .unwrap();
    }
}

fn in_turn(replies: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Server {
    let served = AtomicUsize::new(0);
    Server::start(move |_| replies(served.fetch_add(1, Ordering::SeqCst)))
}

fn first_then(next: impl Fn() -> Reply + Send + Sync + 'static) -> Server {
    in_turn(move |turn| match turn {
        0 => Reply::ok("old.example\n").header("ETag", "\"v1\""),
        _ => next(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_added_list_is_stored_and_in_use_when_add_returns() {
    let app = App::new();
    let body = "a.example\n||b.example^\nbad$modifier\n";
    let server = Server::start(move |_| Reply::ok(body).header("ETag", "\"v1\""));
    let url = server.url("/list");
    let id = app.lists.add("Ads", &url).await.unwrap();
    assert!(app.blocks("a.example"));
    assert!(app.blocks("sub.b.example"));
    let list = app.stored().remove(0);
    assert_eq!((list.id, list.name.as_str()), (id, "Ads"));
    assert_eq!((list.url, list.etag.as_deref()), (url, Some("\"v1\"")));
    assert_eq!((list.rules, list.skipped, list.failed), (2, 1, false));
    assert_eq!((list.fetched_at, list.attempted_at), (NOW, NOW));
    assert_eq!(app.body(id), body.as_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_add_adds_nothing_and_says_why() {
    let no_rules = FetchError::Content(ParseError::NoRules);
    let cases: [(fn() -> Reply, FetchError); 4] = [
        (|| Reply::status("404 Not Found"), FetchError::Status(404)),
        (
            || Reply::ok("<!doctype html>\n<p>Please log in</p>\n"),
            no_rules,
        ),
        (|| Reply::ok(""), no_rules),
        (
            || Reply::ok(vec![b'\n'; MAX_BODY + 1]),
            FetchError::TooLarge,
        ),
    ];
    for (reply, expected) in cases {
        let app = App::new();
        let server = Server::start(move |_| reply());
        let error = app
            .lists
            .add("Ads", &server.url("/list"))
            .await
            .unwrap_err();
        assert_eq!(error, AddError::Fetch(expected));
        app.assert_empty();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_url_is_added_once() {
    let app = App::new();
    let server = Server::start(|_| Reply::ok("a.example\n"));
    let url = server.url("/list");
    app.lists.add("Ads", &url).await.unwrap();
    assert_eq!(
        app.lists.add("Again", &url).await,
        Err(AddError::AlreadyAdded)
    );
    assert_eq!(app.stored().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn there_can_be_20_lists() {
    let app = App::new();
    assert_eq!(MAX_LISTS, 20);
    let server = Server::start(|_| Reply::ok("a.example\n"));
    for number in 0..20 {
        let url = server.url(&format!("/{number}"));
        app.lists.add("Ads", &url).await.unwrap();
    }
    assert_eq!(
        app.lists.add("Ads", &server.url("/20")).await,
        Err(AddError::TooManyLists)
    );
    assert_eq!(app.stored().len(), 20);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_replaces_the_rules() {
    let app = App::new();
    let server = first_then(|| Reply::ok("new.example\n").header("ETag", "\"v2\""));
    let id = app.lists.add("Ads", &server.url("/list")).await.unwrap();
    assert_eq!(app.lists.update(id).await, Ok(true));
    assert!(app.blocks("new.example"));
    assert!(!app.blocks("old.example"));
    assert_eq!(app.stored()[0].etag.as_deref(), Some("\"v2\""));
    assert_eq!(app.body(id), b"new.example\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_list_is_asked_with_its_etag_and_kept() {
    let app = App::new();
    let server = first_then(|| Reply::status("304 Not Modified"));
    let id = app.lists.add("Ads", &server.url("/list")).await.unwrap();
    lists::mark_failed(&lock_db(&app.db), id, NOW).unwrap();
    assert_eq!(app.lists.update(id).await, Ok(true));
    assert_eq!(
        server.requests()[1].if_none_match.as_deref(),
        Some("\"v1\"")
    );
    assert!(app.blocks("old.example"));
    assert!(!app.stored()[0].failed);
    assert_eq!(app.body(id), b"old.example\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_update_keeps_the_old_list_and_marks_it() {
    let no_rules = FetchError::Content(ParseError::NoRules);
    let cases: [(fn() -> Reply, FetchError); 4] = [
        (|| Reply::status("500 Oops"), FetchError::Status(500)),
        (|| Reply::ok("<p>Please log in</p>\n"), no_rules),
        (
            || Reply::ok("<html>\n<body>\nUnauthorized\n</body>\n</html>\n"),
            no_rules,
        ),
        (
            || Reply::ok(vec![b'\n'; MAX_BODY + 1]),
            FetchError::TooLarge,
        ),
    ];
    for (reply, expected) in cases {
        let app = App::new();
        let server = first_then(reply);
        let id = app.lists.add("Ads", &server.url("/list")).await.unwrap();
        assert_eq!(app.lists.update(id).await, Err(AddError::Fetch(expected)));
        assert!(app.blocks("old.example"));
        let list = app.stored().remove(0);
        assert!(list.failed, "{expected:?}");
        assert_eq!((list.rules, list.etag.as_deref()), (1, Some("\"v1\"")));
        assert_eq!(app.body(id), b"old.example\n");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_list_stops_blocking_and_leaves_the_others() {
    let app = App::new();
    let server = in_turn(|turn| Reply::ok(format!("n{turn}.example\n")));
    let first = app.lists.add("First", &server.url("/1")).await.unwrap();
    app.lists.add("Second", &server.url("/2")).await.unwrap();
    assert_eq!(app.lists.delete(first).await, Ok(Some("First".to_owned())));
    assert!(!app.blocks("n0.example"));
    assert!(app.blocks("n1.example"));
    assert_eq!(app.lists.delete(first).await, Ok(None));
    assert_eq!(app.lists.update(first).await, Ok(false));
    assert_eq!(app.stored().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_download_runs_one_waits_and_the_third_is_told_to_come_back() {
    let app = App::new();
    let server = Server::start(|_| Reply::ok("a.example\n").delayed(Duration::from_secs(2)));
    let add = |path: &str| {
        let (lists, url) = (app.lists.clone(), server.url(path));
        tokio::spawn(async move { lists.add("Ads", &url).await })
    };
    let running = add("/1");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiting = add("/2");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.paths(), ["/1"]);
    let started = Instant::now();
    assert_eq!(
        app.lists.add("Ads", &server.url("/3")).await,
        Err(AddError::Busy)
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    running.await.unwrap().unwrap();
    waiting.await.unwrap().unwrap();
    assert_eq!(server.paths(), ["/1", "/2"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_busy_database_does_not_stop_the_runtime() {
    let app = App::new();
    let server = Server::start(|_| Reply::ok("a.example\n"));
    let holder = Arc::clone(&app.db);
    let (locked, is_locked) = std::sync::mpsc::channel();
    let held = std::thread::spawn(move || {
        let _guard = lock_db(&holder);
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    });
    is_locked.recv().unwrap();
    let (lists, url) = (app.lists.clone(), server.url("/list"));
    let adding = tokio::spawn(async move { lists.add("Ads", &url).await });
    let started = Instant::now();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(started.elapsed() < Duration::from_secs(1));
    adding.await.unwrap().unwrap();
    held.join().unwrap();
}

fn numbered(prefix: &str, rules: usize) -> Vec<u8> {
    let mut body = String::new();
    for number in 0..rules {
        body.push_str(&format!("{prefix}{number}.example\n"));
    }
    body.into_bytes()
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_are_limited_per_list_and_in_total() {
    let app = App::new();
    assert_eq!(MAX_RULES_TOGETHER, 3_000_000);
    let small = AtomicUsize::new(0);
    let server = Server::start(move |request| match request.path.as_str() {
        "/over" => Reply::ok(numbered("o", 1_000_001)),
        "/small" if small.fetch_add(1, Ordering::SeqCst) == 0 => Reply::ok("s.example\n"),
        "/small" => Reply::ok("s.example\nt.example\n"),
        "/extra" => Reply::ok("extra.example\n"),
        path => Reply::ok(numbered(&path[1..], 1_000_000)),
    });
    assert_eq!(
        app.lists.add("Over", &server.url("/over")).await,
        Err(AddError::Fetch(FetchError::Content(
            ParseError::TooManyRules
        )))
    );
    app.assert_empty();
    for path in ["/a", "/b"] {
        app.lists.add(path, &server.url(path)).await.unwrap();
    }
    let small = app.lists.add("small", &server.url("/small")).await.unwrap();
    let rest = numbered("c", 999_999);
    let last = Server::start(move |_| Reply::ok(rest.clone()));
    app.lists.add("c", &last.url("/c")).await.unwrap();
    let together = Err(AddError::Fetch(FetchError::TooManyRulesTogether));
    assert_eq!(
        app.lists.add("extra", &server.url("/extra")).await,
        together
    );
    assert_eq!(app.stored().len(), 4);
    assert!(!app.blocks("extra.example"));
    assert_eq!(
        app.lists.update(small).await,
        Err(AddError::Fetch(FetchError::TooManyRulesTogether))
    );
    assert!(app.blocks("s.example"));
    assert!(!app.blocks("t.example"));
}

async fn wait_for(server: &Server, requests: usize) {
    let started = Instant::now();
    while server.requests().len() < requests && started.elapsed() < Duration::from_secs(75) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_task_updates_what_is_due() {
    let app = App::new();
    let server = Server::start(|_| Reply::ok("new.example\n"));
    let fresh = NOW - 23 * HOUR;
    app.insert_list(&server.url("/fresh"), fresh, fresh, false);
    app.insert_list(&server.url("/just-failed"), 0, NOW - HOUR / 2, true);
    app.insert_list(&server.url("/due"), NOW - 25 * HOUR, NOW - 25 * HOUR, false);
    app.insert_list(&server.url("/retry"), 0, NOW - HOUR - 60, true);
    let daily = tokio::spawn(app.lists.clone().run_daily());
    wait_for(&server, 2).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    daily.abort();
    let mut paths = server.paths();
    paths.sort();
    assert_eq!(paths, ["/due", "/retry"]);
    assert!(app.blocks("new.example"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_update_gives_way_to_a_waiting_page() {
    let app = App::new();
    let server = Server::start(|_| Reply::ok("a.example\n").delayed(Duration::from_secs(1)));
    let add = |path: &str| {
        let (lists, url) = (app.lists.clone(), server.url(path));
        tokio::spawn(async move { lists.add("Ads", &url).await })
    };
    let running = add("/running");
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.insert_list(&server.url("/due"), 0, 0, false);
    let daily = tokio::spawn(app.lists.clone().run_daily());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiting = add("/waiting");
    running.await.unwrap().unwrap();
    waiting.await.unwrap().unwrap();
    wait_for(&server, 3).await;
    daily.abort();
    assert_eq!(server.paths(), ["/running", "/waiting", "/due"]);
}
