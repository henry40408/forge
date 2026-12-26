use super::ntfy_tests::{Reply, Server};
use super::plan::{Planner, Step};
use super::{Notifier, Tested};
use crate::clock::{Clock, Reading};
use crate::store::channels::{Channel, Problem, Service};
use crate::store::deliveries::Waiting;
use crate::watch::{Alarm, Watch};
use rusqlite::{Connection, params};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection};
use std::sync::atomic::{AtomicI64, AtomicU16, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use ui::Lang;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
const NO_ANSWER: i64 = 1;
const GAVE_UP: i64 = 3;
const FAILED: i64 = 3;
const RECOVERED: i64 = 4;

struct Frozen {
    _release: mpsc::Sender<()>,
}

fn freeze() -> Frozen {
    tokio::time::pause();
    let (release, held) = mpsc::channel::<()>();
    tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    Frozen { _release: release }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}

async fn settle(rounds: u32) {
    for _ in 0..rounds {
        std::thread::sleep(Duration::from_millis(1));
        tokio::time::advance(Duration::from_millis(1)).await;
    }
}

async fn finished<T>(task: JoinHandle<T>) -> T {
    for _ in 0..100 {
        settle(20).await;
        if task.is_finished() {
            break;
        }
    }
    assert!(task.is_finished(), "the task never finished");
    task.await.unwrap()
}

async fn until(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("never happened: {what}");
}

async fn pass(seconds: u64) {
    tokio::time::advance(Duration::from_secs(seconds)).await;
    settle(30).await;
}

async fn pass_slowly(seconds: u64) {
    for _ in 0..seconds {
        pass(1).await;
    }
}

async fn next_after(server: &Server, wait: u64) {
    let before = server.count();
    pass(wait - 3).await;
    assert_eq!(server.count(), before, "sent before {wait} seconds");
    for _ in 0..8 {
        pass(1).await;
        if server.count() > before {
            return;
        }
    }
    panic!("not sent after {wait} seconds");
}

struct Fixture {
    db: Arc<Mutex<Connection>>,
    notifier: Notifier,
    clock: Clock,
    jumped: Arc<AtomicI64>,
    stop: watch::Sender<bool>,
}

fn clock(jumped: Arc<AtomicI64>) -> Clock {
    let started = Instant::now();
    Clock::with(move || {
        let monotonic = started.elapsed().as_secs() as i64;
        Reading {
            wall: NOW + monotonic + jumped.load(Ordering::Relaxed),
            monotonic,
        }
    })
}

fn execute(db: &Mutex<Connection>, sql: &str, params: impl rusqlite::Params) -> i64 {
    let conn = db.lock().unwrap();
    conn.execute(sql, params).unwrap();
    conn.last_insert_rowid()
}

impl Fixture {
    fn new() -> Fixture {
        let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
        let db = Arc::new(Mutex::new(conn));
        execute(&db, "INSERT INTO users (id, username) VALUES (1, 'a')", []);
        execute(
            &db,
            "INSERT INTO projects (id, user_id, name) VALUES (1, 1, 'nas')",
            [],
        );
        let jumped = Arc::new(AtomicI64::new(0));
        let clock = clock(jumped.clone());
        Fixture {
            notifier: Notifier::new(db.clone(), clock.clone()),
            db,
            clock,
            jumped,
            stop: watch::channel(false).0,
        }
    }

    fn with_ntfy(server: &Server) -> Fixture {
        let fixture = Fixture::new();
        execute(
            &fixture.db,
            "UPDATE settings SET ntfy_url = ?1, ntfy_token = 'tk_secret'",
            [&server.url],
        );
        fixture
    }

    fn with_pushover(server: &Server) -> Fixture {
        let mut fixture = Fixture::new();
        execute(
            &fixture.db,
            "UPDATE settings SET pushover_token = 'app_token'",
            [],
        );
        let url = format!("{}/1/messages.json", server.url);
        fixture.notifier = fixture.notifier.with_pushover_url(&url);
        fixture
    }

    fn now(&self) -> i64 {
        self.clock.wall()
    }

    fn channel(&self, service: Service, target: &str) -> Channel {
        let id = execute(
            &self.db,
            "INSERT INTO channels (project_id, name, kind, target, lang) \
             VALUES (1, ?1, ?2, ?1, 1)",
            params![target, service as i64],
        );
        Channel {
            id,
            project_id: 1,
            name: target.to_string(),
            service,
            target: target.to_string(),
            lang: Lang::En,
            problem: None,
        }
    }

    fn channel_of(&self, user: i64, target: &str) -> Channel {
        execute(
            &self.db,
            "INSERT INTO users (id, username) VALUES (?1, ?2)",
            params![user, target],
        );
        execute(
            &self.db,
            "INSERT INTO projects (id, user_id, name) VALUES (?1, ?1, 'own')",
            [user],
        );
        let channel = self.channel(Service::Ntfy, target);
        execute(
            &self.db,
            "UPDATE channels SET project_id = ?1 WHERE id = ?2",
            [user, channel.id],
        );
        Channel {
            project_id: user,
            ..channel
        }
    }

    fn check_of(&self, project: i64, name: &str) -> i64 {
        let check = self.check(name);
        execute(
            &self.db,
            "UPDATE checks SET project_id = ?1 WHERE id = ?2",
            [project, check],
        );
        check
    }

    fn restarted(&self) -> Fixture {
        self.stop.send_replace(true);
        Fixture {
            db: self.db.clone(),
            notifier: Notifier::new(self.db.clone(), self.clock.clone()),
            clock: self.clock.clone(),
            jumped: self.jumped.clone(),
            stop: watch::channel(false).0,
        }
    }

    fn test(&self, channel: &Channel) -> JoinHandle<Tested> {
        let notifier = self.notifier.clone();
        let channel = channel.clone();
        tokio::spawn(async move { notifier.test(channel).await.unwrap() })
    }

    fn retry_now(&self, service: Service) {
        let conn = self.db.lock().unwrap();
        self.notifier.retry_now(&conn, service).unwrap();
    }

    fn check(&self, name: &str) -> i64 {
        execute(
            &self.db,
            "INSERT INTO checks (project_id, name, uuid, by_cron, every, cron, zone, grace, run_limit) \
             VALUES (1, ?1, randomblob(16), 0, 3600, '', 'UTC', 3600, 3600)",
            [name],
        )
    }

    fn delivery(&self, channel: &Channel, check: i64, at: i64) -> i64 {
        let id = execute(
            &self.db,
            "INSERT INTO deliveries (channel_id, check_id, event, at) VALUES (?1, ?2, ?3, ?4)",
            params![channel.id, check, FAILED, at],
        );
        self.notifier.wake();
        id
    }

    fn replace_event(&self, id: i64, event: i64) {
        execute(
            &self.db,
            "UPDATE deliveries SET event = ?1, at = ?2, refused = 0 WHERE id = ?3",
            params![event, self.now(), id],
        );
        self.notifier.wake();
    }

    fn waiting(&self) -> i64 {
        self.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM deliveries", [], |row| row.get(0))
            .unwrap()
    }

    fn problem(&self, channel: &Channel) -> Option<i64> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT problem FROM channels WHERE id = ?1",
                [channel.id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn run(&self, service: Service) -> JoinHandle<()> {
        tokio::spawn(self.notifier.clone().run(service, self.stop.subscribe()))
    }

    fn run_watch(&self) -> JoinHandle<()> {
        let watch = Watch {
            db: self.db.clone(),
            alarm: Alarm::default(),
            notifier: self.notifier.clone(),
            clock: self.clock.clone(),
        };
        tokio::spawn(watch.run(self.stop.subscribe()))
    }
}

fn topics(server: &Server) -> Vec<String> {
    server
        .requests()
        .iter()
        .filter_map(|request| request.json("topic"))
        .collect()
}

async fn answering(status: Arc<AtomicU16>) -> Server {
    Server::start(move |_| match status.load(Ordering::Relaxed) {
        200 => Reply::ok(),
        other => Reply::status(other),
    })
    .await
}

#[tokio::test]
async fn a_delivered_message_is_deleted_and_the_problem_cleared() {
    for service in [Service::Ntfy, Service::Pushover] {
        let server = Server::start(|_| Reply::ok()).await;
        let fixture = match service {
            Service::Ntfy => Fixture::with_ntfy(&server),
            Service::Pushover => Fixture::with_pushover(&server),
        };
        let channel = fixture.channel(service, "phone");
        execute(&fixture.db, "UPDATE channels SET problem = 1500", []);
        fixture.delivery(&channel, fixture.check("backup"), fixture.now());
        fixture.run(service);
        until("the row is deleted", || fixture.waiting() == 0).await;
        until("the problem is cleared", || {
            fixture.problem(&channel).is_none()
        })
        .await;
        assert_eq!(server.count(), 1, "{service:?}");
    }
}

#[tokio::test]
async fn messages_go_out_oldest_first_and_a_second_apart() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    for topic in ["first", "second", "third"] {
        let channel = fixture.channel(Service::Ntfy, topic);
        fixture.delivery(&channel, fixture.check(topic), fixture.now());
    }
    fixture.run(Service::Ntfy);
    settle(50).await;
    assert_eq!(topics(&server), ["first"]);
    tokio::time::advance(Duration::from_millis(800)).await;
    settle(30).await;
    assert_eq!(topics(&server), ["first"]);
    pass(1).await;
    pass(1).await;
    assert_eq!(topics(&server), ["first", "second", "third"]);
}

#[tokio::test]
async fn two_messages_about_one_check_on_one_channel_are_a_minute_apart() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    let check = fixture.check("backup");
    fixture.delivery(&channel, check, fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    assert_eq!(server.count(), 1);
    pass(2).await;
    fixture.delivery(&channel, check, fixture.now());
    fixture.delivery(&channel, fixture.check("other"), fixture.now());
    pass(2).await;
    assert_eq!(server.count(), 2, "another check does not wait");
    next_after(&server, 56).await;
    assert_eq!(fixture.waiting(), 0);
}

#[tokio::test]
async fn the_minute_counts_from_start_to_start_of_a_send() {
    let server = Server::start(|_| Reply::ok().after(8)).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    let check = fixture.check("backup");
    fixture.delivery(&channel, check, fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass_slowly(10).await;
    assert_eq!(fixture.waiting(), 0);
    fixture.delivery(&channel, check, fixture.now());
    next_after(&server, 50).await;
}

#[tokio::test]
async fn a_row_replaced_while_it_is_sent_is_deleted_with_the_answer() {
    let server = Server::start(|_| Reply::ok().after(5)).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    let row = fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass_slowly(2).await;
    fixture.replace_event(row, FAILED);
    pass_slowly(5).await;
    assert_eq!(fixture.waiting(), 0);
    pass(120).await;
    assert_eq!(server.count(), 1);
}

#[tokio::test]
async fn an_unanswered_server_is_given_up_after_10_seconds() {
    let server = Server::start(|_| Reply::silence()).await;
    let fixture = Fixture::with_ntfy(&server);
    let channel = fixture.channel(Service::Ntfy, "phone");
    let notifier = fixture.notifier.clone();
    let test = tokio::spawn(async move { notifier.test(channel).await });
    until("the request arrives", || server.count() == 1).await;
    tokio::time::pause();
    let started = Instant::now();
    let answer = test.await.unwrap().unwrap();
    assert_eq!(answer, Tested::Failed(Problem::NoAnswer));
    assert!(started.elapsed() <= Duration::from_secs(11));
    assert!(started.elapsed() >= Duration::from_secs(8));
}

#[tokio::test]
async fn a_failure_waits_longer_each_time_up_to_30_minutes() {
    let server = Server::start(|_| Reply::status(503)).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    assert_eq!(server.count(), 1);
    assert_eq!(fixture.problem(&channel), Some(1503));
    for wait in [30, 60, 120, 300, 600, 1800, 1800] {
        next_after(&server, wait).await;
    }
    assert_eq!(fixture.waiting(), 1);
}

#[tokio::test]
async fn every_retried_answer_keeps_the_row_and_names_the_problem() {
    for (status, problem) in [(500, 1500), (302, 1302), (404, 1404), (429, 1429)] {
        let server = Server::start(move |_| Reply::status(status)).await;
        let fixture = Fixture::with_ntfy(&server);
        let channel = fixture.channel(Service::Ntfy, "phone");
        fixture.delivery(&channel, fixture.check("backup"), fixture.now());
        fixture.run(Service::Ntfy);
        until("the problem is written", || {
            fixture.problem(&channel) == Some(problem)
        })
        .await;
        assert_eq!(fixture.waiting(), 1, "{status}");
    }
}

#[tokio::test]
async fn a_server_that_cannot_be_reached_is_no_answer() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let fixture = Fixture::new();
    execute(
        &fixture.db,
        "UPDATE settings SET ntfy_url = ?1",
        [format!("http://127.0.0.1:{port}")],
    );
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    until("the problem is written", || {
        fixture.problem(&channel) == Some(NO_ANSWER)
    })
    .await;
    assert_eq!(fixture.waiting(), 1);
}

#[tokio::test]
async fn after_a_server_error_the_whole_service_waits_and_then_takes_another_channel() {
    let server = Server::start(|request| match request.json("topic").as_deref() {
        Some("bad") => Reply::status(500),
        _ => Reply::ok(),
    })
    .await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let bad = fixture.channel(Service::Ntfy, "bad");
    let good = fixture.channel(Service::Ntfy, "good");
    fixture.delivery(&bad, fixture.check("one"), fixture.now());
    fixture.delivery(&good, fixture.check("two"), fixture.now());
    fixture.delivery(&good, fixture.check("three"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass(3).await;
    assert_eq!(topics(&server), ["bad"], "the service waits");
    pass_slowly(10).await;
    let sent = topics(&server);
    assert_eq!(sent.get(1).map(String::as_str), Some("good"), "{sent:?}");
    assert_eq!(sent.iter().filter(|topic| *topic == "good").count(), 2);
    assert_eq!(fixture.waiting(), 1);
    assert_eq!(fixture.problem(&good), None);
}

#[tokio::test]
async fn a_channel_that_kept_failing_delays_a_later_message_of_another_by_seconds() {
    let server = Server::start(|request| match request.json("topic").as_deref() {
        Some("bad") => Reply::status(500),
        _ => Reply::ok(),
    })
    .await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let bad = fixture.channel(Service::Ntfy, "bad");
    let good = fixture.channel(Service::Ntfy, "good");
    fixture.delivery(&bad, fixture.check("one"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    for wait in [30, 60, 120, 300] {
        next_after(&server, wait).await;
    }
    fixture.delivery(&good, fixture.check("two"), fixture.now());
    fixture.notifier.wake();
    pass_slowly(10).await;
    assert_eq!(topics(&server).last().map(String::as_str), Some("good"));
}

#[tokio::test]
async fn a_channel_answered_4xx_does_not_hold_up_the_others() {
    for status in [403, 429] {
        let server = Server::start(move |request| match request.json("topic").as_deref() {
            Some("bad") => Reply::status(status),
            _ => Reply::ok(),
        })
        .await;
        let fixture = Fixture::with_ntfy(&server);
        let _frozen = freeze();
        let bad = fixture.channel(Service::Ntfy, "bad");
        let good = fixture.channel(Service::Ntfy, "good");
        fixture.delivery(&bad, fixture.check("one"), fixture.now());
        fixture.delivery(&good, fixture.check("two"), fixture.now());
        fixture.run(Service::Ntfy);
        settle(50).await;
        pass(1).await;
        pass(1).await;
        assert_eq!(topics(&server), ["bad", "good"], "{status}");
        assert_eq!(fixture.waiting(), 1, "{status}");
    }
}

struct Refused {
    status: Arc<AtomicU16>,
    server: Server,
    fixture: Fixture,
    channel: Channel,
    check: i64,
    row: i64,
}

impl Refused {
    async fn once(code: u16) -> (Refused, Frozen) {
        let status = Arc::new(AtomicU16::new(code));
        let server = answering(status.clone()).await;
        let fixture = Fixture::with_pushover(&server);
        let frozen = freeze();
        let channel = fixture.channel(Service::Pushover, "user");
        let check = fixture.check("backup");
        let row = fixture.delivery(&channel, check, fixture.now());
        fixture.run(Service::Pushover);
        settle(50).await;
        assert_eq!(server.count(), 1);
        let refused = Refused {
            status,
            server,
            fixture,
            channel,
            check,
            row,
        };
        (refused, frozen)
    }

    fn accept_from_now_on(&self) {
        self.status.store(200, Ordering::Relaxed);
    }

    async fn wait_two_hours(&self) {
        for _ in 0..4 {
            pass(1800).await;
        }
    }
}

#[tokio::test]
async fn a_refused_message_is_sent_again_only_after_the_settings_are_saved() {
    for code in [400, 429] {
        let (refused, _frozen) = Refused::once(code).await;
        let problem = refused.fixture.problem(&refused.channel);
        assert_eq!(problem, Some(2000 + i64::from(code)));
        refused.wait_two_hours().await;
        assert_eq!(refused.server.count(), 1, "no retry by itself");
        refused.accept_from_now_on();
        refused.fixture.retry_now(Service::Pushover);
        pass(1).await;
        pass(1).await;
        assert_eq!(refused.server.count(), 2);
        assert_eq!(refused.fixture.waiting(), 0);
    }
}

#[tokio::test]
async fn a_successful_test_sends_the_refused_messages() {
    let (refused, _frozen) = Refused::once(400).await;
    refused.accept_from_now_on();
    pass(20).await;
    let notifier = refused.fixture.notifier.clone();
    let channel = refused.channel.clone();
    let test = tokio::spawn(async move { notifier.test(channel).await });
    assert_eq!(finished(test).await.unwrap(), Tested::Delivered);
    pass_slowly(3).await;
    assert_eq!(refused.server.count(), 3);
    assert_eq!(refused.fixture.waiting(), 0);
}

#[tokio::test]
async fn a_new_message_of_a_refused_channel_is_tried_once_after_30_minutes() {
    let (refused, _frozen) = Refused::once(400).await;
    pass(120).await;
    let other = refused.fixture.check("two");
    refused
        .fixture
        .delivery(&refused.channel, other, refused.fixture.now());
    settle(30).await;
    next_after(&refused.server, 1680).await;
    refused.wait_two_hours().await;
    assert_eq!(refused.server.count(), 2);
    assert_eq!(refused.fixture.waiting(), 2);
}

#[tokio::test]
async fn an_accepted_message_of_the_channel_sends_the_refused_ones() {
    let (refused, _frozen) = Refused::once(400).await;
    pass(120).await;
    refused.accept_from_now_on();
    let other = refused.fixture.check("two");
    refused
        .fixture
        .delivery(&refused.channel, other, refused.fixture.now());
    settle(30).await;
    next_after(&refused.server, 1680).await;
    pass_slowly(3).await;
    assert_eq!(refused.server.count(), 3);
    assert_eq!(refused.fixture.waiting(), 0);
}

#[tokio::test]
async fn a_newer_message_never_passes_a_refused_one_of_the_same_check() {
    let (refused, _frozen) = Refused::once(400).await;
    let fixture = &refused.fixture;
    let newer = fixture.delivery(&refused.channel, refused.check, fixture.now());
    fixture.replace_event(newer, RECOVERED);
    refused.wait_two_hours().await;
    assert_eq!(refused.server.count(), 1);
    refused.accept_from_now_on();
    fixture.retry_now(Service::Pushover);
    pass(1).await;
    pass(1).await;
    assert_eq!(refused.server.count(), 2);
    next_after(&refused.server, 58).await;
    let texts: Vec<String> = refused
        .server
        .requests()
        .iter()
        .filter_map(|request| request.form("message"))
        .collect();
    assert!(texts[1].starts_with("Failed"), "{texts:?}");
    assert!(texts[2].starts_with("Back to normal"), "{texts:?}");
}

#[tokio::test]
async fn a_refused_row_with_a_new_event_is_tried_again() {
    let (refused, _frozen) = Refused::once(400).await;
    pass(120).await;
    refused.fixture.replace_event(refused.row, RECOVERED);
    settle(30).await;
    next_after(&refused.server, 1680).await;
    assert_eq!(refused.fixture.waiting(), 1);
}

#[tokio::test]
async fn a_refusal_of_the_old_content_does_not_mark_the_new_one() {
    let server = Server::start(|_| Reply::status(400).after(5)).await;
    let fixture = Fixture::with_pushover(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Pushover, "user");
    let row = fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Pushover);
    settle(50).await;
    pass_slowly(2).await;
    fixture.replace_event(row, RECOVERED);
    pass_slowly(6).await;
    assert_eq!(server.count(), 1);
    next_after(&server, 1797).await;
}

#[tokio::test]
async fn a_message_signs_in_the_way_the_settings_say() {
    let cases = [
        ("ntfy_token = 'tk_secret'", Some("Bearer tk_secret")),
        (
            "ntfy_token = NULL, ntfy_user = 'alice', ntfy_password = 's3cret'",
            Some("Basic YWxpY2U6czNjcmV0"),
        ),
        ("ntfy_token = NULL", None),
    ];
    for (columns, header) in cases {
        let server = Server::start(|_| Reply::ok()).await;
        let fixture = Fixture::with_ntfy(&server);
        execute(&fixture.db, &format!("UPDATE settings SET {columns}"), []);
        let channel = fixture.channel(Service::Ntfy, "phone");
        assert_eq!(fixture.test(&channel).await.unwrap(), Tested::Delivered);
        let request = server.requests().remove(0);
        assert_eq!(request.header("authorization"), header, "{columns}");
    }
}

#[tokio::test]
async fn saving_the_settings_ends_a_wait_and_uses_only_the_new_server_and_token() {
    let old = Server::start(|_| Reply::status(500)).await;
    let new = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&old);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    execute(
        &fixture.db,
        "UPDATE settings SET ntfy_url = ?1, ntfy_token = NULL",
        [&new.url],
    );
    fixture.retry_now(Service::Ntfy);
    pass_slowly(6).await;
    assert_eq!(old.count(), 1);
    assert_eq!(new.count(), 1);
    assert_eq!(new.requests()[0].header("authorization"), None);
    assert_eq!(fixture.waiting(), 0);
}

#[tokio::test]
async fn saving_the_settings_does_not_repeat_a_message_within_5_seconds_of_a_server_error() {
    for service in [Service::Ntfy, Service::Pushover] {
        let server = Server::start(|_| Reply::status(500)).await;
        let fixture = match service {
            Service::Ntfy => Fixture::with_ntfy(&server),
            Service::Pushover => Fixture::with_pushover(&server),
        };
        let _frozen = freeze();
        let channel = fixture.channel(service, "phone");
        fixture.delivery(&channel, fixture.check("backup"), fixture.now());
        fixture.run(service);
        settle(50).await;
        fixture.retry_now(service);
        pass_slowly(4).await;
        assert_eq!(server.count(), 1, "{service:?}");
        pass_slowly(2).await;
        assert_eq!(server.count(), 2, "{service:?}");
    }
}

#[tokio::test]
async fn a_refusal_is_not_stored_without_its_reason() {
    let server = Server::start(|_| Reply::status(400)).await;
    let fixture = Fixture::with_pushover(&server);
    let channel = fixture.channel(Service::Pushover, "user");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE UPDATE OF problem ON channels \
             BEGIN SELECT RAISE(ABORT, 'broken'); END",
        )
        .unwrap();
    fixture.run(Service::Pushover);
    until("the message is sent", || server.count() == 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let refused: i64 = fixture
        .db
        .lock()
        .unwrap()
        .query_row("SELECT sum(refused) FROM deliveries", [], |row| row.get(0))
        .unwrap();
    assert_eq!(refused, 0);
}

#[tokio::test]
async fn a_successful_test_ends_a_wait() {
    let status = Arc::new(AtomicU16::new(500));
    let server = answering(status.clone()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass(2).await;
    status.store(200, Ordering::Relaxed);
    let notifier = fixture.notifier.clone();
    let test = tokio::spawn(async move { notifier.test(channel).await });
    assert_eq!(finished(test).await.unwrap(), Tested::Delivered);
    pass(1).await;
    pass(1).await;
    assert_eq!(server.count(), 3);
    assert_eq!(fixture.waiting(), 0);
}

#[tokio::test]
async fn a_clock_jump_does_not_make_a_waiting_message_old() {
    for jump in [2 * DAY, -2 * DAY] {
        let status = Arc::new(AtomicU16::new(500));
        let server = answering(status.clone()).await;
        let fixture = Fixture::with_ntfy(&server);
        let _frozen = freeze();
        let channel = fixture.channel(Service::Ntfy, "phone");
        fixture.delivery(&channel, fixture.check("backup"), fixture.now());
        fixture.run(Service::Ntfy);
        settle(50).await;
        fixture.jumped.store(jump, Ordering::Relaxed);
        status.store(200, Ordering::Relaxed);
        fixture.retry_now(Service::Ntfy);
        pass_slowly(6).await;
        assert_eq!(server.count(), 2, "{jump}");
        let text = server.requests()[1].json("message");
        assert_eq!(text.as_deref(), Some("Failed"), "{jump}");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_so_the_token_goes_nowhere_else() {
    for status in [301, 302, 307, 308] {
        let elsewhere = Server::start(|_| Reply::ok()).await;
        let to = elsewhere.url.clone();
        let server = Server::start(move |_| Reply {
            location: Some(to.clone()),
            ..Reply::status(status)
        })
        .await;
        let fixture = Fixture::with_ntfy(&server);
        let channel = fixture.channel(Service::Ntfy, "phone");
        let tested = fixture.notifier.test(channel).await.unwrap();
        assert_eq!(tested, Tested::Failed(Problem::Status(status)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(server.count(), 1);
        assert_eq!(elsewhere.count(), 0, "{status}");
    }
}

fn untrusted_server() -> String {
    let certificate =
        include_bytes!("../../../hushd/src/dns/upstream/fixtures/unknown_ca_test_cert.der");
    let key = include_bytes!("../../../hushd/src/dns/upstream/fixtures/leaf_test_key.der");
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.to_vec())],
            PrivateKeyDer::try_from(key.to_vec()).unwrap(),
        )
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut connection = ServerConnection::new(Arc::new(config)).unwrap();
        let _ = connection.complete_io(&mut stream);
    });
    url
}

#[tokio::test]
async fn a_certificate_that_cannot_be_trusted_is_named() {
    let fixture = Fixture::new();
    execute(
        &fixture.db,
        "UPDATE settings SET ntfy_url = ?1",
        [untrusted_server()],
    );
    let channel = fixture.channel(Service::Ntfy, "phone");
    let tested = fixture.notifier.test(channel).await.unwrap();
    assert_eq!(tested, Tested::Failed(Problem::Certificate));
}

#[tokio::test]
async fn a_channel_can_be_tested_once_in_10_seconds() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    let test = |channel: Channel| {
        let notifier = fixture.notifier.clone();
        tokio::spawn(async move { notifier.test(channel).await.unwrap() })
    };
    let first = test(channel.clone());
    assert_eq!(finished(first).await, Tested::Delivered);
    pass(5).await;
    let second = test(channel.clone());
    assert_eq!(finished(second).await, Tested::TooSoon);
    pass(6).await;
    let third = test(channel);
    assert_eq!(finished(third).await, Tested::Delivered);
    assert_eq!(server.count(), 2);
}

#[tokio::test]
async fn a_test_waits_for_its_turn_in_the_pace_of_the_service() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channels = [
        fixture.channel(Service::Ntfy, "first"),
        fixture.channel_of(2, "second"),
    ];
    for channel in channels {
        let notifier = fixture.notifier.clone();
        tokio::spawn(async move { notifier.test(channel).await });
    }
    settle(50).await;
    assert_eq!(server.count(), 1);
    pass(1).await;
    pass(1).await;
    assert_eq!(server.count(), 2);
}

#[tokio::test]
async fn a_service_that_is_not_set_up_cannot_be_tested() {
    for service in [Service::Ntfy, Service::Pushover] {
        let fixture = Fixture::new();
        let channel = fixture.channel(service, "phone");
        let tested = fixture.notifier.test(channel).await.unwrap();
        assert_eq!(tested, Tested::NotSetUp, "{service:?}");
    }
}

#[tokio::test]
async fn a_disabled_owner_gets_nothing_and_the_row_goes() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    execute(&fixture.db, "UPDATE users SET disabled_at = 1", []);
    fixture.run(Service::Ntfy);
    until("the row is deleted", || fixture.waiting() == 0).await;
    assert_eq!(server.count(), 0);
}

