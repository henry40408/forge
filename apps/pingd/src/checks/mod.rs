pub mod events;
#[cfg(test)]
mod events_tests;
pub mod status;
#[cfg(test)]
mod status_tests;

use crate::time::schedule::Schedule;

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub schedule: Schedule,
    pub grace: i64,
    pub run_limit: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    pub last_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub failed: bool,
    pub started_at: Option<i64>,
    pub open_since: Option<i64>,
    pub due_at: Option<i64>,
    pub deadline_at: Option<i64>,
    pub alerted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub plan: Plan,
    pub paused: bool,
    pub times: Times,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Event {
    Late = 1,
    RanLong = 2,
    Failed = 3,
    Recovered = 4,
}

fn passed(moment: Option<i64>, now: i64) -> bool {
    moment.is_some_and(|moment| moment <= now)
}
