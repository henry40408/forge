use super::{Times, passed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Paused,
    New,
    RanLong,
    Running,
    Failed,
    Late,
    Normal,
}

impl Status {
    pub fn of(times: &Times, paused: bool, now: i64) -> Status {
        if paused {
            return Status::Paused;
        }
        if times.last_at.is_none() {
            return Status::New;
        }
        let overdue = passed(times.deadline_at, now);
        if times.open_since.is_some() {
            return if overdue {
                Status::RanLong
            } else {
                Status::Running
            };
        }
        if times.failed {
            return Status::Failed;
        }
        if overdue {
            Status::Late
        } else {
            Status::Normal
        }
    }

    pub fn is_bad(self) -> bool {
        matches!(self, Status::RanLong | Status::Failed | Status::Late)
    }
}
