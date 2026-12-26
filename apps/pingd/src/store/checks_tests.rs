use super::channels::{self, Service};
use super::checks::{self, MAX_PER_PROJECT, Reported, Signal};
use super::support_tests::*;
use super::{Saved, deliveries, reports};
use crate::checks::events::{self, ReportKind};
use crate::checks::status::Status;
use crate::checks::{Event, Times};
use uuid::Uuid;

const TWO_DAYS: i64 = 172_800;

fn one() -> (Home, i64) {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    (home, check)
}

fn uuid_of(home: &Home, check: i64) -> Uuid {
    checks::find(&home.conn, home.user, check)
        .unwrap()
        .unwrap()
        .uuid
}

fn events_waiting(home: &Home) -> Vec<Event> {
    waiting_events(&home.conn, Service::Ntfy)
        .iter()
        .map(|row| row.1)
        .collect()
}

fn resume(home: &mut Home, check: i64, now: i64) {
    let resumed = checks::change(&mut home.conn, check, |s| events::resume(s, now), now);
    assert!(resumed.unwrap());
}

fn send_all(home: &Home) {
    for (id, _, _) in waiting_events(&home.conn, Service::Ntfy) {
        deliveries::delete(&home.conn, id).unwrap();
    }
}

#[test]
fn a_pause_keeps_the_alert_when_one_channel_already_has_it() {
    let (mut home, check) = one();
    let first = add_channel(&mut home.conn, home.project, "first");
    add_channel(&mut home.conn, home.project, "second");
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    home.conn
        .execute("DELETE FROM deliveries WHERE channel_id = ?1", [first])
        .unwrap();
    pause(&mut home.conn, check, NOW + 1);
    assert!(times(&home.conn, check).alerted);
    assert_eq!(count(&home.conn, "deliveries"), 0);
}

#[test]
fn a_pause_forgets_the_alert_when_no_channel_has_it() {
    let (mut home, check) = one();
    add_channel(&mut home.conn, home.project, "first");
    add_channel(&mut home.conn, home.project, "second");
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    pause(&mut home.conn, check, NOW + 1);
    assert!(!times(&home.conn, check).alerted);
}

#[test]
fn a_pause_keeps_the_alert_when_only_its_recovery_and_a_new_trouble_wait() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    send_all(&home);
    done(&mut home.conn, check, NOW + 1);
    report(&mut home.conn, check, ReportKind::Fail, NOW + 2);
    pause(&mut home.conn, check, NOW + 3);
    assert!(times(&home.conn, check).alerted);
    resume(&mut home, check, NOW + 4);
    done(&mut home.conn, check, NOW + 5);
    assert_eq!(events_waiting(&home), [Event::Recovered]);
}

#[test]
fn a_new_check_has_its_plan_and_no_times() {
    let (home, check) = one();
    let found = checks::find(&home.conn, home.user, check).unwrap().unwrap();
    assert_eq!(
        (found.id, found.project_id, found.name.as_str()),
        (check, home.project, "backup")
    );
    assert_eq!(found.subject.plan, plan(EVERY));
    assert!(!found.subject.paused);
    assert_eq!(found.subject.times, Times::default());
}

#[test]
fn another_user_does_not_find_a_check() {
    let (home, check) = one();
    let other = add_user(&home.conn, "bob");
    assert_eq!(checks::find(&home.conn, other, check).unwrap(), None);
}

#[test]
fn every_check_has_its_own_random_address() {
    let (mut home, first) = one();
    let second = add_check(&mut home.conn, home.project, "photos");
    let (one, two) = (uuid_of(&home, first), uuid_of(&home, second));
    assert_ne!(one, two);
    assert_eq!(checks::id_of(&home.conn, one).unwrap(), Some(first));
    assert_eq!(checks::id_of(&home.conn, two).unwrap(), Some(second));
}

#[test]
fn a_renewed_address_replaces_the_old_one_at_once() {
    let (home, check) = one();
    let old = uuid_of(&home, check);
    checks::renew(&home.conn, check).unwrap();
    assert_ne!(uuid_of(&home, check), old);
    assert_eq!(checks::id_of(&home.conn, old).unwrap(), None);
    assert_eq!(
        checks::id_of(&home.conn, uuid_of(&home, check)).unwrap(),
        Some(check)
    );
}

