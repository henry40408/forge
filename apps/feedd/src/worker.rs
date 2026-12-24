use crate::favicon::{self, Found, Lookup};
use crate::ingest::{self, FeedToFetch, FetchOutcome, SaveOutcome};
use crate::net::{Conditional, Fetcher};
use crate::state::lock_db;
use crate::store::favicons::{self, DueFavicon, Icon};
use crate::store::feeds::{self, FetchResult};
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
pub struct FetchGroup {
    pub url: String,
    pub conditional: Conditional,
    pub copies: Vec<i64>,
}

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
            forge_log::log!("worker is not running");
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
    pass(context, feeds::all_feeds);
    started + FULL_PASS_INTERVAL_SECONDS
}

fn pending_pass(context: &WorkerContext) {
    pass(context, feeds::pending_feeds);
}

fn pass(context: &WorkerContext, list: FeedLister) {
    let listed = list(&lock_db(&context.db));
    match listed {
        Ok(listed) => fetch_and_refresh(context, &group_by_url(listed)),
        Err(error) => forge_log::log!("worker: cannot list feeds: {error}"),
    }
}

fn group_by_url(listed: Vec<FeedToFetch>) -> Vec<FetchGroup> {
    listed
        .chunk_by(|left, right| left.url == right.url)
        .map(fetch_group)
        .collect()
}

fn fetch_group(copies: &[FeedToFetch]) -> FetchGroup {
    FetchGroup {
        url: copies[0].url.clone(),
        conditional: shared_conditional(copies),
        copies: copies.iter().map(|copy| copy.id).collect(),
    }
}

fn shared_conditional(copies: &[FeedToFetch]) -> Conditional {
    let first = conditional_of(&copies[0]);
    let agree = copies.iter().all(|copy| conditional_of(copy) == first);
    if agree { first } else { Conditional::default() }
}

fn conditional_of(copy: &FeedToFetch) -> Conditional {
    Conditional {
        etag: copy.etag.clone(),
        last_modified: copy.last_modified.clone(),
    }
}

fn fetch_and_refresh(context: &WorkerContext, groups: &[FetchGroup]) {
    let fetch =
        |group: &FetchGroup| ingest::fetch_feed(&context.fetcher, &group.url, &group.conditional);
    run_pass(&context.db, groups, fetch, context.clock);
    refresh_favicons(context);
}

fn run_pass(
    db: &Mutex<Connection>,
    groups: &[FetchGroup],
    fetch: impl Fn(&FetchGroup) -> FetchOutcome,
    clock: fn() -> i64,
) {
    for group in groups {
        process_group(db, group, &fetch, clock);
    }
}

fn process_group(
    db: &Mutex<Connection>,
    group: &FetchGroup,
    fetch: &impl Fn(&FetchGroup) -> FetchOutcome,
    clock: fn() -> i64,
) {
    match guarded(|| fetch(group)) {
        Some(outcome) => save_group(db, group, &outcome, clock),
        None => {
            forge_log::log!("worker: panic while fetching {}", group.url);
            record_group_internal_error(db, group, clock);
        }
    }
}

fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn save_group(
    db: &Mutex<Connection>,
    group: &FetchGroup,
    outcome: &FetchOutcome,
    clock: fn() -> i64,
) {
    for &feed_id in &group.copies {
        let save_at = |now| SaveOutcome {
            feed_id,
            feed_url: &group.url,
            outcome,
            now,
        };
        if let Err(error) = save_copy(db, clock, save_at) {
            forge_log::log!("worker: cannot save feed {feed_id}: {error}");
        }
    }
}

fn save_copy<'a>(
    db: &Mutex<Connection>,
    clock: fn() -> i64,
    save_at: impl FnOnce(i64) -> SaveOutcome<'a>,
) -> rusqlite::Result<()> {
    let mut conn = lock_db(db);
    let save = save_at(clock());
    let tx = conn.transaction()?;
    ingest::save_outcome(&tx, &save)?;
    tx.commit()
}

fn record_group_internal_error(db: &Mutex<Connection>, group: &FetchGroup, clock: fn() -> i64) {
    for &feed_id in &group.copies {
        if let Err(error) = record_internal_error(db, feed_id, &group.url, clock) {
            forge_log::log!("worker: cannot save feed {feed_id}: {error}");
        }
    }
}

