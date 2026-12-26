use super::Times;
use super::status::Status;

const NOW: i64 = 1_800_000_000;

fn reported() -> Times {
    Times {
        last_at: Some(NOW - 100),
        ended_at: Some(NOW - 100),
        due_at: Some(NOW + 100),
        deadline_at: Some(NOW + 200),
        ..Times::default()
    }
}

fn running(deadline: i64) -> Times {
    Times {
        started_at: Some(NOW - 50),
        open_since: Some(NOW - 50),
        deadline_at: Some(deadline),
        ..reported()
    }
}

#[test]
fn the_first_matching_status_wins() {
    let failed = Times {
        failed: true,
        ..reported()
    };
    let late = Times {
        deadline_at: Some(NOW),
        ..reported()
    };
    let cases = [
        ("normal", reported(), false, Status::Normal),
        ("paused and failed", failed, true, Status::Paused),
        ("paused and new", Times::default(), true, Status::Paused),
        ("no report yet", Times::default(), false, Status::New),
        ("running", running(NOW + 1), false, Status::Running),
        ("ran too long", running(NOW), false, Status::RanLong),
        (
            "running after a failure",
            Times {
                failed: true,
                ..running(NOW + 1)
            },
            false,
            Status::Running,
        ),
        ("failed", failed, false, Status::Failed),
        (
            "failed and late",
            Times {
                deadline_at: Some(NOW - 1),
                ..failed
            },
            false,
            Status::Failed,
        ),
        ("late at the deadline", late, false, Status::Late),
        (
            "one second before the deadline",
            Times {
                deadline_at: Some(NOW + 1),
                ..reported()
            },
            false,
            Status::Normal,
        ),
        (
            "no expected moment",
            Times {
                due_at: None,
                deadline_at: None,
                ..reported()
            },
            false,
            Status::Normal,
        ),
    ];
    for (name, times, paused, expected) in cases {
        assert_eq!(Status::of(&times, paused, NOW), expected, "{name}");
    }
}

#[test]
fn failed_and_both_overdue_statuses_are_bad() {
    for status in [Status::Failed, Status::Late, Status::RanLong] {
        assert!(status.is_bad(), "{status:?}");
    }
    for status in [Status::Paused, Status::New, Status::Running, Status::Normal] {
        assert!(!status.is_bad(), "{status:?}");
    }
}
