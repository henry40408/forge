use super::cron::{self, Cron};
use super::schedule::{EARLY, Schedule};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const MIDNIGHT: i64 = 1_799_971_200;
const THREE: i64 = MIDNIGHT + 3 * HOUR;

fn cron_schedule(expression: &str) -> Schedule {
    Schedule::Cron {
        cron: Cron::parse(expression).unwrap(),
        zone: cron::zone("UTC").unwrap(),
    }
}

fn daily() -> Schedule {
    cron_schedule("0 3 * * *")
}

#[test]
fn an_interval_counts_from_the_moment_given() {
    let every = Schedule::Every(HOUR);
    assert_eq!(every.next(1000), Some(1000 + HOUR));
    assert_eq!(every.next_after_run(None, 5000), Some(5000 + HOUR));
    assert_eq!(every.next_after_run(Some(100), 5000), Some(5000 + HOUR));
}

#[test]
fn the_next_cron_moment_is_the_first_one_later() {
    assert_eq!(daily().next(THREE - 31), Some(THREE));
    assert_eq!(daily().next(THREE - 1), Some(THREE));
    assert_eq!(daily().next(THREE), Some(THREE + DAY));
}

#[test]
fn a_run_without_a_start_may_end_30_seconds_early() {
    assert_eq!(EARLY, 30);
    assert_eq!(daily().next_after_run(None, THREE - 1), Some(THREE + DAY));
    assert_eq!(daily().next_after_run(None, THREE - 30), Some(THREE + DAY));
    assert_eq!(daily().next_after_run(None, THREE - 31), Some(THREE));
}

#[test]
fn a_long_run_that_ends_just_before_the_next_moment_does_not_count_for_it() {
    let next = daily().next_after_run(Some(THREE - HOUR), THREE - 1);
    assert_eq!(next, Some(THREE));
}

#[test]
fn a_quick_run_that_starts_and_ends_early_counts_for_the_coming_moment() {
    let next = daily().next_after_run(Some(THREE - 20), THREE - 10);
    assert_eq!(next, Some(THREE + DAY));
}

#[test]
fn the_preview_gives_three_moments_from_the_last_end() {
    let every = Schedule::Every(HOUR);
    let ended = 10_000;
    assert_eq!(
        every.preview(Some(ended), ended + 5),
        [ended + HOUR, ended + 2 * HOUR, ended + 3 * HOUR]
    );
    assert_eq!(
        daily().preview(Some(THREE - 1), THREE - 1),
        [THREE + DAY, THREE + 2 * DAY, THREE + 3 * DAY]
    );
}

#[test]
fn the_preview_counts_from_now_without_an_end_or_when_its_moment_has_passed() {
    let coming = [THREE, THREE + DAY, THREE + 2 * DAY];
    assert_eq!(daily().preview(None, MIDNIGHT), coming);
    assert_eq!(daily().preview(Some(MIDNIGHT - 10 * DAY), MIDNIGHT), coming);
}

#[test]
fn a_schedule_without_a_coming_moment_previews_nothing() {
    let never = cron_schedule("0 0 30 2 *");
    assert_eq!(never.next(1_988_150_400), None);
    assert!(never.preview(None, 1_988_150_400).is_empty());
}
