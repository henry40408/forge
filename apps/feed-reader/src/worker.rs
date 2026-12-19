use crate::favicon::{self, Found, Lookup};
use crate::ingest::{self, FeedToFetch, FetchOutcome, SaveOutcome};
use crate::net::Fetcher;
use crate::state::lock_db;
use crate::store::favicons::{self, DueFavicon, Icon};
use crate::store::feeds;
use rusqlite::Connection;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use url::Url;

const FULL_PASS_INTERVAL_SECONDS: i64 = 60 * 60;
const FAILED: &str = "failed";
const INTERNAL_ERROR: &str = "處理 feed 時發生內部錯誤";

type FeedLister = fn(&Connection) -> rusqlite::Result<Vec<FeedToFetch>>;

#[derive(Debug, PartialEq, Eq)]
pub enum Wake {
    NewFeeds,
}

#[derive(Clone)]
pub struct WorkerHandle {
    sender: mpsc::Sender<Wake>,
}

impl WorkerHandle {
    pub fn wake(&self) {
        if self.sender.send(Wake::NewFeeds).is_err() {
            eprintln!("worker is not running");
        }
    }
}

pub struct WorkerContext {
    pub db: Arc<Mutex<Connection>>,
    pub fetcher: Fetcher,
    pub clock: fn() -> i64,
}

pub fn channel() -> (WorkerHandle, Receiver<Wake>) {
    let (sender, receiver) = mpsc::channel();
    (WorkerHandle { sender }, receiver)
}

pub fn spawn(context: WorkerContext) -> WorkerHandle {
    let (handle, receiver) = channel();
    thread::spawn(move || run(&context, &receiver));
    handle
}

