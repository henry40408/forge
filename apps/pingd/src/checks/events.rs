use super::status::Status;
use super::{Event, Plan, Subject, Times, passed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    Start,
    Done,
    Fail,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub subject: Subject,
    pub notify: Vec<Event>,
    pub took: Option<i64>,
}

impl Outcome {
    fn unchanged(subject: &Subject) -> Outcome {
        Outcome {
            subject: subject.clone(),
            notify: Vec::new(),
            took: None,
        }
    }
}

pub fn tick(subject: &Subject, now: i64) -> Outcome {
    let mut outcome = Outcome::unchanged(subject);
    let times = &subject.times;
    if subject.paused || times.alerted || !passed(times.deadline_at, now) {
        return outcome;
    }
    outcome.subject.times.alerted = true;
    outcome.notify.push(match Status::of(times, false, now) {
        Status::RanLong => Event::RanLong,
        Status::Failed => Event::Failed,
        _ => Event::Late,
    });
    outcome
}

pub fn report(subject: &Subject, kind: ReportKind, now: i64) -> Outcome {
    let mut outcome = tick(subject, now);
    match kind {
        ReportKind::Start => start(&mut outcome.subject, now),
        ReportKind::Done => finish(&mut outcome, false, now),
        ReportKind::Fail => finish(&mut outcome, true, now),
    }
    outcome
}

fn start(subject: &mut Subject, now: i64) {
    let times = &mut subject.times;
    times.last_at = Some(now);
    times.started_at = Some(now);
    if times.open_since.is_none() || passed(times.deadline_at, now) {
        times.open_since = Some(now);
        times.deadline_at = Some(now + subject.plan.run_limit);
    }
}

fn finish(outcome: &mut Outcome, failed: bool, now: i64) {
    let Subject {
        plan,
        paused,
        times,
    } = &mut outcome.subject;
    if times.open_since.is_none() {
        times.started_at = None;
    }
    outcome.took = times
        .started_at
        .map(|started_at| now - started_at)
        .filter(|&took| took >= 0);
    times.last_at = Some(now);
    times.ended_at = Some(now);
    times.failed = failed;
    times.open_since = None;
    recompute(plan, times);
    if !failed && times.alerted {
        times.alerted = false;
        if !*paused {
            outcome.notify.push(Event::Recovered);
        }
    } else if failed && !times.alerted && !*paused {
        times.alerted = true;
        outcome.notify.push(Event::Failed);
    }
}

pub fn pause(subject: &Subject, unsent_trouble: bool) -> Outcome {
    let mut outcome = Outcome::unchanged(subject);
    outcome.subject.paused = true;
    if unsent_trouble {
        outcome.subject.times.alerted = false;
    }
    outcome
}

pub fn resume(subject: &Subject, now: i64) -> Outcome {
    let mut outcome = tick(subject, now);
    if !subject.paused {
        return outcome;
    }
    let Subject {
        plan,
        paused,
        times,
    } = &mut outcome.subject;
    *paused = false;
    recompute(plan, times);
    if !times.alerted {
        count_from_now_when_passed(plan, times, now);
    } else if told_late(times) {
        keep_overdue(times, now);
    }
    outcome
}

pub fn edit(subject: &Subject, plan: Plan, now: i64) -> Outcome {
    let mut outcome = tick(subject, now);
    outcome.subject.plan = plan;
    let Subject {
        plan,
        paused,
        times,
    } = &mut outcome.subject;
    if *paused {
        return outcome;
    }
    recompute(plan, times);
    if !times.alerted {
        count_from_now_when_passed(plan, times, now);
        return outcome;
    }
    if !times.failed && times.open_since.is_none() && !passed(times.deadline_at, now) {
        times.alerted = false;
        outcome.notify.push(Event::Recovered);
    }
    outcome
}

pub fn jump(subject: &Subject, now: i64) -> Outcome {
    let mut outcome = Outcome::unchanged(subject);
    let Subject {
        plan,
        paused,
        times,
    } = &mut outcome.subject;
    clamp(times, now);
    if *paused {
        return outcome;
    }
    if told_late(times) {
        keep_overdue(times, now);
        return outcome;
    }
    let already_known = times.alerted && passed(times.deadline_at, now);
    let stored_due = times.due_at;
    recompute(plan, times);
    keep_later_due(plan, times, (stored_due, now));
    if !already_known {
        allow_for_downtime(plan, times, now);
    }
    outcome
}

fn told_late(times: &Times) -> bool {
    times.alerted && !times.failed && times.open_since.is_none()
}

fn keep_overdue(times: &mut Times, now: i64) {
    times.deadline_at = Some(times.deadline_at.map_or(now, |deadline| deadline.min(now)));
}

fn keep_later_due(plan: &Plan, times: &mut Times, (stored_due, now): (Option<i64>, i64)) {
    let Some(stored_due) = stored_due.filter(|&due_at| due_at > now) else {
        return;
    };
    if !passed(times.due_at, now) {
        return;
    }
    times.due_at = Some(stored_due);
    if times.open_since.is_none() {
        times.deadline_at = Some(stored_due + plan.grace);
    }
}

fn clamp(times: &mut Times, now: i64) {
    let moments = [
        &mut times.last_at,
        &mut times.ended_at,
        &mut times.started_at,
        &mut times.open_since,
    ];
    for moment in moments {
        *moment = moment.map(|at| at.min(now));
    }
}

fn allow_for_downtime(plan: &Plan, times: &mut Times, now: i64) {
    if times.open_since.is_some() {
        times.deadline_at = Some(now + plan.run_limit);
    } else if passed(times.due_at, now) {
        times.deadline_at = Some(now + plan.grace);
    }
}

fn recompute(plan: &Plan, times: &mut Times) {
    times.due_at = times
        .ended_at
        .and_then(|ended_at| plan.schedule.next_after_run(times.started_at, ended_at));
    times.deadline_at = match times.open_since {
        Some(open_since) => Some(open_since + plan.run_limit),
        None => times.due_at.map(|due_at| due_at + plan.grace),
    };
}

fn count_from_now_when_passed(plan: &Plan, times: &mut Times, now: i64) {
    if times.open_since.is_some() {
        if passed(times.deadline_at, now) {
            times.deadline_at = Some(now + plan.run_limit);
        }
        return;
    }
    if !passed(times.due_at, now) {
        return;
    }
    times.due_at = plan.schedule.next(now);
    times.deadline_at = times.due_at.map(|due_at| due_at + plan.grace);
}
