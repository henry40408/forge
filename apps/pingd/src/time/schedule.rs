use super::cron::Cron;
use jiff::tz::TimeZone;
use std::iter;

pub const EARLY: i64 = 30;
const PREVIEWED: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Schedule {
    Every(i64),
    Cron { cron: Cron, zone: TimeZone },
}

impl Schedule {
    pub fn next(&self, after: i64) -> Option<i64> {
        match self {
            Schedule::Every(every) => Some(after + every),
            Schedule::Cron { cron, zone } => cron.next(zone, after),
        }
    }

    pub fn next_after_run(&self, started_at: Option<i64>, ended_at: i64) -> Option<i64> {
        match self {
            Schedule::Every(_) => self.next(ended_at),
            Schedule::Cron { cron, zone } => {
                let after = match started_at {
                    Some(started_at) => ended_at.max(started_at + EARLY),
                    None => ended_at + EARLY,
                };
                cron.next(zone, after)
            }
        }
    }

    pub fn preview(&self, ended_at: Option<i64>, now: i64) -> Vec<i64> {
        let first = ended_at
            .and_then(|ended_at| self.next_after_run(None, ended_at))
            .filter(|&moment| moment > now)
            .or_else(|| self.next(now));
        iter::successors(first, |&moment| self.next(moment))
            .take(PREVIEWED)
            .collect()
    }
}