fn run(context: &WorkerContext, receiver: &Receiver<Wake>) {
    let mut next_full_pass = full_pass(context);
    loop {
        let wait = wait_until(next_full_pass, (context.clock)());
        match receiver.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => next_full_pass = full_pass(context),
            Ok(Wake::NewFeeds) => pending_pass(context),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn wait_until(next_full_pass: i64, now: i64) -> Duration {
    Duration::from_secs(u64::try_from(next_full_pass - now).unwrap_or(0))
}

fn full_pass(context: &WorkerContext) -> i64 {
    let started = (context.clock)();
    context.fetcher.refresh_nat64_prefixes();
    pass(context, feeds::subscribed_feeds);
    started + FULL_PASS_INTERVAL_SECONDS
}

fn pending_pass(context: &WorkerContext) {
    pass(context, feeds::pending_feeds);
}

fn pass(context: &WorkerContext, list: FeedLister) {
    let listed = list(&lock_db(&context.db));
    match listed {
        Ok(listed) => fetch_and_refresh(context, &listed),
        Err(error) => eprintln!("worker: cannot list feeds: {error}"),
    }
}

fn fetch_and_refresh(context: &WorkerContext, listed: &[FeedToFetch]) {
    let fetch = |feed: &FeedToFetch| ingest::fetch_feed(&context.fetcher, feed);
    run_pass(&context.db, listed, fetch, context.clock);
    refresh_favicons(context);
}

fn run_pass(
    db: &Mutex<Connection>,
    listed: &[FeedToFetch],
    fetch: impl Fn(&FeedToFetch) -> FetchOutcome,
    clock: fn() -> i64,
) {
    for feed in listed {
        process_feed(db, feed, &fetch, clock);
    }
}

fn process_feed(
    db: &Mutex<Connection>,
    feed: &FeedToFetch,
    fetch: &impl Fn(&FeedToFetch) -> FetchOutcome,
    clock: fn() -> i64,
) {
    let saved = match guarded(|| fetch(feed)) {
        Some(outcome) => save_outcome(db, feed, outcome, clock()),
        None => {
            eprintln!("worker: panic while fetching feed {}", feed.id);
            record_internal_error(db, feed)
        }
    };
    if let Err(error) = saved {
        eprintln!("worker: cannot save feed {}: {error}", feed.id);
    }
}

fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn save_outcome(
    db: &Mutex<Connection>,
    feed: &FeedToFetch,
    outcome: FetchOutcome,
    now: i64,
) -> rusqlite::Result<()> {
    let save = SaveOutcome {
        feed_id: feed.id,
        feed_url: &feed.url,
        outcome,
        now,
    };
    let mut conn = lock_db(db);
    let tx = conn.transaction()?;
    ingest::save_outcome(&tx, &save)?;
    tx.commit()
}

fn record_internal_error(db: &Mutex<Connection>, feed: &FeedToFetch) -> rusqlite::Result<()> {
    let mut conn = lock_db(db);
    let tx = conn.transaction()?;
    if feeds::matches(&tx, feed.id, &feed.url)? {
        feeds::set_fetch_result(&tx, feed.id, FAILED, Some(INTERNAL_ERROR))?;
    }
    tx.commit()
}

fn refresh_favicons(context: &WorkerContext) {
    let due = favicons::due_favicons(&lock_db(&context.db), (context.clock)());
    match due {
        Ok(due) => due.iter().for_each(|feed| refresh_favicon(context, feed)),
        Err(error) => eprintln!("worker: cannot list favicons: {error}"),
    }
}

fn refresh_favicon(context: &WorkerContext, feed: &DueFavicon) {
    let found = guarded(|| look_up(&context.fetcher, feed)).unwrap_or_else(|| {
        eprintln!(
            "worker: panic while looking up favicon of feed {}",
            feed.feed_id
        );
        None
    });
    let saved = save_favicon(&context.db, feed.feed_id, found.as_ref(), (context.clock)());
    if let Err(error) = saved {
        eprintln!(
            "worker: cannot save favicon of feed {}: {error}",
            feed.feed_id
        );
    }
}

fn look_up(fetcher: &Fetcher, feed: &DueFavicon) -> Option<Found> {
    let site_url = Url::parse(&feed.site_url).ok()?;
    let icon_url = feed
        .icon_url
        .as_deref()
        .and_then(|raw| Url::parse(raw).ok());
    favicon::find(&Lookup {
        fetcher,
        site_url: &site_url,
        feed_icon_url: icon_url.as_ref(),
    })
}

fn save_favicon(
    db: &Mutex<Connection>,
    feed_id: i64,
    found: Option<&Found>,
    now: i64,
) -> rusqlite::Result<()> {
    let mut conn = lock_db(db);
    let tx = conn.transaction()?;
    if let Some(found) = found {
        let icon = Icon {
            content_type: found.kind.mime(),
            body: &found.body,
        };
        favicons::store(&tx, feed_id, icon, now)?;
    }
    favicons::mark_checked(&tx, feed_id, now)?;
    tx.commit()
}

#[cfg(test)]
pub mod test_support {
    use std::thread;
    use std::time::{Duration, Instant};

    const DEADLINE: Duration = Duration::from_secs(10);
    const POLL_INTERVAL: Duration = Duration::from_millis(5);

    pub fn wait_for(condition: impl Fn() -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !condition() {
            assert!(Instant::now() < deadline, "condition was not met in time");
            thread::sleep(POLL_INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::wait_for;
    use super::*;
    use crate::net::test_server::{RecordedRequest, Reply, TestServer, response};
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::thread::JoinHandle;

    const START: i64 = 1_700_000_000;
    const HOUR: i64 = 60 * 60;
    const DAY: i64 = 24 * HOUR;
    const USER: i64 = 1;
    const ETAG: &str = "\"v1\"";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nicon";
    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example</title><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item><item><guid>b</guid><title>Second</title><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate><description>two</description></item></channel></rss>"#;

    type Db = Arc<Mutex<Connection>>;

    fn fixed_clock() -> i64 {
        START
    }

    fn database() -> Db {
        let conn = open();
        assert_eq!(add_user(&conn, "alice"), USER);
        Arc::new(Mutex::new(conn))
    }

    fn add_subscribed_feed(db: &Db, url: &str) -> i64 {
        let conn = lock_db(db);
        let feed = add_feed(&conn, url);
        subscribe(&conn, USER, feed, START).unwrap();
        feed
    }

    fn feed_reply(request: &RecordedRequest) -> Reply {
        if request.header("If-None-Match").is_some() {
            return response("304 Not Modified", &[("ETag", ETAG)], b"");
        }
        response("200 OK", &[("ETag", ETAG)], RSS.as_bytes())
    }

    fn feed_server() -> TestServer {
        TestServer::start(|request| match request.path.as_str() {
            "/favicon.ico" => response("200 OK", &[], PNG),
            path if path.ends_with(".xml") => feed_reply(request),
            _ => response("404 Not Found", &[], b""),
        })
    }

    fn failing_server() -> TestServer {
        TestServer::start(|_| response("500 Internal Server Error", &[], b""))
    }

    fn context(db: &Db, server: &TestServer, clock: fn() -> i64) -> WorkerContext {
        WorkerContext {
            db: Arc::clone(db),
            fetcher: server.fetcher(),
            clock,
        }
    }

    fn start(context: WorkerContext) -> (WorkerHandle, JoinHandle<()>) {
        let (handle, receiver) = channel();
        let thread = thread::spawn(move || run(&context, &receiver));
        (handle, thread)
    }

    fn stop(handle: WorkerHandle, thread: JoinHandle<()>) {
        drop(handle);
        thread.join().unwrap();
    }

    fn poison(db: &Db) {
        let holder = Arc::clone(db);
        let _ = thread::spawn(move || {
            let _guard = holder.lock().unwrap();
            panic!("poison the mutex");
        })
        .join();
        assert!(db.is_poisoned());
    }

    fn count(server: &TestServer, path: &str) -> usize {
        server
            .requests()
            .iter()
            .filter(|request| request.path == path)
            .count()
    }

    fn status(db: &Db, feed: i64) -> (String, Option<String>) {
        lock_db(db)
            .query_row(
                "SELECT fetch_status, fetch_error FROM feeds WHERE id = ?1",
                [feed],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn is_ok(db: &Db, feed: i64) -> bool {
        status(db, feed).0 == "ok"
    }

    fn scalar(db: &Db, sql: &str) -> i64 {
        lock_db(db).query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn feed_path(server: &TestServer, path: &str) -> String {
        server.url(path).to_string()
    }

    #[test]
    fn due_feed_is_fetched_once_and_not_again_within_the_hour() {
        let server = feed_server();
        let db = database();
        let feed = add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        let (handle, thread) = start(context(&db, &server, fixed_clock));
        handle.wake();
        handle.wake();
        stop(handle, thread);
        assert_eq!(count(&server, "/feed.xml"), 1);
        assert!(is_ok(&db, feed));
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 2);
    }

    #[test]
    fn wake_fetches_a_feed_added_after_startup() {
        let server = feed_server();
        let db = database();
        let first = add_subscribed_feed(&db, &feed_path(&server, "/first.xml"));
        let (handle, thread) = start(context(&db, &server, fixed_clock));
        wait_for(|| is_ok(&db, first));
        let second = add_subscribed_feed(&db, &feed_path(&server, "/second.xml"));
        handle.wake();
        stop(handle, thread);
        assert!(is_ok(&db, second));
        assert_eq!(count(&server, "/first.xml"), 1);
        assert_eq!(count(&server, "/second.xml"), 1);
    }

    #[test]
    fn wake_fetches_only_pending_feeds() {
        let server = feed_server();
        let db = database();
        let fetched = add_subscribed_feed(&db, &feed_path(&server, "/fetched.xml"));
        lock_db(&db)
            .execute("UPDATE feeds SET fetch_status = 'ok'", [])
            .unwrap();
        let pending = add_subscribed_feed(&db, &feed_path(&server, "/pending.xml"));
        pending_pass(&context(&db, &server, fixed_clock));
        assert!(is_ok(&db, pending));
        assert_eq!(count(&server, "/pending.xml"), 1);
        assert_eq!(count(&server, "/fetched.xml"), 0);
        assert!(is_ok(&db, fetched));
    }

    #[test]
    fn elapsed_hour_triggers_a_conditional_full_pass() {
        static NOW: AtomicI64 = AtomicI64::new(START);
        fn clock() -> i64 {
            NOW.load(Ordering::SeqCst)
        }
        let server = feed_server();
        let db = database();
        let feed = add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        let (handle, thread) = start(context(&db, &server, clock));
        wait_for(|| is_ok(&db, feed));
        NOW.store(START + HOUR, Ordering::SeqCst);
        handle.wake();
        wait_for(|| count(&server, "/feed.xml") == 2);
        stop(handle, thread);
        let feed_requests: Vec<RecordedRequest> = server
            .requests()
            .into_iter()
            .filter(|request| request.path == "/feed.xml")
            .collect();
        assert_eq!(feed_requests[0].header("If-None-Match"), None);
        assert_eq!(feed_requests[1].header("If-None-Match"), Some(ETAG));
    }

    #[test]
    fn full_pass_schedules_the_next_one_an_hour_after_it_started() {
        let db = database();
        let context = WorkerContext {
            db,
            fetcher: Fetcher::without_discovery(),
            clock: fixed_clock,
        };
        assert_eq!(full_pass(&context), START + HOUR);
    }

    #[test]
    fn wait_until_counts_down_and_never_goes_negative() {
        assert_eq!(wait_until(100, 40), Duration::from_secs(60));
        assert_eq!(wait_until(100, 100), Duration::ZERO);
        assert_eq!(wait_until(100, 200), Duration::ZERO);
    }

    #[test]
    fn wake_reaches_the_receiver() {
        let (handle, receiver) = channel();
        handle.wake();
        assert_eq!(receiver.try_recv(), Ok(Wake::NewFeeds));
    }

    #[test]
    fn wake_without_a_running_worker_does_not_panic() {
        let (handle, receiver) = channel();
        drop(receiver);
        handle.wake();
    }

    #[test]
    fn panic_in_one_feed_does_not_stop_the_pass() {
        let db = database();
        let ids: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|name| add_subscribed_feed(&db, &format!("https://{name}.test/feed.xml")))
            .collect();
        let listed = feeds::subscribed_feeds(&lock_db(&db)).unwrap();
        let panicking = ids[1];
        let fetch = |feed: &FeedToFetch| {
            assert_ne!(feed.id, panicking, "boom");
            FetchOutcome::NotModified
        };
        run_pass(&db, &listed, fetch, fixed_clock);
        assert!(is_ok(&db, ids[0]));
        assert_eq!(
            status(&db, ids[1]),
            ("failed".to_owned(), Some(INTERNAL_ERROR.to_owned()))
        );
        assert!(is_ok(&db, ids[2]));
    }

    #[test]
    fn panic_for_a_feed_deleted_meanwhile_writes_nothing() {
        let db = database();
        let id = add_subscribed_feed(&db, "https://a.test/feed.xml");
        let listed = feeds::subscribed_feeds(&lock_db(&db)).unwrap();
        lock_db(&db)
            .execute("DELETE FROM feeds WHERE id = ?1", [id])
            .unwrap();
        let before = lock_db(&db).total_changes();
        run_pass(&db, &listed, |_| panic!("boom"), fixed_clock);
        assert_eq!(lock_db(&db).total_changes(), before);
    }

    #[test]
    fn poisoned_database_mutex_is_recovered() {
        let server = feed_server();
        let db = database();
        let feed = add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        poison(&db);
        pending_pass(&context(&db, &server, fixed_clock));
        assert!(is_ok(&db, feed));
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 2);
    }

    #[test]
    fn favicons_are_refreshed_only_when_due() {
        static NOW: AtomicI64 = AtomicI64::new(START);
        fn clock() -> i64 {
            NOW.load(Ordering::SeqCst)
        }
        let server = feed_server();
        let db = database();
        let feed = add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        let context = context(&db, &server, clock);
        full_pass(&context);
        assert_eq!(count(&server, "/favicon.ico"), 1);
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM favicons WHERE content_type = 'image/png'"
            ),
            1
        );
        NOW.store(START + 6 * DAY, Ordering::SeqCst);
        full_pass(&context);
        assert_eq!(count(&server, "/favicon.ico"), 1);
        NOW.store(START + 8 * DAY, Ordering::SeqCst);
        full_pass(&context);
        assert_eq!(count(&server, "/favicon.ico"), 2);
        assert_eq!(count(&server, "/feed.xml"), 3);
        assert!(is_ok(&db, feed));
    }

    #[test]
    fn favicon_lookup_marks_the_feed_as_checked_even_when_nothing_is_found() {
        let server = TestServer::start(|request| match request.path.as_str() {
            "/feed.xml" => response("200 OK", &[], RSS.as_bytes()),
            _ => response("404 Not Found", &[], b""),
        });
        let db = database();
        add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        full_pass(&context(&db, &server, fixed_clock));
        assert_eq!(scalar(&db, "SELECT count(*) FROM favicons"), 0);
        assert_eq!(scalar(&db, "SELECT favicon_checked_at FROM feeds"), START);
    }

    #[test]
    fn favicons_are_not_looked_up_for_feeds_that_failed() {
        let server = failing_server();
        let db = database();
        let feed = add_subscribed_feed(&db, &feed_path(&server, "/feed.xml"));
        full_pass(&context(&db, &server, fixed_clock));
        assert_eq!(status(&db, feed).0, "failed");
        assert_eq!(count(&server, "/favicon.ico"), 0);
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM feeds WHERE favicon_checked_at IS NULL"
            ),
            1
        );
    }
}