#[test]
fn a_name_is_unique_per_project() {
    let (mut home, check) = one();
    let second = add_project(&mut home.conn, home.user, "Work");
    assert_eq!(
        checks::add(&mut home.conn, home.project, "backup", &plan(EVERY)).unwrap(),
        Saved::NameTaken
    );
    add_check(&mut home.conn, second, "backup");
    let other = add_check(&mut home.conn, home.project, "photos");
    let same = plan(EVERY);
    assert_eq!(
        checks::edit(&mut home.conn, other, ("backup", &same), NOW).unwrap(),
        Saved::NameTaken
    );
    assert_eq!(
        checks::edit(&mut home.conn, check, ("backup", &same), NOW).unwrap(),
        Saved::Id(check)
    );
    assert_eq!(
        checks::edit(&mut home.conn, other + 100, ("x", &same), NOW).unwrap(),
        Saved::Gone
    );
}

#[test]
fn a_project_can_have_100_checks() {
    let mut home = home();
    assert_eq!(MAX_PER_PROJECT, 100);
    let ids: Vec<i64> = (0..100)
        .map(|number| add_check(&mut home.conn, home.project, &format!("c{number}")))
        .collect();
    assert_eq!(
        checks::add(&mut home.conn, home.project, "one more", &plan(EVERY)).unwrap(),
        Saved::TooMany
    );
    checks::delete(&home.conn, ids[99]).unwrap();
    let again = add_check(&mut home.conn, home.project, "one more");
    assert!(again > ids[99]);
}

#[test]
fn bad_checks_are_listed_first_then_by_name() {
    let mut home = home();
    let far = 4_000_000_000;
    let [beta, zulu, alpha, mike] =
        ["beta", "zulu", "alpha", "mike"].map(|name| add_check(&mut home.conn, home.project, name));
    done(&mut home.conn, beta, far);
    done(&mut home.conn, alpha, far);
    report(&mut home.conn, zulu, ReportKind::Fail, far);
    done(&mut home.conn, mike, 1_000);
    checks::tick(&mut home.conn, 100_000, 10).unwrap();
    let names: Vec<String> = checks::list(&home.conn, home.project, NOW)
        .unwrap()
        .into_iter()
        .map(|listed| listed.check.name)
        .collect();
    assert_eq!(names, ["mike", "zulu", "alpha", "beta"]);
}

#[test]
fn the_list_tells_which_checks_notify_nobody() {
    let (mut home, check) = one();
    assert!(checks::list(&home.conn, home.project, NOW).unwrap()[0].has_channel);
    channels::enable_only(&mut home.conn, check, &[]).unwrap();
    assert!(!checks::list(&home.conn, home.project, NOW).unwrap()[0].has_channel);
}

#[test]
fn a_done_report_is_stored_with_the_time_the_run_took() {
    let (mut home, check) = one();
    let start = report(&mut home.conn, check, ReportKind::Start, NOW);
    assert_eq!(start, Reported::Start);
    assert_eq!(count(&home.conn, "reports"), 0);
    let end = done(&mut home.conn, check, NOW + 30);
    let page = reports::page(&home.conn, check, None).unwrap();
    assert_eq!(page.reports.len(), 1);
    let stored = &page.reports[0];
    assert_eq!(
        (stored.id, stored.at, stored.failed, stored.took),
        (end, NOW + 30, false, Some(30))
    );
    let times = times(&home.conn, check);
    assert_eq!(times.due_at, Some(NOW + 30 + EVERY));
    assert_eq!(times.deadline_at, Some(NOW + 30 + EVERY + GRACE));
    assert_eq!(times.open_since, None);
}

#[test]
fn the_exit_code_of_a_report_is_stored_with_it() {
    let (mut home, check) = one();
    let signal = Signal {
        kind: ReportKind::Fail,
        exit_code: Some(23),
        body_follows: false,
    };
    checks::report(&mut home.conn, check, signal, NOW).unwrap();
    report(&mut home.conn, check, ReportKind::Fail, NOW + 1);
    let page = reports::page(&home.conn, check, None).unwrap();
    let codes: Vec<Option<u8>> = page.reports.iter().map(|report| report.exit_code).collect();
    assert_eq!(codes, [None, Some(23)]);
}

#[test]
fn a_failure_is_notified_once_and_the_recovery_once() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    report(&mut home.conn, check, ReportKind::Fail, NOW + 1);
    assert_eq!(events_waiting(&home), [Event::Failed]);
    done(&mut home.conn, check, NOW + 2);
    done(&mut home.conn, check, NOW + 3);
    assert_eq!(events_waiting(&home), [Event::Failed, Event::Recovered]);
    let page = reports::page(&home.conn, check, None).unwrap();
    let failed: Vec<bool> = page.reports.iter().map(|report| report.failed).collect();
    assert_eq!(failed, [false, false, true, true]);
}

