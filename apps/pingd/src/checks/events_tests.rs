use super::events::{Outcome, ReportKind, edit, jump, pause, report, resume, tick};
use super::status::Status;
use super::{Event, Plan, Subject, Times};
use crate::time::cron::{self, Cron};
use crate::time::schedule::Schedule;

const NOW: i64 = 1_800_000_000;
const EVERY: i64 = 3600;
const GRACE: i64 = 600;
const LIMIT: i64 = 900;
const DUE: i64 = NOW + EVERY;
const DEADLINE: i64 = DUE + GRACE;
const DAY: i64 = 86_400;
const THREE: i64 = 1_799_971_200 + DAY + 3 * 3600;

fn plan() -> Plan {
    Plan {
        schedule: Schedule::Every(EVERY),
        grace: GRACE,
        run_limit: LIMIT,
    }
}

fn with_grace(grace: i64) -> Plan {
    Plan { grace, ..plan() }
}

fn cron_plan(expression: &str) -> Plan {
    Plan {
        schedule: Schedule::Cron {
            cron: Cron::parse(expression).unwrap(),
            zone: cron::zone("UTC").unwrap(),
        },
        ..plan()
    }
}

fn new_check(plan: Plan) -> Subject {
    Subject {
        plan,
        paused: false,
        times: Times::default(),
    }
}

fn after(subject: &Subject, kind: ReportKind, now: i64) -> Subject {
    report(subject, kind, now).subject
}

fn done_at_now() -> Subject {
    after(&new_check(plan()), ReportKind::Done, NOW)
}

fn failed_at_now() -> Subject {
    after(&new_check(plan()), ReportKind::Fail, NOW)
}

fn late() -> Subject {
    tick(&done_at_now(), DEADLINE).subject
}

fn running_since_now() -> Subject {
    after(&done_at_now(), ReportKind::Start, NOW + 100)
}

fn paused(subject: &Subject) -> Subject {
    pause(subject, false).subject
}

fn status(subject: &Subject, now: i64) -> Status {
    Status::of(&subject.times, subject.paused, now)
}

fn expectation(subject: &Subject) -> (Option<i64>, Option<i64>) {
    (subject.times.due_at, subject.times.deadline_at)
}

#[test]
fn the_first_done_sets_the_next_moment() {
    let outcome = report(&new_check(plan()), ReportKind::Done, NOW);
    let times = outcome.subject.times;
    assert_eq!(times.last_at, Some(NOW));
    assert_eq!(times.ended_at, Some(NOW));
    assert!(!times.failed && !times.alerted);
    assert_eq!(times.open_since, None);
    assert_eq!(expectation(&outcome.subject), (Some(DUE), Some(DEADLINE)));
    assert_eq!(outcome.took, None);
    assert!(outcome.notify.is_empty());
}

