use super::Health;
use super::fake_tests::millis;
use super::status::Status;
use std::time::Duration;

fn answered(times: impl IntoIterator<Item = u64>) -> Status {
    let status = Status::new();
    for time in times {
        status.answered(millis(time));
    }
    status
}

#[test]
fn there_is_no_latency_without_a_reply() {
    let status = Status::new();
    status.probe_replied();
    assert_eq!(status.latency(), None);
}

#[test]
fn the_latency_is_the_middle_of_an_odd_count() {
    assert_eq!(answered([90, 10, 20]).latency(), Some(millis(20)));
}

#[test]
fn the_latency_is_the_mean_of_the_two_middle_times_of_an_even_count() {
    assert_eq!(answered([90, 10]).latency(), Some(millis(50)));
    assert_eq!(answered([90, 10, 40, 20]).latency(), Some(millis(30)));
}

#[test]
fn only_the_last_100_times_count() {
    let status = answered(1..=101);
    assert_eq!(status.latency(), Some(Duration::from_micros(51_500)));
}

#[test]
fn an_answer_marks_the_upstream_up() {
    let status = Status::new();
    status.down();
    status.answered(millis(10));
    assert_eq!(status.health(), Health::Up);
}

#[test]
fn a_change_of_health_keeps_the_times() {
    let status = answered([10]);
    status.down();
    assert_eq!(status.latency(), Some(millis(10)));
    status.probe_replied();
    assert_eq!(status.latency(), Some(millis(10)));
}