#[test]
fn a_report_for_a_deleted_check_changes_nothing() {
    let (mut home, check) = one();
    checks::delete(&home.conn, check).unwrap();
    let signal = Signal {
        kind: ReportKind::Done,
        exit_code: None,
        body_follows: false,
    };
    let reported = checks::report(&mut home.conn, check, signal, NOW);
    assert_eq!(reported.unwrap(), None);
    assert!(!checks::pause(&mut home.conn, check, NOW).unwrap());
    let changed = checks::change(&mut home.conn, check, |s| events::resume(s, NOW), NOW);
    assert!(!changed.unwrap());
    assert_eq!(count(&home.conn, "reports"), 0);
}

#[test]
fn only_the_last_100_reports_of_a_check_are_kept() {
    let (mut home, check) = one();
    let other = add_check(&mut home.conn, home.project, "photos");
    done(&mut home.conn, other, NOW);
    for number in 0..105 {
        done(&mut home.conn, check, NOW + number);
    }
    assert_eq!(reports::KEEP, 100);
    let oldest: (i64, i64) = home
        .conn
        .query_row(
            "SELECT count(*), min(at) FROM reports WHERE check_id = ?1",
            [check],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(oldest, (100, NOW + 5));
    assert_eq!(count(&home.conn, "reports"), 101);
}

#[test]
fn pausing_deletes_the_waiting_messages_of_that_check_only() {
    let (mut home, check) = one();
    let other = add_check(&mut home.conn, home.project, "photos");
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    report(&mut home.conn, other, ReportKind::Fail, NOW);
    pause(&mut home.conn, check, NOW);
    let waiting = deliveries::waiting(&home.conn, Service::Ntfy).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].check_id, other);
    report(&mut home.conn, check, ReportKind::Fail, NOW + 1);
    assert_eq!(count(&home.conn, "deliveries"), 1);
}

#[test]
fn a_failure_that_pause_kept_from_being_sent_is_notified_again() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    pause(&mut home.conn, check, NOW + 1);
    assert!(!times(&home.conn, check).alerted);
    resume(&mut home, check, NOW + 2);
    assert_eq!(count(&home.conn, "deliveries"), 0);
    report(&mut home.conn, check, ReportKind::Fail, NOW + 3);
    assert_eq!(events_waiting(&home), [Event::Failed]);
}

#[test]
fn a_failure_that_was_sent_before_the_pause_is_not_notified_again() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    send_all(&home);
    pause(&mut home.conn, check, NOW + 1);
    assert!(times(&home.conn, check).alerted);
    resume(&mut home, check, NOW + 2);
    report(&mut home.conn, check, ReportKind::Fail, NOW + 3);
    assert_eq!(count(&home.conn, "deliveries"), 0);
}

#[test]
fn an_edit_of_the_name_only_changes_no_time() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    let before = times(&home.conn, check);
    checks::edit(
        &mut home.conn,
        check,
        ("nightly", &plan(EVERY)),
        DEADLINE * 2,
    )
    .unwrap();
    assert_eq!(times(&home.conn, check), before);
}

#[test]
fn an_edit_of_the_schedule_moves_the_deadline() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    checks::edit(&mut home.conn, check, ("backup", &plan(7_200)), NOW + 1).unwrap();
    assert_eq!(
        times(&home.conn, check).deadline_at,
        Some(NOW + 7_200 + GRACE)
    );
    let found = checks::find(&home.conn, home.user, check).unwrap().unwrap();
    assert_eq!(found.subject.plan, plan(7_200));
}

#[test]
fn the_next_deadline_is_the_earliest_one_still_to_be_noticed() {
    let (mut home, check) = one();
    assert_eq!(checks::next_deadline(&home.conn).unwrap(), None);
    let other = add_check(&mut home.conn, home.project, "photos");
    done(&mut home.conn, check, NOW);
    done(&mut home.conn, other, NOW + 50);
    assert_eq!(checks::next_deadline(&home.conn).unwrap(), Some(DEADLINE));
    checks::tick(&mut home.conn, DEADLINE, 10).unwrap();
    assert_eq!(
        checks::next_deadline(&home.conn).unwrap(),
        Some(DEADLINE + 50)
    );
    pause(&mut home.conn, other, DEADLINE);
    assert_eq!(checks::next_deadline(&home.conn).unwrap(), None);
}

#[test]
fn a_tick_notices_overdue_checks_in_steps_and_once() {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    for name in ["a", "b", "c"] {
        let check = add_check(&mut home.conn, home.project, name);
        done(&mut home.conn, check, NOW);
    }
    assert_eq!(checks::tick(&mut home.conn, DEADLINE - 1, 2).unwrap(), 0);
    let steps = [0; 3].map(|_| checks::tick(&mut home.conn, DEADLINE, 2).unwrap());
    assert_eq!(steps, [2, 1, 0]);
    assert_eq!(events_waiting(&home), [Event::Late; 3]);
}