#[tokio::test]
async fn a_message_is_given_up_24_hours_after_it_happened() {
    let fixture = Fixture::new();
    let old = fixture.channel(Service::Ntfy, "old");
    let young = fixture.channel(Service::Ntfy, "young");
    fixture.delivery(&old, fixture.check("one"), NOW - DAY - 1);
    let kept = fixture.delivery(&young, fixture.check("two"), NOW - DAY + 60);
    fixture.run_watch();
    until("the old row is given up", || {
        fixture.problem(&old) == Some(GAVE_UP)
    })
    .await;
    assert_eq!(fixture.waiting(), 1);
    let left: i64 = fixture
        .db
        .lock()
        .unwrap()
        .query_row("SELECT id FROM deliveries", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, kept);
    assert_eq!(fixture.problem(&young), None);
}

#[tokio::test]
async fn a_sender_stops_when_told() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let sender = fixture.run(Service::Ntfy);
    settle(20).await;
    fixture.stop.send_replace(true);
    settle(50).await;
    assert!(sender.is_finished());
}

#[tokio::test]
async fn a_user_can_test_only_one_channel_in_10_seconds() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let first = fixture.channel(Service::Ntfy, "first");
    let second = fixture.channel(Service::Ntfy, "second");
    let other = fixture.channel_of(2, "other");
    assert_eq!(finished(fixture.test(&first)).await, Tested::Delivered);
    pass(2).await;
    assert_eq!(finished(fixture.test(&second)).await, Tested::TooSoon);
    assert_eq!(finished(fixture.test(&other)).await, Tested::Delivered);
    assert_eq!(server.count(), 2);
}

