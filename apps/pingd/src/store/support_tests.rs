use super::channels::{self, NewChannel, Service};
use super::checks::Signal;
use super::{Saved, checks, deliveries, projects};
use crate::checks::events::ReportKind;
use crate::checks::{Event, Plan, Times};
use crate::clock::{Clock, Reading};
use crate::time::schedule::Schedule;
use rusqlite::{Connection, params};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use ui::Lang;

pub const NOW: i64 = 1_800_000_000;
pub const EVERY: i64 = 3_600;
pub const GRACE: i64 = 600;
pub const RUN_LIMIT: i64 = 900;
pub const DEADLINE: i64 = NOW + EVERY + GRACE;

#[derive(Clone)]
pub struct Hands {
    wall: Arc<AtomicI64>,
    monotonic: Arc<AtomicI64>,
}

impl Hands {
    pub fn new() -> Hands {
        Hands {
            wall: Arc::new(AtomicI64::new(NOW)),
            monotonic: Arc::new(AtomicI64::new(1_000)),
        }
    }

    pub fn clock(&self) -> Clock {
        let hands = self.clone();
        Clock::with(move || Reading {
            wall: hands.wall.load(Ordering::SeqCst),
            monotonic: hands.monotonic.load(Ordering::SeqCst),
        })
    }

    pub fn pass(&self, seconds: i64) {
        self.monotonic.fetch_add(seconds, Ordering::SeqCst);
        self.wall.fetch_add(seconds, Ordering::SeqCst);
    }

    pub fn jump(&self, seconds: i64) {
        self.wall.fetch_add(seconds, Ordering::SeqCst);
    }
}

pub fn open() -> Connection {
    db_migrate::open_in_memory(crate::MIGRATIONS).unwrap()
}

pub fn add_user(conn: &Connection, username: &str) -> i64 {
    conn.execute("INSERT INTO users (username) VALUES (?1)", [username])
        .unwrap();
    conn.last_insert_rowid()
}

pub fn disable(conn: &Connection, user: i64) {
    conn.execute("UPDATE users SET disabled_at = 1 WHERE id = ?1", [user])
        .unwrap();
}

pub fn id(saved: Saved) -> i64 {
    match saved {
        Saved::Id(id) => id,
        other => panic!("{other:?}"),
    }
}

pub fn add_project(conn: &mut Connection, user: i64, name: &str) -> i64 {
    id(projects::add(conn, user, name).unwrap())
}

pub struct Home {
    pub conn: Connection,
    pub user: i64,
    pub project: i64,
}

pub fn home() -> Home {
    let mut conn = open();
    let user = add_user(&conn, "alice");
    let project = add_project(&mut conn, user, "Home");
    Home {
        conn,
        user,
        project,
    }
}

pub fn plan(every: i64) -> Plan {
    Plan {
        schedule: Schedule::Every(every),
        grace: GRACE,
        run_limit: RUN_LIMIT,
    }
}

pub fn add_check(conn: &mut Connection, project: i64, name: &str) -> i64 {
    id(checks::add(conn, project, name, &plan(EVERY)).unwrap())
}

pub fn add_channel(conn: &mut Connection, project: i64, name: &str) -> i64 {
    add_channel_of(conn, project, (name, Service::Ntfy))
}

pub fn add_channel_of(
    conn: &mut Connection,
    project: i64,
    (name, service): (&str, Service),
) -> i64 {
    let channel = NewChannel {
        project_id: project,
        name,
        service,
        target: "topic",
        lang: Lang::En,
        enable_everywhere: true,
    };
    id(channels::add(conn, &channel).unwrap())
}

pub fn report(conn: &mut Connection, check: i64, kind: ReportKind, now: i64) -> checks::Reported {
    let signal = Signal {
        kind,
        exit_code: None,
        body_follows: false,
    };
    checks::report(conn, check, signal, now).unwrap().unwrap()
}

pub fn done(conn: &mut Connection, check: i64, now: i64) -> i64 {
    match report(conn, check, ReportKind::Done, now) {
        checks::Reported::End(report) => report,
        other => panic!("{other:?}"),
    }
}

pub fn pause(conn: &mut Connection, check: i64, now: i64) {
    assert!(checks::pause(conn, check, now).unwrap());
}

pub fn times(conn: &Connection, check: i64) -> Times {
    let user = conn
        .query_row(
            "SELECT p.user_id FROM checks c JOIN projects p ON p.id = c.project_id WHERE c.id = ?1",
            [check],
            |row| row.get(0),
        )
        .unwrap();
    checks::find(conn, user, check)
        .unwrap()
        .unwrap()
        .subject
        .times
}

pub fn waiting_events(conn: &Connection, service: Service) -> Vec<(i64, Event, i64)> {
    deliveries::waiting(conn, service)
        .unwrap()
        .into_iter()
        .map(|waiting| {
            let letter = deliveries::letter(conn, waiting.id).unwrap().unwrap();
            (letter.id, letter.event, letter.at)
        })
        .collect()
}

pub fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

pub fn insert_report(conn: &Connection, check: i64, number: i64) {
    conn.execute(
        "INSERT INTO reports (check_id, at, failed) VALUES (?1, ?2, 0)",
        params![check, NOW + number],
    )
    .unwrap();
}