#[test]
fn a_tick_notices_a_run_that_takes_too_long() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Start, NOW);
    checks::tick(&mut home.conn, NOW + RUN_LIMIT, 10).unwrap();
    assert_eq!(events_waiting(&home), [Event::RanLong]);
    assert!(times(&home.conn, check).alerted);
}

#[test]
fn a_restart_gives_a_missed_report_a_new_grace_time() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    let now = DEADLINE + 10_000;
    checks::restart(&mut home.conn, now, 0).unwrap();
    assert_eq!(times(&home.conn, check).deadline_at, Some(now + GRACE));
    assert_eq!(checks::tick(&mut home.conn, now, 10).unwrap(), 0);
    assert_eq!(count(&home.conn, "deliveries"), 0);
}

#[test]
fn a_restart_gives_an_open_run_a_new_run_limit() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Start, NOW);
    let now = NOW + 10_000;
    checks::restart(&mut home.conn, now, 0).unwrap();
    assert_eq!(times(&home.conn, check).deadline_at, Some(now + RUN_LIMIT));
}

#[test]
fn a_restart_leaves_alone_what_is_not_due_paused_or_already_known() {
    let (mut home, waiting) = one();
    let paused = add_check(&mut home.conn, home.project, "paused");
    let known = add_check(&mut home.conn, home.project, "known");
    done(&mut home.conn, known, NOW - 10_000);
    checks::tick(&mut home.conn, NOW, 10).unwrap();
    done(&mut home.conn, waiting, NOW);
    done(&mut home.conn, paused, NOW - 10_000);
    pause(&mut home.conn, paused, NOW);
    let before = [waiting, paused, known].map(|check| times(&home.conn, check));
    checks::restart(&mut home.conn, NOW + 1, 0).unwrap();
    let after = [waiting, paused, known].map(|check| times(&home.conn, check));
    assert_eq!(after, before);
}

#[test]
fn a_clock_that_jumps_back_moves_stored_moments_and_messages() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    let now = NOW - TWO_DAYS;
    checks::restart(&mut home.conn, now, -TWO_DAYS).unwrap();
    let times = times(&home.conn, check);
    assert_eq!((times.last_at, times.ended_at), (Some(now), Some(now)));
    assert_eq!(times.due_at, Some(now + EVERY));
    assert_eq!(times.deadline_at, Some(now + EVERY + GRACE));
    assert_eq!(waiting_events(&home.conn, Service::Ntfy)[0].2, now);
}

#[test]
fn a_clock_that_jumps_back_moves_the_moments_of_a_paused_check_too() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    pause(&mut home.conn, check, NOW);
    let now = NOW - TWO_DAYS;
    checks::restart(&mut home.conn, now, -TWO_DAYS).unwrap();
    let times = times(&home.conn, check);
    assert_eq!((times.last_at, times.ended_at), (Some(now), Some(now)));
}

#[test]
fn a_clock_that_jumps_back_shortens_no_open_run() {
    let (mut home, check) = one();
    report(&mut home.conn, check, ReportKind::Start, NOW);
    let now = NOW - TWO_DAYS;
    checks::restart(&mut home.conn, now, -TWO_DAYS).unwrap();
    let times = times(&home.conn, check);
    assert_eq!((times.started_at, times.open_since), (Some(now), Some(now)));
    assert_eq!(times.deadline_at, Some(now + RUN_LIMIT));
}

#[test]
fn a_known_overdue_check_stays_overdue_when_the_clock_goes_back() {
    for clock_moved in [-TWO_DAYS, 0] {
        let (mut home, check) = one();
        done(&mut home.conn, check, NOW);
        checks::tick(&mut home.conn, DEADLINE, 10).unwrap();
        let now = NOW - TWO_DAYS;
        checks::restart(&mut home.conn, now, clock_moved).unwrap();
        let times = times(&home.conn, check);
        assert_eq!(Status::of(&times, false, now), Status::Late);
        assert!(times.alerted);
    }
}

#[test]
fn a_clock_that_jumps_forward_raises_no_alarm_and_moves_messages() {
    let (mut home, check) = one();
    done(&mut home.conn, check, NOW);
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    let now = NOW + TWO_DAYS;
    checks::restart(&mut home.conn, now, TWO_DAYS).unwrap();
    assert_eq!(times(&home.conn, check).deadline_at, Some(now + GRACE));
    assert_eq!(times(&home.conn, check).ended_at, Some(NOW));
    assert_eq!(waiting_events(&home.conn, Service::Ntfy)[0].2, now);
    assert_eq!(checks::tick(&mut home.conn, now, 10).unwrap(), 0);
}