fn record_internal_error(
    db: &Mutex<Connection>,
    feed_id: i64,
    url: &str,
    clock: fn() -> i64,
) -> rusqlite::Result<()> {
    let mut conn = lock_db(db);
    let result = FetchResult {
        status: FAILED,
        error: Some(INTERNAL_ERROR),
        checked_at: clock(),
    };
    let tx = conn.transaction()?;
    if feeds::matches(&tx, feed_id, url)? {
        feeds::set_fetch_result(&tx, feed_id, &result)?;
    }
    tx.commit()
}

fn refresh_favicons(context: &WorkerContext) {
    let due = favicons::due_favicons(&lock_db(&context.db), (context.clock)());
    match due {
        Ok(due) => due
            .chunk_by(same_icon_source)
            .for_each(|group| refresh_favicon_group(context, group)),
        Err(error) => forge_log::log!("worker: cannot list favicons: {error}"),
    }
}

fn same_icon_source(left: &DueFavicon, right: &DueFavicon) -> bool {
    left.site_url == right.site_url && left.icon_url == right.icon_url
}

fn refresh_favicon_group(context: &WorkerContext, group: &[DueFavicon]) {
    let found = guarded(|| look_up(&context.fetcher, &group[0])).unwrap_or_else(|| {
        forge_log::log!(
            "worker: panic while looking up favicon of {}",
            group[0].site_url
        );
        None
    });
    let now = (context.clock)();
    for feed in group {
        let saved = save_favicon(&context.db, feed.feed_id, found.as_ref(), now);
        if let Err(error) = saved {
            forge_log::log!(
                "worker: cannot save favicon of feed {}: {error}",
                feed.feed_id
            );
        }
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
    use crate::image_type::ImageType;
    use crate::net::test_server::{RecordedRequest, Reply, TestServer, response};
    use crate::store::test_support::{add_feed, add_user, open};
    use rusqlite::params;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::thread::JoinHandle;

    const START: i64 = 1_700_000_000;
    const HOUR: i64 = 60 * 60;
    const DAY: i64 = 24 * HOUR;
    const USER: i64 = 1;
    const BOB: i64 = 2;
    const ETAG: &str = "\"v1\"";
    const SECOND_ETAG: &str = "\"v2\"";
    const MODIFIED: &str = "Tue, 01 Nov 2022 10:00:00 GMT";
    const FEED_URL: &str = "https://a.test/feed.xml";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nicon";
    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example</title><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item><item><guid>b</guid><title>Second</title><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate><description>two</description></item></channel></rss>"#;

    const RSS_THREE: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example</title><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item><item><guid>b</guid><title>Second</title><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate><description>two</description></item><item><guid>c</guid><title>Third</title><pubDate>Thu, 03 Nov 2022 10:00:00 +0000</pubDate><description>three</description></item></channel></rss>"#;

    type Db = Arc<Mutex<Connection>>;

    #[derive(Debug, PartialEq, Eq)]
    struct Snapshot {
        etag: Option<String>,
        checked_at: Option<i64>,
        status: String,
        articles: i64,
    }

    fn fixed_clock() -> i64 {
        START
    }

    fn database() -> Db {
        let conn = open();
        assert_eq!(add_user(&conn, "alice"), USER);
        Arc::new(Mutex::new(conn))
    }

    fn add_subscribed_feed(db: &Db, url: &str) -> i64 {
        add_feed(&lock_db(db), USER, url)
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

    fn shared_database() -> Db {
        let db = database();
        assert_eq!(add_user(&lock_db(&db), "bob"), BOB);
        db
    }

    fn add_copies(db: &Db, url: &str) -> (i64, i64) {
        let conn = lock_db(db);
        (add_feed(&conn, USER, url), add_feed(&conn, BOB, url))
    }

    fn requests_to(server: &TestServer, path: &str) -> Vec<RecordedRequest> {
        server
            .requests()
            .into_iter()
            .filter(|request| request.path == path)
            .collect()
    }

    fn article_ids(db: &Db, feed: i64) -> Vec<i64> {
        let conn = lock_db(db);
        let mut statement = conn
            .prepare("SELECT id FROM articles WHERE feed_id = ?1 ORDER BY id")
            .unwrap();
        statement
            .query_map([feed], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<i64>, _>>()
            .unwrap()
    }

    fn etag_of(db: &Db, feed: i64) -> Option<String> {
        lock_db(db)
            .query_row("SELECT etag FROM feeds WHERE id = ?1", [feed], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn title_of(db: &Db, feed: i64) -> String {
        lock_db(db)
            .query_row("SELECT title FROM feeds WHERE id = ?1", [feed], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn snapshot(db: &Db, feed: i64) -> Snapshot {
        lock_db(db)
            .query_row(
                "SELECT etag, checked_at, fetch_status, (SELECT count(*) FROM articles WHERE feed_id = feeds.id) FROM feeds WHERE id = ?1",
                [feed],
                |row| {
                    Ok(Snapshot {
                        etag: row.get(0)?,
                        checked_at: row.get(1)?,
                        status: row.get(2)?,
                        articles: row.get(3)?,
                    })
                },
            )
            .unwrap()
    }

    fn listed(id: i64, url: &str, etag: Option<&str>, last_modified: Option<&str>) -> FeedToFetch {
        FeedToFetch {
            id,
            url: url.to_owned(),
            etag: etag.map(str::to_owned),
            last_modified: last_modified.map(str::to_owned),
        }
    }

    fn conditional(etag: Option<&str>, last_modified: Option<&str>) -> Conditional {
        Conditional {
            etag: etag.map(str::to_owned),
            last_modified: last_modified.map(str::to_owned),
        }
    }

    fn single_group(listed: Vec<FeedToFetch>) -> FetchGroup {
        let mut groups = group_by_url(listed);
        assert_eq!(groups.len(), 1);
        groups.remove(0)
    }

    fn due_database(server: &TestServer, site_paths: &[&str]) -> (Db, Vec<i64>) {
        let db: Db = Arc::new(Mutex::new(open()));
        let feeds = site_paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let conn = lock_db(&db);
                let user = add_user(&conn, &format!("user{index}"));
                let feed = add_feed(&conn, user, FEED_URL);
                conn.execute(
                    "UPDATE feeds SET site_url = ?2, fetch_status = 'ok' WHERE id = ?1",
                    params![feed, server.url(path).as_str()],
                )
                .unwrap();
                feed
            })
            .collect();
        (db, feeds)
    }

    fn favicon_requests(site_paths: &[&str]) -> usize {
        let server = feed_server();
        let (db, _) = due_database(&server, site_paths);
        refresh_favicons(&context(&db, &server, fixed_clock));
        server.requests().len()
    }

    fn favicon_rows(db: &Db, feed: i64) -> i64 {
        lock_db(db)
            .query_row(
                "SELECT count(*) FROM favicons WHERE feed_id = ?1",
                [feed],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn feed_checked_at(db: &Db, feed: i64) -> Option<i64> {
        lock_db(db)
            .query_row(
                "SELECT checked_at FROM feeds WHERE id = ?1",
                [feed],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn checked_at(db: &Db, feed: i64) -> Option<i64> {
        lock_db(db)
            .query_row(
                "SELECT favicon_checked_at FROM feeds WHERE id = ?1",
                [feed],
                |row| row.get(0),
            )
            .unwrap()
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
        let groups = group_by_url(feeds::all_feeds(&lock_db(&db)).unwrap());
        let panicking = groups[1].url.clone();
        let fetch = |group: &FetchGroup| {
            assert_ne!(group.url, panicking, "boom");
            FetchOutcome::NotModified
        };
        run_pass(&db, &groups, fetch, fixed_clock);
        assert!(is_ok(&db, ids[0]));
        assert_eq!(
            status(&db, ids[1]),
            ("failed".to_owned(), Some(INTERNAL_ERROR.to_owned()))
        );
        assert_eq!(feed_checked_at(&db, ids[1]), Some(START));
        assert!(is_ok(&db, ids[2]));
    }

    #[test]
    fn panic_for_a_feed_deleted_meanwhile_writes_nothing() {
        let db = database();
        let id = add_subscribed_feed(&db, "https://a.test/feed.xml");
        let groups = group_by_url(feeds::all_feeds(&lock_db(&db)).unwrap());
        lock_db(&db)
            .execute("DELETE FROM feeds WHERE id = ?1", [id])
            .unwrap();
        let before = lock_db(&db).total_changes();
        run_pass(&db, &groups, |_| panic!("boom"), fixed_clock);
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

    #[test]
    fn copies_with_equal_validators_form_one_group_with_those_validators() {
        let group = single_group(vec![
            listed(1, FEED_URL, Some(ETAG), Some(MODIFIED)),
            listed(2, FEED_URL, Some(ETAG), Some(MODIFIED)),
        ]);
        assert_eq!(group.url, FEED_URL);
        assert_eq!(group.conditional, conditional(Some(ETAG), Some(MODIFIED)));
        assert_eq!(group.copies, [1, 2]);
    }

    #[test]
    fn a_single_copy_keeps_its_own_validators() {
        let group = single_group(vec![listed(1, FEED_URL, Some(ETAG), None)]);
        assert_eq!(group.conditional, conditional(Some(ETAG), None));
        assert_eq!(group.copies, [1]);
    }

    #[test]
    fn copies_with_different_etags_form_one_unconditional_group() {
        let group = single_group(vec![
            listed(1, FEED_URL, Some(ETAG), Some(MODIFIED)),
            listed(2, FEED_URL, Some(SECOND_ETAG), Some(MODIFIED)),
        ]);
        assert_eq!(group.conditional, Conditional::default());
        assert_eq!(group.copies, [1, 2]);
    }

    #[test]
    fn copies_with_different_modification_dates_form_one_unconditional_group() {
        let group = single_group(vec![
            listed(1, FEED_URL, Some(ETAG), Some(MODIFIED)),
            listed(2, FEED_URL, Some(ETAG), None),
        ]);
        assert_eq!(group.conditional, Conditional::default());
    }

    #[test]
    fn a_copy_without_validators_makes_the_whole_group_unconditional() {
        let group = single_group(vec![
            listed(1, FEED_URL, Some(ETAG), Some(MODIFIED)),
            listed(2, FEED_URL, None, None),
        ]);
        assert_eq!(group.conditional, Conditional::default());
        assert_eq!(group.copies, [1, 2]);
    }

    #[test]
    fn different_urls_form_separate_groups_with_their_own_validators() {
        let groups = group_by_url(vec![
            listed(1, "https://a.test/one.xml", Some(ETAG), None),
            listed(2, "https://a.test/one.xml", Some(ETAG), None),
            listed(3, "https://a.test/two.xml", Some(SECOND_ETAG), None),
        ]);
        let expected = [
            FetchGroup {
                url: "https://a.test/one.xml".to_owned(),
                conditional: conditional(Some(ETAG), None),
                copies: vec![1, 2],
            },
            FetchGroup {
                url: "https://a.test/two.xml".to_owned(),
                conditional: conditional(Some(SECOND_ETAG), None),
                copies: vec![3],
            },
        ];
        assert_eq!(groups, expected);
    }

    #[test]
    fn two_subscribers_of_one_url_cause_one_request_and_store_separately() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        full_pass(&context(&db, &server, fixed_clock));
        assert_eq!(requests_to(&server, "/feed.xml").len(), 1);
        assert!(is_ok(&db, alice));
        assert!(is_ok(&db, bob));
        let alice_articles = article_ids(&db, alice);
        let bob_articles = article_ids(&db, bob);
        assert_eq!(alice_articles.len(), 2);
        assert_eq!(bob_articles.len(), 2);
        assert!(alice_articles.iter().all(|id| !bob_articles.contains(id)));
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 4);
        assert_eq!(etag_of(&db, alice).as_deref(), Some(ETAG));
        assert_eq!(etag_of(&db, bob).as_deref(), Some(ETAG));
    }

    #[test]
    fn next_pass_sends_the_shared_validators_and_adds_nothing() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        let context = context(&db, &server, fixed_clock);
        full_pass(&context);
        full_pass(&context);
        let requests = requests_to(&server, "/feed.xml");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].header("If-None-Match"), None);
        assert_eq!(requests[1].header("If-None-Match"), Some(ETAG));
        assert_eq!(article_ids(&db, alice).len(), 2);
        assert_eq!(article_ids(&db, bob).len(), 2);
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 4);
    }

    #[test]
    fn not_modified_marks_every_copy_ok_and_writes_no_articles() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        lock_db(&db)
            .execute("UPDATE feeds SET etag = ?1", [ETAG])
            .unwrap();
        full_pass(&context(&db, &server, fixed_clock));
        let requests = requests_to(&server, "/feed.xml");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].header("If-None-Match"), Some(ETAG));
        assert!(is_ok(&db, alice));
        assert!(is_ok(&db, bob));
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 0);
    }

    #[test]
    fn copies_with_different_validators_get_one_unconditional_request_and_converge() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        lock_db(&db)
            .execute("UPDATE feeds SET etag = '\"old\"' WHERE id = ?1", [alice])
            .unwrap();
        full_pass(&context(&db, &server, fixed_clock));
        let requests = requests_to(&server, "/feed.xml");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].header("If-None-Match"), None);
        assert_eq!(etag_of(&db, alice).as_deref(), Some(ETAG));
        assert_eq!(etag_of(&db, bob).as_deref(), Some(ETAG));
        assert_eq!(article_ids(&db, alice).len(), 2);
        assert_eq!(article_ids(&db, bob).len(), 2);
    }

    #[test]
    fn failure_marks_every_copy_failed_and_keeps_their_articles() {
        let failing = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&failing);
        let server = TestServer::start(move |request| {
            if request.path != "/feed.xml" {
                return response("404 Not Found", &[], b"");
            }
            if flag.load(Ordering::SeqCst) {
                return response("500 Internal Server Error", &[], b"");
            }
            response("200 OK", &[], RSS.as_bytes())
        });
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        let context = context(&db, &server, fixed_clock);
        full_pass(&context);
        failing.store(true, Ordering::SeqCst);
        full_pass(&context);
        let reason = Some("伺服器回應 HTTP 500".to_owned());
        for feed in [alice, bob] {
            assert_eq!(status(&db, feed), ("failed".to_owned(), reason.clone()));
            assert_eq!(article_ids(&db, feed).len(), 2);
        }
        assert_eq!(requests_to(&server, "/feed.xml").len(), 2);
    }

    #[test]
    fn each_copy_applies_its_own_title_rule() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        lock_db(&db)
            .execute(
                "UPDATE feeds SET title = 'My Name', title_from_opml = 1 WHERE id = ?1",
                [alice],
            )
            .unwrap();
        full_pass(&context(&db, &server, fixed_clock));
        assert_eq!(title_of(&db, alice), "My Name");
        assert_eq!(title_of(&db, bob), "Example");
    }

    #[test]
    fn wake_pass_fetches_only_the_new_copy_unconditionally() {
        let served = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&served);
        let server = TestServer::start(move |request| {
            if request.path != "/feed.xml" {
                return response("404 Not Found", &[], b"");
            }
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                return response("200 OK", &[("ETag", ETAG)], RSS.as_bytes());
            }
            response("200 OK", &[("ETag", SECOND_ETAG)], RSS_THREE.as_bytes())
        });
        let db = shared_database();
        let url = feed_path(&server, "/feed.xml");
        let alice = add_subscribed_feed(&db, &url);
        let context = context(&db, &server, fixed_clock);
        full_pass(&context);
        let alice_before = snapshot(&db, alice);
        let imported = Snapshot {
            etag: Some(ETAG.to_owned()),
            checked_at: Some(START),
            status: "ok".to_owned(),
            articles: 2,
        };
        assert_eq!(alice_before, imported);
        let bob = add_feed(&lock_db(&db), BOB, &url);
        pending_pass(&context);
        let requests = requests_to(&server, "/feed.xml");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].header("If-None-Match"), None);
        assert_eq!(snapshot(&db, alice), alice_before);
        let filled = Snapshot {
            etag: Some(SECOND_ETAG.to_owned()),
            checked_at: Some(START),
            status: "ok".to_owned(),
            articles: 3,
        };
        assert_eq!(snapshot(&db, bob), filled);
    }

    #[test]
    fn copy_deleted_while_fetching_does_not_stop_the_other_copy() {
        let server = feed_server();
        let db = shared_database();
        let (alice, bob) = add_copies(&db, &feed_path(&server, "/feed.xml"));
        let groups = group_by_url(feeds::all_feeds(&lock_db(&db)).unwrap());
        let fetcher = server.fetcher();
        let fetch = |group: &FetchGroup| {
            lock_db(&db)
                .execute("DELETE FROM feeds WHERE id = ?1", [alice])
                .unwrap();
            ingest::fetch_feed(&fetcher, &group.url, &group.conditional)
        };
        run_pass(&db, &groups, fetch, fixed_clock);
        assert_eq!(scalar(&db, "SELECT count(*) FROM feeds"), 1);
        assert!(is_ok(&db, bob));
        assert_eq!(article_ids(&db, bob).len(), 2);
        assert_eq!(scalar(&db, "SELECT count(*) FROM articles"), 2);
    }

    #[test]
    fn panic_while_fetching_marks_every_copy_failed() {
        let db = shared_database();
        let (alice, bob) = add_copies(&db, FEED_URL);
        let groups = group_by_url(feeds::all_feeds(&lock_db(&db)).unwrap());
        run_pass(&db, &groups, |_| panic!("boom"), fixed_clock);
        let failed = ("failed".to_owned(), Some(INTERNAL_ERROR.to_owned()));
        assert_eq!(status(&db, alice), failed);
        assert_eq!(status(&db, bob), failed);
    }

    #[test]
    fn copies_due_on_one_site_cost_the_requests_of_a_single_copy() {
        let single = favicon_requests(&["/"]);
        assert!(single > 0);
        assert_eq!(favicon_requests(&["/", "/"]), single);
    }

    #[test]
    fn copies_due_on_different_sites_are_looked_up_separately() {
        let single = favicon_requests(&["/"]);
        assert_eq!(favicon_requests(&["/", "/other/"]), 2 * single);
    }

    #[test]
    fn each_copy_of_a_shared_lookup_stores_its_own_icon_and_check_time() {
        let server = feed_server();
        let (db, feeds) = due_database(&server, &["/", "/"]);
        refresh_favicons(&context(&db, &server, fixed_clock));
        for feed in feeds {
            assert_eq!(favicon_rows(&db, feed), 1);
            assert_eq!(checked_at(&db, feed), Some(START));
        }
        assert_eq!(scalar(&db, "SELECT count(*) FROM favicons"), 2);
    }

    #[test]
    fn deleted_copy_does_not_stop_the_other_copies_of_a_favicon_group() {
        let server = feed_server();
        let (db, feeds) = due_database(&server, &["/", "/"]);
        let group = favicons::due_favicons(&lock_db(&db), START).unwrap();
        assert_eq!(group.chunk_by(same_icon_source).count(), 1);
        lock_db(&db)
            .execute("DELETE FROM feeds WHERE id = ?1", [feeds[0]])
            .unwrap();
        refresh_favicon_group(&context(&db, &server, fixed_clock), &group);
        assert_eq!(favicon_rows(&db, feeds[0]), 0);
        assert_eq!(favicon_rows(&db, feeds[1]), 1);
        assert_eq!(checked_at(&db, feeds[1]), Some(START));
        let found = Found {
            kind: ImageType::Png,
            body: PNG.to_vec(),
        };
        assert!(save_favicon(&db, feeds[0], Some(&found), START).is_ok());
        assert_eq!(favicon_rows(&db, feeds[0]), 0);
    }

    const BATCH_BOUNDARY: i64 = 1_700_000_400;
    const LOCK_WAIT: Duration = Duration::from_millis(30);

    fn parsed_rss() -> FetchOutcome {
        ingest::parse_body(RSS.as_bytes(), &Url::parse(FEED_URL).unwrap(), None, None)
    }

    #[test]
    fn a_save_reads_the_clock_only_once_it_holds_the_lock() {
        static TIME: AtomicI64 = AtomicI64::new(BATCH_BOUNDARY - 1);
        static FETCHED: AtomicBool = AtomicBool::new(false);
        fn clock() -> i64 {
            TIME.load(Ordering::SeqCst)
        }
        let db = database();
        add_subscribed_feed(&db, FEED_URL);
        let group = single_group(feeds::all_feeds(&lock_db(&db)).unwrap());
        let held = lock_db(&db);
        let saver = {
            let db = Arc::clone(&db);
            thread::spawn(move || {
                let fetch = |_: &FetchGroup| {
                    FETCHED.store(true, Ordering::SeqCst);
                    parsed_rss()
                };
                process_group(&db, &group, &fetch, clock);
            })
        };
        wait_for(|| FETCHED.load(Ordering::SeqCst));
        thread::sleep(LOCK_WAIT);
        TIME.store(BATCH_BOUNDARY, Ordering::SeqCst);
        drop(held);
        saver.join().unwrap();
        let sql = format!("SELECT count(*) FROM articles WHERE fetched_at = {BATCH_BOUNDARY}");
        assert_eq!(scalar(&db, &sql), 2);
    }

    #[test]
    fn each_subscription_of_a_group_is_saved_with_its_own_time() {
        static TIME: AtomicI64 = AtomicI64::new(START);
        fn clock() -> i64 {
            TIME.fetch_add(1, Ordering::SeqCst)
        }
        let db = shared_database();
        let (alice, bob) = add_copies(&db, FEED_URL);
        let group = single_group(feeds::all_feeds(&lock_db(&db)).unwrap());
        process_group(&db, &group, &|_: &FetchGroup| parsed_rss(), clock);
        let fetched_at = |feed: i64| {
            let sql = format!("SELECT max(fetched_at) FROM articles WHERE feed_id = {feed}");
            scalar(&db, &sql)
        };
        assert_eq!([fetched_at(alice), fetched_at(bob)], [START, START + 1]);
    }
}