#[test]
fn a_tick_before_the_deadline_changes_nothing() {
    for subject in [new_check(plan()), done_at_now()] {
        let outcome = tick(&subject, DEADLINE - 1);
        assert_eq!(outcome.subject, subject);
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_tick_at_the_deadline_notifies_once() {
    let cases = [
        ("late", done_at_now(), DEADLINE, Event::Late),
        (
            "ran too long",
            running_since_now(),
            NOW + 100 + LIMIT,
            Event::RanLong,
        ),
    ];
    for (name, subject, deadline, event) in cases {
        let first = tick(&subject, deadline);
        assert_eq!(first.notify, [event], "{name}");
        assert!(first.subject.times.alerted, "{name}");
        assert_eq!(first.took, None, "{name}");
        let second = tick(&first.subject, deadline + DAY);
        assert!(second.notify.is_empty(), "{name}");
        assert_eq!(second.subject, first.subject, "{name}");
    }
}

#[test]
fn a_tick_does_nothing_to_a_paused_check() {
    let subject = paused(&done_at_now());
    let outcome = tick(&subject, DEADLINE + DAY);
    assert!(outcome.notify.is_empty());
    assert_eq!(outcome.subject, subject);
}

#[test]
fn a_start_opens_a_run_with_the_run_limit() {
    let outcome = report(&done_at_now(), ReportKind::Start, NOW + 100);
    let times = outcome.subject.times;
    assert_eq!(times.last_at, Some(NOW + 100));
    assert_eq!(times.started_at, Some(NOW + 100));
    assert_eq!(times.open_since, Some(NOW + 100));
    assert_eq!(times.deadline_at, Some(NOW + 100 + LIMIT));
    assert_eq!(times.ended_at, Some(NOW));
    assert_eq!(outcome.took, None);
    assert!(outcome.notify.is_empty());
}

#[test]
fn a_second_start_does_not_move_the_deadline() {
    let outcome = report(&running_since_now(), ReportKind::Start, NOW + 500);
    assert_eq!(outcome.subject.times.started_at, Some(NOW + 500));
    assert_eq!(outcome.subject.times.open_since, Some(NOW + 100));
    assert_eq!(outcome.subject.times.deadline_at, Some(NOW + 100 + LIMIT));
}

#[test]
fn a_start_after_an_overdue_run_tells_about_it_and_opens_a_new_run() {
    let at = NOW + 100 + LIMIT;
    let outcome = report(&running_since_now(), ReportKind::Start, at);
    assert_eq!(outcome.notify, [Event::RanLong]);
    assert!(outcome.subject.times.alerted);
    assert_eq!(outcome.subject.times.open_since, Some(at));
    assert_eq!(outcome.subject.times.deadline_at, Some(at + LIMIT));
    assert_eq!(status(&outcome.subject, at), Status::Running);
}

#[test]
fn an_overdue_check_runs_after_a_start_and_recovers_with_the_done() {
    let started = report(&late(), ReportKind::Start, DEADLINE + 10);
    assert!(started.notify.is_empty());
    assert_eq!(status(&started.subject, DEADLINE + 10), Status::Running);
    let done = report(&started.subject, ReportKind::Done, DEADLINE + 70);
    assert_eq!(done.notify, [Event::Recovered]);
    assert_eq!(done.took, Some(60));
    assert!(!done.subject.times.alerted);
}

#[test]
fn a_done_counts_from_the_latest_start_and_closes_the_run() {
    let again = after(&running_since_now(), ReportKind::Start, NOW + 200);
    let outcome = report(&again, ReportKind::Done, NOW + 260);
    assert_eq!(outcome.took, Some(60));
    assert_eq!(outcome.subject.times.open_since, None);
    assert_eq!(outcome.subject.times.ended_at, Some(NOW + 260));
    assert_eq!(
        outcome.subject.times.deadline_at,
        Some(NOW + 260 + EVERY + GRACE)
    );
}

#[test]
fn an_end_without_an_open_run_forgets_the_old_start() {
    for kind in [ReportKind::Done, ReportKind::Fail] {
        let closed = after(&running_since_now(), ReportKind::Done, NOW + 200);
        let outcome = report(&closed, kind, NOW + 300);
        assert_eq!(outcome.subject.times.started_at, None, "{kind:?}");
        assert_eq!(outcome.took, None, "{kind:?}");
    }
}

#[test]
fn a_clock_that_went_back_during_a_run_gives_no_duration() {
    for kind in [ReportKind::Done, ReportKind::Fail] {
        let outcome = report(&running_since_now(), kind, NOW + 50);
        assert_eq!(outcome.took, None, "{kind:?}");
    }
}

#[test]
fn a_late_report_that_nobody_noticed_yet_tells_of_both() {
    let outcome = report(&done_at_now(), ReportKind::Done, DEADLINE + 5);
    assert_eq!(outcome.notify, [Event::Late, Event::Recovered]);
    assert!(!outcome.subject.times.alerted);
}

#[test]
fn a_failure_is_told_once() {
    let first = report(&running_since_now(), ReportKind::Fail, NOW + 130);
    assert_eq!(first.notify, [Event::Failed]);
    assert_eq!(first.took, Some(30));
    assert!(first.subject.times.failed && first.subject.times.alerted);
    assert_eq!(first.subject.times.ended_at, Some(NOW + 130));
    assert_eq!(first.subject.times.open_since, None);
    let second = report(&first.subject, ReportKind::Fail, NOW + 200);
    assert!(second.notify.is_empty());
    assert!(second.subject.times.alerted);
}

#[test]
fn a_done_after_a_failure_recovers() {
    let outcome = report(&failed_at_now(), ReportKind::Done, NOW + 60);
    assert_eq!(outcome.notify, [Event::Recovered]);
    assert!(!outcome.subject.times.failed && !outcome.subject.times.alerted);
}

#[test]
fn a_failure_of_an_overdue_check_is_not_told_again() {
    let outcome = report(&late(), ReportKind::Fail, DEADLINE + 10);
    assert!(outcome.notify.is_empty());
    assert!(outcome.subject.times.failed && outcome.subject.times.alerted);
}

#[test]
fn a_report_succeeds_when_no_moment_is_left() {
    let after_2032 = 1_988_150_400;
    let subject = new_check(cron_plan("0 0 30 2 *"));
    let outcome = report(&subject, ReportKind::Done, after_2032);
    assert_eq!(outcome.subject.times.ended_at, Some(after_2032));
    assert_eq!(expectation(&outcome.subject), (None, None));
    let much_later = tick(&outcome.subject, after_2032 + 400 * DAY);
    assert!(much_later.notify.is_empty());
}

#[test]
fn a_report_one_second_before_three_is_not_overdue_that_day() {
    let subject = new_check(cron_plan("0 3 * * *"));
    let outcome = report(&subject, ReportKind::Done, THREE - 1);
    assert_eq!(outcome.subject.times.due_at, Some(THREE + DAY));
    assert!(tick(&outcome.subject, THREE + GRACE).notify.is_empty());
}

#[test]
fn an_old_start_does_not_switch_off_the_30_second_rule() {
    let subject = new_check(cron_plan("0 3 * * *"));
    let long_ago = THREE - 60 * DAY;
    let started = after(&subject, ReportKind::Start, long_ago);
    let done = after(&started, ReportKind::Done, long_ago + 60);
    let outcome = report(&done, ReportKind::Done, THREE - 1);
    assert_eq!(outcome.subject.times.due_at, Some(THREE + DAY));
}

#[test]
fn a_recompute_keeps_the_30_second_rule_of_the_last_end() {
    let subject = new_check(cron_plan("0 3 * * *"));
    let done = after(&subject, ReportKind::Done, THREE - 1);
    let edited = edit(&done, with_cron_grace(2 * GRACE), THREE - 1).subject;
    assert_eq!(edited.times.due_at, Some(THREE + DAY));
    let started = after(&subject, ReportKind::Start, THREE - 600);
    let long_run = after(&started, ReportKind::Done, THREE - 1);
    let edited = edit(&long_run, with_cron_grace(2 * GRACE), THREE - 1).subject;
    assert_eq!(edited.times.due_at, Some(THREE));
}

fn with_cron_grace(grace: i64) -> Plan {
    Plan {
        grace,
        ..cron_plan("0 3 * * *")
    }
}

#[test]
fn a_job_every_five_minutes_that_always_dies_becomes_overdue() {
    let mut subject = done_at_now();
    let mut told = Vec::new();
    for step in 0..12 {
        let at = NOW + step * 300;
        let outcome = report(&subject, ReportKind::Start, at);
        subject = outcome.subject;
        told.extend(outcome.notify.into_iter().map(|event| (at, event)));
    }
    assert_eq!(told, [(NOW + LIMIT, Event::RanLong)]);
}

#[test]
fn a_pause_stops_the_check_and_keeps_what_was_told() {
    for subject in [done_at_now(), late(), failed_at_now()] {
        let outcome = pause(&subject, false);
        assert!(outcome.subject.paused);
        assert!(outcome.notify.is_empty());
        assert_eq!(outcome.subject.times, subject.times);
        assert_eq!(status(&outcome.subject, DEADLINE + DAY), Status::Paused);
    }
}

#[test]
fn a_pause_that_drops_an_unsent_trouble_forgets_that_it_was_told() {
    for subject in [late(), failed_at_now(), done_at_now()] {
        let outcome = pause(&subject, true);
        assert!(!outcome.subject.times.alerted);
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_failure_that_was_never_sent_is_told_after_pause_and_resume() {
    let dropped = pause(&failed_at_now(), true).subject;
    let resumed = resume(&dropped, NOW + 100).subject;
    let outcome = report(&resumed, ReportKind::Fail, NOW + DAY / 48);
    assert_eq!(outcome.notify, [Event::Failed]);
}

#[test]
fn reports_while_paused_are_recorded_without_notifications() {
    let subject = paused(&running_since_now());
    for kind in [ReportKind::Start, ReportKind::Done, ReportKind::Fail] {
        let outcome = report(&subject, kind, NOW + 130);
        assert!(outcome.notify.is_empty(), "{kind:?}");
        assert!(outcome.subject.paused, "{kind:?}");
        assert!(!outcome.subject.times.alerted, "{kind:?}");
        assert_eq!(outcome.subject.times.last_at, Some(NOW + 130), "{kind:?}");
    }
}

#[test]
fn a_done_while_paused_forgets_the_trouble_and_a_fail_does_not_start_one() {
    let subject = paused(&late());
    let done = report(&subject, ReportKind::Done, DEADLINE + 10);
    assert!(!done.subject.times.alerted);
    assert!(done.notify.is_empty());
    let failed = report(&done.subject, ReportKind::Fail, DEADLINE + 20);
    assert!(failed.subject.times.failed && !failed.subject.times.alerted);
    assert!(failed.notify.is_empty());
}

#[test]
fn a_resume_keeps_a_moment_that_has_not_passed() {
    for now in [NOW + 100, DUE - 1] {
        let outcome = resume(&paused(&done_at_now()), now);
        assert!(!outcome.subject.paused);
        assert_eq!(expectation(&outcome.subject), (Some(DUE), Some(DEADLINE)));
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_resume_after_the_expected_moment_counts_from_now() {
    let now = NOW + DAY;
    let outcome = resume(&paused(&done_at_now()), now);
    assert_eq!(outcome.subject.times.deadline_at, Some(now + EVERY + GRACE));
    assert!(outcome.notify.is_empty());
    assert_eq!(status(&outcome.subject, now), Status::Normal);
}

#[test]
fn a_resume_within_the_grace_time_counts_from_now() {
    for now in [DUE, DUE + 1, DEADLINE - 10] {
        let outcome = resume(&paused(&done_at_now()), now);
        assert_eq!(
            expectation(&outcome.subject),
            (Some(now + EVERY), Some(now + EVERY + GRACE))
        );
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn an_edit_within_the_grace_time_counts_from_now() {
    let now = DUE + 1;
    let outcome = edit(&done_at_now(), with_grace(DAY), now);
    assert_eq!(
        expectation(&outcome.subject),
        (Some(now + EVERY), Some(now + EVERY + DAY))
    );
}

#[test]
fn a_restart_keeps_a_moment_that_a_resume_counted_from_now() {
    let now = NOW + DAY;
    let resumed = resume(&paused(&done_at_now()), now).subject;
    let restarted = jump(&resumed, now + 60).subject;
    assert_eq!(expectation(&restarted), expectation(&resumed));
}

#[test]
fn a_restart_keeps_a_moment_that_an_edit_counted_from_now() {
    let weekly = Plan {
        schedule: Schedule::Every(7 * DAY),
        ..plan()
    };
    let monthly = Plan {
        schedule: Schedule::Every(30 * DAY),
        ..plan()
    };
    let done = after(&new_check(monthly), ReportKind::Done, NOW);
    let now = NOW + 10 * DAY;
    let edited = edit(&done, weekly, now).subject;
    let restarted = jump(&edited, now + 60).subject;
    assert_eq!(expectation(&restarted), expectation(&edited));
}

#[test]
fn a_resume_of_a_told_overdue_check_with_more_time_is_still_overdue() {
    let stopped = edit(&paused(&late()), with_grace(DAY), DEADLINE + 10).subject;
    let now = DEADLINE + 20;
    let outcome = resume(&stopped, now);
    assert!(outcome.notify.is_empty());
    assert_eq!(outcome.subject.times.deadline_at, Some(now));
    assert_eq!(status(&outcome.subject, now), Status::Late);
}

#[test]
fn a_resume_of_an_open_run_keeps_its_limit_or_counts_it_from_now() {
    let subject = paused(&running_since_now());
    let soon = resume(&subject, NOW + 200);
    assert_eq!(soon.subject.times.deadline_at, Some(NOW + 100 + LIMIT));
    let much_later = resume(&subject, NOW + DAY);
    assert_eq!(
        much_later.subject.times.deadline_at,
        Some(NOW + DAY + LIMIT)
    );
    assert!(much_later.notify.is_empty());
}

#[test]
fn a_resume_leaves_a_told_overdue_check_overdue_until_the_next_done() {
    let now = DEADLINE + DAY;
    let outcome = resume(&paused(&late()), now);
    assert!(outcome.subject.times.alerted);
    assert!(outcome.notify.is_empty());
    assert_eq!(status(&outcome.subject, now), Status::Late);
    assert!(tick(&outcome.subject, now + DAY).notify.is_empty());
    let done = report(&outcome.subject, ReportKind::Done, now + 10);
    assert_eq!(done.notify, [Event::Recovered]);
}

#[test]
fn a_resume_keeps_the_alert_of_a_failed_check() {
    let outcome = resume(&paused(&failed_at_now()), NOW + DAY);
    assert!(outcome.subject.times.failed && outcome.subject.times.alerted);
    assert!(outcome.notify.is_empty());
}

#[test]
fn a_resume_of_a_running_check_only_looks_at_the_deadline() {
    let early = resume(&done_at_now(), NOW + 10);
    assert_eq!(early.subject, done_at_now());
    let overdue = resume(&done_at_now(), DEADLINE);
    assert_eq!(overdue.notify, [Event::Late]);
}

#[test]
fn an_edit_while_paused_only_stores_the_plan() {
    for subject in [paused(&late()), paused(&done_at_now())] {
        let outcome = edit(&subject, with_grace(DAY), DEADLINE + 10);
        assert!(outcome.notify.is_empty());
        assert_eq!(outcome.subject.times, subject.times);
        assert_eq!(outcome.subject.plan, with_grace(DAY));
    }
}

#[test]
fn an_edit_recomputes_the_moment() {
    let outcome = edit(&done_at_now(), with_grace(2 * GRACE), NOW + 10);
    assert_eq!(outcome.subject.plan, with_grace(2 * GRACE));
    assert_eq!(outcome.subject.times.deadline_at, Some(DUE + 2 * GRACE));
    assert!(outcome.notify.is_empty());
}

#[test]
fn an_edit_of_the_run_limit_moves_the_end_of_an_open_run() {
    let longer = Plan {
        run_limit: 2 * LIMIT,
        ..plan()
    };
    let outcome = edit(&running_since_now(), longer, NOW + 200);
    assert_eq!(
        outcome.subject.times.deadline_at,
        Some(NOW + 100 + 2 * LIMIT)
    );
}

#[test]
fn an_edit_whose_moment_has_passed_counts_from_now() {
    let shorter = Plan {
        schedule: Schedule::Every(60),
        grace: 60,
        ..plan()
    };
    let now = NOW + 1000;
    let outcome = edit(&done_at_now(), shorter, now);
    assert_eq!(outcome.subject.times.deadline_at, Some(now + 120));
    assert!(outcome.notify.is_empty());
}

#[test]
fn an_edit_that_gives_an_overdue_check_time_recovers_it() {
    let outcome = edit(&late(), with_grace(DAY), DEADLINE + 10);
    assert_eq!(outcome.notify, [Event::Recovered]);
    assert!(!outcome.subject.times.alerted);
    assert_eq!(status(&outcome.subject, DEADLINE + 10), Status::Normal);
}

#[test]
fn an_edit_that_gives_too_little_time_leaves_it_overdue() {
    let now = DEADLINE + 1000;
    let outcome = edit(&late(), with_grace(GRACE + 100), now);
    assert!(outcome.notify.is_empty());
    assert!(outcome.subject.times.alerted);
    assert_eq!(status(&outcome.subject, now), Status::Late);
}

#[test]
fn an_edit_keeps_the_alert_of_a_failed_check() {
    let outcome = edit(&failed_at_now(), with_grace(DAY), NOW + 10);
    assert!(outcome.subject.times.alerted && outcome.subject.times.failed);
    assert!(outcome.notify.is_empty());
}

#[test]
fn an_edit_keeps_the_alert_of_an_open_run() {
    let started = after(&late(), ReportKind::Start, DEADLINE + 10);
    let outcome = edit(&started, with_grace(DAY), DEADLINE + 20);
    assert!(outcome.subject.times.alerted);
    assert!(outcome.notify.is_empty());
}

#[test]
fn a_new_check_gets_no_moment_from_any_event() {
    let subject = new_check(plan());
    let outcomes: [Outcome; 3] = [
        edit(&subject, with_grace(DAY), NOW),
        resume(&paused(&subject), NOW + DAY),
        jump(&subject, NOW),
    ];
    for outcome in outcomes {
        assert_eq!(expectation(&outcome.subject), (None, None));
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_start_of_pingd_gives_a_passed_moment_a_new_grace_time() {
    let now = DEADLINE + DAY;
    let outcome = jump(&done_at_now(), now);
    assert!(outcome.notify.is_empty());
    assert_eq!(outcome.subject.times.deadline_at, Some(now + GRACE));
    assert!(tick(&outcome.subject, now + GRACE - 1).notify.is_empty());
    assert_eq!(tick(&outcome.subject, now + GRACE).notify, [Event::Late]);
}

#[test]
fn a_start_of_pingd_within_the_grace_time_starts_it_again() {
    let outcome = jump(&done_at_now(), DUE + 1);
    assert_eq!(outcome.subject.times.deadline_at, Some(DUE + 1 + GRACE));
}

#[test]
fn a_start_of_pingd_gives_an_open_run_its_whole_limit_again() {
    for now in [NOW + 200, NOW + DAY] {
        let outcome = jump(&running_since_now(), now);
        assert_eq!(outcome.subject.times.deadline_at, Some(now + LIMIT));
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_start_of_pingd_leaves_future_and_told_checks_alone() {
    for (subject, now) in [(done_at_now(), NOW + 10), (late(), NOW + DAY)] {
        let outcome = jump(&subject, now);
        assert_eq!(outcome.subject, subject);
        assert!(outcome.notify.is_empty());
    }
}

#[test]
fn a_clock_that_went_back_moves_later_moments_to_now() {
    let now = NOW - 2 * DAY;
    let done = jump(&done_at_now(), now).subject;
    assert_eq!(done.times.last_at, Some(now));
    assert_eq!(done.times.ended_at, Some(now));
    assert_eq!(
        expectation(&done),
        (Some(now + EVERY), Some(now + EVERY + GRACE))
    );
    let running = jump(&running_since_now(), now).subject;
    assert_eq!(running.times.started_at, Some(now));
    assert_eq!(running.times.open_since, Some(now));
    assert_eq!(running.times.deadline_at, Some(now + LIMIT));
    let stopped = jump(&paused(&running_since_now()), now);
    assert_eq!(stopped.subject.times.last_at, Some(now));
    assert_eq!(stopped.subject.times.open_since, Some(now));
    assert!(stopped.notify.is_empty());
}

#[test]
fn a_known_overdue_check_stays_overdue_when_the_clock_goes_back() {
    let now = NOW - 2 * DAY;
    let outcome = jump(&late(), now);
    assert!(outcome.notify.is_empty());
    assert!(outcome.subject.times.alerted);
    assert_eq!(status(&outcome.subject, now), Status::Late);
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn pick(&mut self, values: &[i64]) -> i64 {
        values[self.below(values.len() as u64) as usize]
    }

    fn plan(&mut self) -> Plan {
        let schedule = match self.below(8) {
            0 => cron_plan("*/5 * * * *").schedule,
            _ => Schedule::Every(self.pick(&[60, 300, 3600, 86_400])),
        };
        Plan {
            schedule,
            grace: self.pick(&[60, 600, 3600]),
            run_limit: self.pick(&[60, 900, 7200]),
        }
    }

    fn later(&mut self, subject: &Subject, now: i64) -> i64 {
        let near = subject
            .times
            .deadline_at
            .map(|deadline| deadline + self.pick(&[-1, 0, 1]))
            .filter(|at| *at >= now);
        match (self.below(4), near) {
            (0, Some(near)) => near,
            (1, _) => now + self.below(20_000) as i64,
            _ => now + self.below(120) as i64,
        }
    }
}

fn is_trouble(event: &Event) -> bool {
    *event != Event::Recovered
}

struct World {
    subject: Subject,
    now: i64,
    told_bad: bool,
    unsent: Vec<Event>,
    failed_unseen: bool,
    trail: Vec<String>,
}

impl World {
    fn new(plan: Plan) -> World {
        World {
            subject: new_check(plan),
            now: NOW,
            told_bad: false,
            unsent: Vec::new(),
            failed_unseen: false,
            trail: Vec::new(),
        }
    }

    fn take(&mut self, outcome: Outcome) {
        if self.subject.paused && outcome.subject.paused {
            assert!(outcome.notify.is_empty(), "paused: {:?}", self.trail);
        }
        for event in &outcome.notify {
            self.tell(*event);
        }
        self.subject = outcome.subject;
    }

    fn tell(&mut self, event: Event) {
        let bad = is_trouble(&event);
        assert_ne!(bad, self.told_bad, "{event:?} twice: {:?}", self.trail);
        self.told_bad = bad;
        self.unsent.push(event);
    }

    fn report(&mut self, kind: ReportKind) {
        let paused = self.subject.paused;
        self.take(report(&self.subject, kind, self.now));
        if kind == ReportKind::Start {
            return;
        }
        self.failed_unseen = false;
        if paused && kind == ReportKind::Done {
            self.told_bad = false;
        }
    }

    fn pause(&mut self) {
        let unsent_trouble = self.unsent.iter().any(is_trouble);
        let kept = self.subject.times.alerted && !unsent_trouble;
        let outcome = pause(&self.subject, unsent_trouble);
        assert_eq!(outcome.subject.times.alerted, kept, "{:?}", self.trail);
        assert!(outcome.notify.is_empty(), "{:?}", self.trail);
        self.take(outcome);
        self.unsent.clear();
        self.told_bad = kept;
    }

    fn resume(&mut self) {
        let outcome = resume(&self.subject, self.now);
        assert!(outcome.notify.is_empty(), "resume: {:?}", self.trail);
        self.take(outcome);
        let times = self.subject.times;
        self.failed_unseen = times.failed && !times.alerted;
    }

    fn edit(&mut self, plan: Plan) {
        let before = self.subject.times;
        let outcome = edit(&self.subject, plan, self.now);
        if self.subject.paused {
            assert_eq!(outcome.subject.times, before, "{:?}", self.trail);
        }
        self.take(outcome);
    }

    fn jump(&mut self, back: i64) {
        self.now -= back;
        let outcome = jump(&self.subject, self.now);
        assert!(outcome.notify.is_empty(), "jump: {:?}", self.trail);
        if back == 0 {
            self.assert_not_earlier(&outcome.subject);
        }
        self.take(outcome);
    }

    fn assert_not_earlier(&self, jumped: &Subject) {
        let promised = self.subject.times.deadline_at;
        let Some(promised) = promised.filter(|&at| !jumped.paused && at > self.now) else {
            return;
        };
        let deadline = jumped.times.deadline_at;
        assert!(
            deadline.is_none_or(|deadline| deadline >= promised),
            "jump moved {promised} to {deadline:?}: {:?}",
            self.trail
        );
    }

    fn check(&self) {
        if self.subject.paused {
            return;
        }
        let outcome = tick(&self.subject, self.now);
        let told_bad = outcome.notify.last().map_or(self.told_bad, is_trouble);
        let status = status(&outcome.subject, self.now);
        let waiting = self.failed_unseen
            && outcome
                .subject
                .times
                .deadline_at
                .is_none_or(|deadline| deadline > self.now);
        if status.is_bad() {
            assert!(told_bad || waiting, "{status:?} not told: {:?}", self.trail);
        }
        if matches!(status, Status::Normal | Status::New) {
            assert!(!told_bad, "{status:?} told bad: {:?}", self.trail);
        }
    }

    fn step(&mut self, random: &mut Random) {
        self.now = random.later(&self.subject, self.now);
        let action = random.below(13);
        self.trail.push(format!("{action}@{}", self.now - NOW));
        match action {
            0 => self.report(ReportKind::Start),
            1 | 2 => self.report(ReportKind::Done),
            3 => self.report(ReportKind::Fail),
            4 if self.subject.paused => self.resume(),
            4 => self.pause(),
            5 => self.edit(random.plan()),
            6 => self.jump(0),
            7 => self.jump(random.pick(&[61, 3600, 86_400])),
            8 => self.unsent.clear(),
            _ => self.take(tick(&self.subject, self.now)),
        }
        self.check();
    }
}

#[test]
fn random_events_tell_every_trouble_once_and_end_in_agreement() {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for _ in 0..1500 {
        let mut world = World::new(random.plan());
        for _ in 0..60 {
            world.step(&mut random);
        }
    }
}