#[tokio::test]
async fn a_ready_alert_goes_before_a_test() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let tested = fixture.channel_of(2, "tested");
    for topic in ["first", "second"] {
        let channel = fixture.channel(Service::Ntfy, topic);
        fixture.delivery(&channel, fixture.check(topic), fixture.now());
    }
    fixture.run(Service::Ntfy);
    settle(50).await;
    fixture.test(&tested);
    settle(20).await;
    pass_slowly(4).await;
    assert_eq!(topics(&server), ["first", "second", "tested"]);
}

#[tokio::test]
async fn a_test_that_cannot_go_within_5_seconds_answers_too_soon() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let tested = fixture.channel_of(2, "tested");
    let channel = fixture.channel(Service::Ntfy, "phone");
    for number in 0..12 {
        let check = fixture.check(&format!("check {number}"));
        fixture.delivery(&channel, check, fixture.now());
    }
    fixture.run(Service::Ntfy);
    settle(50).await;
    let test = fixture.test(&tested);
    settle(20).await;
    pass_slowly(14).await;
    assert_eq!(test.await.unwrap(), Tested::TooSoon);
    assert_eq!(topics(&server), ["phone"; 12]);
}

#[tokio::test]
async fn a_test_whose_caller_has_gone_keeps_no_place() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let first = fixture.channel(Service::Ntfy, "first");
    let abandoned = fixture.channel_of(2, "abandoned");
    assert_eq!(finished(fixture.test(&first)).await, Tested::Delivered);
    let test = fixture.test(&abandoned);
    settle(30).await;
    test.abort();
    fixture.delivery(&first, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(30).await;
    pass(1).await;
    assert_eq!(topics(&server), ["first", "first"]);
}

