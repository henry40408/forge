use super::writer::{self, BATCH, KEEP_SECONDS, MAX_ROWS};
use super::{CAPACITY, Entry, LogQueue, queue};
use crate::state::lock_db;
use crate::store::support_tests::{NOW, count, from_ip, open};
use rusqlite::Connection;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

fn clock() -> i64 {
    NOW
}

fn start(capacity: usize) -> (Arc<Mutex<Connection>>, LogQueue, JoinHandle<()>) {
    let db = Arc::new(Mutex::new(open()));
    let (log, receiver) = queue(capacity);
    let writer = writer::spawn(Arc::clone(&db), receiver, clock);
    (db, log, writer)
}

fn entry() -> Entry {
    from_ip("10.0.0.9", "a.example")
}

fn rows(db: &Mutex<Connection>) -> i64 {
    count(&lock_db(db), "logs")
}

fn wait_until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < limit {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    done()
}

fn join(writer: JoinHandle<()>) {
    assert!(wait_until(Duration::from_secs(10), || writer.is_finished()));
    writer.join().unwrap();
}

#[test]
fn the_limits_are_those_of_the_design() {
    assert_eq!(BATCH, 5_000);
    assert_eq!(MAX_ROWS, 1_000_000);
    assert_eq!(KEEP_SECONDS, 604_800);
}

#[tokio::test]
async fn entries_wait_for_a_batch_and_flush_writes_them() {
    let (db, log, _writer) = start(CAPACITY);
    for _ in 0..10 {
        log.push(entry());
    }
    thread::sleep(Duration::from_millis(500));
    assert_eq!(rows(&db), 0);
    log.flush().await;
    assert_eq!(rows(&db), 10);
}

#[test]
fn a_full_batch_is_written_without_being_asked() {
    let (db, log, _writer) = start(CAPACITY);
    for _ in 0..BATCH {
        log.push(entry());
    }
    assert!(wait_until(Duration::from_secs(10), || rows(&db) == 5_000));
}

#[test]
fn stop_writes_what_waits_and_ends_the_writer() {
    let (db, log, writer) = start(CAPACITY);
    for _ in 0..7_000 {
        log.push(entry());
    }
    log.stop();
    join(writer);
    assert_eq!(rows(&db), 7_000);
}

#[test]
fn a_busy_database_drops_entries_and_never_delays_a_push() {
    let (db, log, writer) = start(100);
    let guard = lock_db(&db);
    let started = Instant::now();
    for _ in 0..20_000 {
        log.push(entry());
    }
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(guard);
    thread::sleep(Duration::from_millis(500));
    log.stop();
    join(writer);
    let written = rows(&db);
    assert!(written > 0 && written < 20_000, "{written}");
}

#[tokio::test]
async fn flush_waits_at_most_a_second_for_a_busy_database() {
    let (db, log, _writer) = start(CAPACITY);
    log.push(entry());
    let holder = Arc::clone(&db);
    let (locked, is_locked) = std::sync::mpsc::channel();
    let held = thread::spawn(move || {
        let _guard = lock_db(&holder);
        locked.send(()).unwrap();
        thread::sleep(Duration::from_secs(4));
    });
    is_locked.recv().unwrap();
    let started = Instant::now();
    log.flush().await;
    assert!(started.elapsed() < Duration::from_millis(2_500));
    held.join().unwrap();
}

#[tokio::test]
async fn a_batch_keeps_at_most_a_million_rows() {
    let (db, log, _writer) = start(CAPACITY);
    lock_db(&db)
        .execute_batch(
            "INSERT INTO log_names VALUES (1, 'old.example');
             INSERT INTO logs (id, at, ip, name_id, result) VALUES (1, 1800000000, '10.0.0.9', 1, 0), (2, 1800000000, '10.0.0.9', 1, 0), (1000000, 1800000000, '10.0.0.9', 1, 0);",
        )
        .unwrap();
    log.push(entry());
    log.flush().await;
    let ids: Vec<i64> = lock_db(&db)
        .prepare("SELECT id FROM logs ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(ids, [2, 1_000_000, 1_000_001]);
}

fn start_with_expired_rows(
    rows: u32,
    step_cost: u32,
    queued: usize,
) -> (Arc<Mutex<Connection>>, LogQueue, JoinHandle<()>) {
    let conn = open();
    conn.execute_batch(&format!(
        "INSERT INTO log_names VALUES (1, 'old.example');
         WITH RECURSIVE n(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM n WHERE id < {rows})
         INSERT INTO logs (id, at, ip, name_id, result) SELECT id, 1, '10.0.0.9', 1, 0 FROM n;
         CREATE TEMP TRIGGER slow_step AFTER DELETE ON logs WHEN old.id % 1000 = 0 BEGIN
             SELECT count(*) FROM (WITH RECURSIVE n(i) AS
                 (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {step_cost}) SELECT i FROM n);
         END;"
    ))
    .unwrap();
    let db = Arc::new(Mutex::new(conn));
    let (log, receiver) = queue(queued.max(CAPACITY));
    for _ in 0..queued {
        log.push(entry());
    }
    let writer = writer::spawn(Arc::clone(&db), receiver, clock);
    (db, log, writer)
}

fn number(db: &Mutex<Connection>, sql: &str) -> i64 {
    lock_db(db).query_row(sql, [], |row| row.get(0)).unwrap()
}

fn expired(db: &Mutex<Connection>) -> i64 {
    number(db, "SELECT count(*) FROM logs WHERE at = 1")
}

#[test]
fn others_get_the_database_between_the_steps_of_a_clean_up() {
    let (db, log, writer) = start_with_expired_rows(100_000, 500_000, 1);
    thread::sleep(Duration::from_millis(100));
    let mut left = expired(&db);
    assert!(left < 100_000);
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(10));
        let now_left = expired(&db);
        assert!(left - now_left <= 5_000, "{left} -> {now_left}");
        left = now_left;
    }
    assert!(left > 0);
    log.stop();
    join(writer);
}

#[test]
fn stop_does_not_wait_for_a_clean_up() {
    let (db, log, writer) = start_with_expired_rows(100_000, 500_000, 0);
    thread::sleep(Duration::from_millis(100));
    for _ in 0..1_000 {
        log.push(entry());
    }
    let started = Instant::now();
    log.stop();
    join(writer);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    let written = number(&db, "SELECT count(*) FROM logs WHERE at > 1");
    assert_eq!(written, 1_000);
}

fn wait_while_blocking_writes(db: &Mutex<Connection>, done: impl Fn(&Connection) -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        let conn = lock_db(db);
        if done(&conn) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
        drop(conn);
        thread::sleep(Duration::from_millis(1));
    }
    false
}

#[test]
fn a_clean_up_makes_progress_while_the_queue_is_never_quiet() {
    let (db, log, writer) = start_with_expired_rows(1_000, 1, 400_000);
    let cleaned = "SELECT count(*) = 0 FROM logs WHERE at = 1";
    assert!(wait_while_blocking_writes(&db, |conn| conn
        .query_row(cleaned, [], |row| row.get(0))
        .unwrap()));
    let written = number(&db, "SELECT count(*) FROM logs WHERE at > 1");
    assert!(written < 400_000, "cleaned only after the queue was empty");
    log.stop();
    join(writer);
}

#[test]
fn stop_also_writes_what_arrives_after_it() {
    let (db, log, writer) = start(CAPACITY);
    let guard = lock_db(&db);
    for _ in 0..BATCH {
        log.push(entry());
    }
    log.stop();
    for _ in 0..3 {
        log.push(entry());
    }
    drop(guard);
    join(writer);
    assert_eq!(rows(&db), 5_003);
}
