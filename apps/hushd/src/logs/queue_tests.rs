use super::{CAPACITY, Message, queue};
use crate::store::support_tests::from_ip;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[test]
fn a_full_queue_drops_entries_without_blocking() {
    let (log, receiver) = queue(3);
    let started = Instant::now();
    for _ in 0..1_000 {
        log.push(from_ip("10.0.0.9", "a.example"));
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(receiver.try_iter().count(), 3);
}

#[test]
fn the_queue_holds_20000_entries() {
    assert_eq!(CAPACITY, 20_000);
    let (log, receiver) = queue(CAPACITY);
    for _ in 0..CAPACITY + 1 {
        log.push(from_ip("10.0.0.9", "a.example"));
    }
    assert_eq!(receiver.try_iter().count(), 20_000);
}

#[test]
fn stop_arrives_after_the_entries_before_it() {
    let (log, receiver) = queue(10);
    log.push(from_ip("10.0.0.9", "a.example"));
    log.stop();
    assert!(matches!(receiver.recv(), Ok(Message::Entry(_))));
    assert!(matches!(receiver.recv(), Ok(Message::Stop)));
}

async fn flush_time(log: &super::LogQueue) -> Duration {
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(5), log.flush())
        .await
        .expect("flush did not end");
    started.elapsed()
}

#[tokio::test]
async fn flush_gives_up_after_a_second_without_a_writer() {
    let (log, _receiver) = queue(10);
    let waited = flush_time(&log).await;
    assert!(waited < Duration::from_millis(2_500), "{waited:?}");
}

#[tokio::test]
async fn flush_gives_up_after_a_second_when_the_queue_is_full() {
    let (log, _receiver) = queue(1);
    log.push(from_ip("10.0.0.9", "a.example"));
    let waited = flush_time(&log).await;
    assert!(waited < Duration::from_millis(2_500), "{waited:?}");
}

#[test]
fn drops_are_counted_and_reported_at_most_once_a_minute() {
    let (log, _receiver) = queue(1);
    for _ in 0..101 {
        log.push(from_ip("10.0.0.9", "a.example"));
    }
    assert_eq!(log.drops.count.load(Ordering::Relaxed), 99);
}