#[tokio::test]
async fn a_test_sends_nothing_when_its_channel_or_owner_is_gone_after_the_wait() {
    for change in [
        "DELETE FROM channels WHERE target = 'second'",
        "UPDATE users SET disabled_at = 1 WHERE id = 2",
    ] {
        let server = Server::start(|_| Reply::ok()).await;
        let fixture = Fixture::with_ntfy(&server);
        let _frozen = freeze();
        let first = fixture.channel(Service::Ntfy, "first");
        let second = fixture.channel_of(2, "second");
        assert_eq!(finished(fixture.test(&first)).await, Tested::Delivered);
        let test = fixture.test(&second);
        settle(30).await;
        execute(&fixture.db, change, []);
        pass(1).await;
        assert_eq!(finished(test).await, Tested::NotSetUp, "{change}");
        assert_eq!(server.count(), 1, "{change}");
    }
}

#[tokio::test]
async fn users_take_turns() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let other = fixture.channel_of(2, "victim");
    let flood = fixture.channel(Service::Ntfy, "flood");
    for name in ["one", "two", "three"] {
        fixture.delivery(&flood, fixture.check(name), fixture.now());
    }
    fixture.delivery(&other, fixture.check_of(2, "four"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass_slowly(5).await;
    assert_eq!(topics(&server), ["flood", "victim", "flood", "flood"]);
}

#[tokio::test]
async fn a_restart_does_not_send_a_refused_message_again() {
    let (refused, _frozen) = Refused::once(400).await;
    refused.accept_from_now_on();
    let url = format!("{}/1/messages.json", refused.server.url);
    let mut restarted = refused.fixture.restarted();
    restarted.notifier = restarted.notifier.with_pushover_url(&url);
    restarted.run(Service::Pushover);
    settle(50).await;
    pass(120).await;
    assert_eq!(refused.server.count(), 1);
    restarted.retry_now(Service::Pushover);
    pass(1).await;
    pass(1).await;
    assert_eq!(refused.server.count(), 2);
}

fn restarted_after(refused: &Refused) -> Fixture {
    let url = format!("{}/1/messages.json", refused.server.url);
    let mut restarted = refused.fixture.restarted();
    restarted.notifier = restarted.notifier.with_pushover_url(&url);
    restarted
}

async fn ten_hours() {
    for _ in 0..20 {
        pass(1800).await;
    }
}

#[tokio::test]
async fn a_server_error_after_a_refusal_does_not_hide_it_from_a_restart() {
    let (refused, _frozen) = Refused::once(400).await;
    pass(120).await;
    refused.status.store(500, Ordering::Relaxed);
    let other = refused.fixture.check("two");
    refused
        .fixture
        .delivery(&refused.channel, other, refused.fixture.now());
    settle(30).await;
    next_after(&refused.server, 1680).await;
    let restarted = restarted_after(&refused);
    restarted.run(Service::Pushover);
    settle(50).await;
    pass(1).await;
    let titles: Vec<String> = refused
        .server
        .requests()
        .iter()
        .filter_map(|request| request.form("title"))
        .collect();
    let sent = titles.iter().filter(|title| title.contains("backup"));
    assert_eq!(sent.count(), 1, "{titles:?}");
}

#[tokio::test]
async fn giving_up_on_another_message_does_not_hide_a_refusal_from_a_restart() {
    let (refused, _frozen) = Refused::once(400).await;
    execute(
        &refused.fixture.db,
        "UPDATE channels SET problem = ?1",
        [GAVE_UP],
    );
    let restarted = restarted_after(&refused);
    restarted.run(Service::Pushover);
    settle(50).await;
    ten_hours().await;
    assert_eq!(refused.server.count(), 1);
}

#[tokio::test]
async fn settings_saved_right_before_a_restart_still_send_the_refused_message() {
    let (refused, _frozen) = Refused::once(400).await;
    refused.accept_from_now_on();
    refused.fixture.stop.send_replace(true);
    settle(20).await;
    refused.fixture.retry_now(Service::Pushover);
    let restarted = restarted_after(&refused);
    restarted.run(Service::Pushover);
    settle(50).await;
    pass(1).await;
    assert_eq!(refused.server.count(), 2);
    assert_eq!(refused.fixture.waiting(), 0);
}

#[tokio::test]
async fn a_row_never_tried_is_sent_after_a_restart() {
    let (refused, _frozen) = Refused::once(400).await;
    pass(120).await;
    refused.accept_from_now_on();
    let other = refused.fixture.check("two");
    refused
        .fixture
        .delivery(&refused.channel, other, refused.fixture.now());
    settle(30).await;
    let restarted = restarted_after(&refused);
    restarted.run(Service::Pushover);
    settle(50).await;
    assert_eq!(refused.server.count(), 1, "the channel still rests");
    ten_hours().await;
    assert_eq!(refused.server.count(), 3);
    assert_eq!(refused.fixture.waiting(), 0);
}

#[tokio::test]
async fn a_refused_row_is_not_loaded_for_a_step() {
    let (refused, _frozen) = Refused::once(400).await;
    let conn = refused.fixture.db.lock().unwrap();
    let loaded = crate::store::deliveries::waiting(&conn, Service::Pushover).unwrap();
    assert_eq!(loaded, []);
}

#[tokio::test]
async fn the_minute_between_two_messages_holds_over_a_restart() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    let check = fixture.check("backup");
    execute(
        &fixture.db,
        "INSERT INTO check_channels (check_id, channel_id) VALUES (?1, ?2)",
        [check, channel.id],
    );
    fixture.delivery(&channel, check, fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    pass(2).await;
    let restarted = fixture.restarted();
    restarted.delivery(&channel, check, restarted.now());
    restarted.run(Service::Ntfy);
    settle(50).await;
    next_after(&server, 59).await;
}

#[tokio::test]
async fn an_answer_to_a_request_from_before_the_settings_were_saved_holds_nothing_back() {
    let server = Server::start(|_| Reply::status(500).after(5)).await;
    let fixture = Fixture::with_ntfy(&server);
    let _frozen = freeze();
    let channel = fixture.channel(Service::Ntfy, "phone");
    fixture.delivery(&channel, fixture.check("backup"), fixture.now());
    fixture.run(Service::Ntfy);
    settle(50).await;
    fixture.retry_now(Service::Ntfy);
    pass_slowly(8).await;
    assert_eq!(server.count(), 2);
}

#[tokio::test]
async fn the_watch_wakes_the_senders_after_it_queued_a_message() {
    let server = Server::start(|_| Reply::ok()).await;
    let fixture = Fixture::with_ntfy(&server);
    let channel = fixture.channel(Service::Ntfy, "phone");
    let check = fixture.check("backup");
    execute(
        &fixture.db,
        "INSERT INTO check_channels (check_id, channel_id) VALUES (?1, ?2)",
        [check, channel.id],
    );
    execute(
        &fixture.db,
        "UPDATE checks SET last_at = ?1, ended_at = ?1, deadline_at = ?1",
        [NOW - 1],
    );
    fixture.run(Service::Ntfy);
    tokio::time::sleep(Duration::from_millis(100)).await;
    fixture.run_watch();
    until("the message is sent", || server.count() == 1).await;
}

#[test]
fn the_planner_forgets_what_no_longer_matters() {
    let row = Waiting {
        id: 1,
        channel_id: 2,
        check_id: 3,
        user_id: 4,
    };
    let mut planner = Planner::default();
    let start = Instant::now();
    assert_eq!(
        planner.next(std::slice::from_ref(&row), start),
        Step::Send(row.clone())
    );
    planner.delivered(&row, start);
    assert_eq!(planner.kept(), (1, 1, 1));
    planner.next(&[], start + Duration::from_secs(61));
    assert_eq!(planner.kept(), (0, 0, 0));
}
