use super::reports::{self, LogState, NewReport};
use super::{Saved, deliveries};
use crate::checks::events::{self, Outcome, ReportKind};
use crate::checks::status::Status;
use crate::checks::{Plan, Subject, Times};
use crate::time::cron::{self, Cron};
use crate::time::schedule::Schedule;
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use uuid::Uuid;

pub const MAX_PER_PROJECT: i64 = 100;

const COLUMNS: &str = "id, project_id, name, uuid, by_cron, every, cron, zone, grace, run_limit, \
     paused, last_at, ended_at, failed, started_at, open_since, due_at, deadline_at, alerted";
const COLUMN_COUNT: usize = 19;

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub uuid: Uuid,
    pub subject: Subject,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub check: Check,
    pub has_channel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reported {
    Start,
    End(i64),
}

pub struct Signal {
    pub kind: ReportKind,
    pub exit_code: Option<u8>,
    pub body_follows: bool,
}

struct ScheduleColumns<'a> {
    by_cron: bool,
    every: i64,
    cron: &'a str,
    zone: &'a str,
}

fn schedule_columns(schedule: &Schedule) -> ScheduleColumns<'_> {
    match schedule {
        Schedule::Every(every) => ScheduleColumns {
            by_cron: false,
            every: *every,
            cron: "",
            zone: "",
        },
        Schedule::Cron { cron, zone } => ScheduleColumns {
            by_cron: true,
            every: 0,
            cron: cron.text(),
            zone: zone.iana_name().unwrap_or("UTC"),
        },
    }
}

fn check(row: &Row) -> rusqlite::Result<Check> {
    Ok(Check {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        uuid: Uuid::from_bytes(row.get(3)?),
        subject: Subject {
            plan: Plan {
                schedule: schedule(row)?,
                grace: row.get(8)?,
                run_limit: row.get(9)?,
            },
            paused: row.get(10)?,
            times: times(row)?,
        },
    })
}

fn schedule(row: &Row) -> rusqlite::Result<Schedule> {
    if !row.get::<_, bool>(4)? {
        return Ok(Schedule::Every(row.get(5)?));
    }
    let cron = Cron::parse(&row.get::<_, String>(6)?).ok_or_else(|| unreadable(6, "cron"))?;
    let zone = cron::zone(&row.get::<_, String>(7)?).ok_or_else(|| unreadable(7, "time zone"))?;
    Ok(Schedule::Cron { cron, zone })
}

fn unreadable(column: usize, what: &str) -> rusqlite::Error {
    let reason = format!("unreadable {what}");
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, reason.into())
}

fn times(row: &Row) -> rusqlite::Result<Times> {
    Ok(Times {
        last_at: row.get(11)?,
        ended_at: row.get(12)?,
        failed: row.get(13)?,
        started_at: row.get(14)?,
        open_since: row.get(15)?,
        due_at: row.get(16)?,
        deadline_at: row.get(17)?,
        alerted: row.get(18)?,
    })
}

fn load(conn: &Connection, id: i64) -> rusqlite::Result<Option<Check>> {
    conn.prepare(&format!("SELECT {COLUMNS} FROM checks WHERE id = ?1"))?
        .query_row([id], check)
        .optional()
}

pub(super) fn of_project(conn: &Connection, project: i64) -> rusqlite::Result<Vec<Check>> {
    conn.prepare(&format!(
        "SELECT {COLUMNS} FROM checks WHERE project_id = ?1"
    ))?
    .query_map([project], check)?
    .collect()
}

pub fn list(conn: &Connection, project: i64, now: i64) -> rusqlite::Result<Vec<Listed>> {
    let sql = format!(
        "SELECT {COLUMNS}, EXISTS (SELECT 1 FROM check_channels WHERE check_id = checks.id) \
         FROM checks WHERE project_id = ?1"
    );
    let mut listed = conn
        .prepare(&sql)?
        .query_map([project], |row| {
            Ok(Listed {
                check: check(row)?,
                has_channel: row.get(COLUMN_COUNT)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    listed.sort_by(|left, right| sort_key(&left.check, now).cmp(&sort_key(&right.check, now)));
    Ok(listed)
}

fn sort_key(check: &Check, now: i64) -> (bool, &str) {
    let subject = &check.subject;
    let bad = Status::of(&subject.times, subject.paused, now).is_bad();
    (!bad, &check.name)
}

pub fn find(conn: &Connection, user: i64, id: i64) -> rusqlite::Result<Option<Check>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM checks WHERE id = ?1 AND EXISTS \
         (SELECT 1 FROM projects WHERE projects.id = checks.project_id AND projects.user_id = ?2)"
    );
    conn.query_row(&sql, [id, user], check).optional()
}

pub fn id_of(conn: &Connection, uuid: Uuid) -> rusqlite::Result<Option<i64>> {
    conn.prepare("SELECT id FROM checks WHERE uuid = ?1")?
        .query_row([uuid.into_bytes()], |row| row.get(0))
        .optional()
}

pub fn add(
    conn: &mut Connection,
    project: i64,
    name: &str,
    plan: &Plan,
) -> rusqlite::Result<Saved> {
    let transaction = conn.transaction()?;
    if let Some(refused) = refusal(&transaction, project, name)? {
        return Ok(refused);
    }
    let id = insert(&transaction, (project, name), plan)?;
    transaction.execute(
        "INSERT INTO check_channels (check_id, channel_id) \
         SELECT ?1, id FROM channels WHERE project_id = ?2",
        [id, project],
    )?;
    transaction.commit()?;
    Ok(Saved::Id(id))
}

fn refusal(conn: &Connection, project: i64, name: &str) -> rusqlite::Result<Option<Saved>> {
    let (exists, count): (bool, i64) = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1), \
         (SELECT count(*) FROM checks WHERE project_id = ?1)",
        [project],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if !exists {
        return Ok(Some(Saved::Gone));
    }
    if named(conn, project, name)?.is_some() {
        return Ok(Some(Saved::NameTaken));
    }
    Ok((count >= MAX_PER_PROJECT).then_some(Saved::TooMany))
}

fn named(conn: &Connection, project: i64, name: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM checks WHERE project_id = ?1 AND name = ?2",
        params![project, name],
        |row| row.get(0),
    )
    .optional()
}

fn insert(conn: &Connection, (project, name): (i64, &str), plan: &Plan) -> rusqlite::Result<i64> {
    let schedule = schedule_columns(&plan.schedule);
    conn.execute(
        "INSERT INTO checks (project_id, name, uuid, by_cron, every, cron, zone, grace, run_limit) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            project,
            name,
            Uuid::new_v4().into_bytes(),
            schedule.by_cron,
            schedule.every,
            schedule.cron,
            schedule.zone,
            plan.grace,
            plan.run_limit
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn edit(
    conn: &mut Connection,
    id: i64,
    (name, plan): (&str, &Plan),
    now: i64,
) -> rusqlite::Result<Saved> {
    let transaction = conn.transaction()?;
    let Some(check) = load(&transaction, id)? else {
        return Ok(Saved::Gone);
    };
    if named(&transaction, check.project_id, name)?.is_some_and(|other| other != id) {
        return Ok(Saved::NameTaken);
    }
    if check.subject.plan != *plan {
        let outcome = events::edit(&check.subject, plan.clone(), now);
        apply(&transaction, id, &outcome, now)?;
        save_plan(&transaction, id, &outcome.subject.plan)?;
    }
    transaction.execute(
        "UPDATE checks SET name = ?2 WHERE id = ?1 AND name <> ?2",
        params![id, name],
    )?;
    transaction.commit()?;
    Ok(Saved::Id(id))
}

fn save_plan(conn: &Connection, id: i64, plan: &Plan) -> rusqlite::Result<()> {
    let schedule = schedule_columns(&plan.schedule);
    conn.execute(
        "UPDATE checks SET by_cron = ?2, every = ?3, cron = ?4, zone = ?5, grace = ?6, \
         run_limit = ?7 WHERE id = ?1",
        params![
            id,
            schedule.by_cron,
            schedule.every,
            schedule.cron,
            schedule.zone,
            plan.grace,
            plan.run_limit
        ],
    )?;
    Ok(())
}

fn apply(conn: &Connection, id: i64, outcome: &Outcome, now: i64) -> rusqlite::Result<()> {
    save_state(conn, id, &outcome.subject)?;
    deliveries::queue(conn, id, &outcome.notify, now)
}

fn save_state(conn: &Connection, id: i64, subject: &Subject) -> rusqlite::Result<()> {
    let times = &subject.times;
    conn.prepare(
        "UPDATE checks SET paused = ?2, last_at = ?3, ended_at = ?4, failed = ?5, \
         started_at = ?6, open_since = ?7, due_at = ?8, deadline_at = ?9, alerted = ?10 \
         WHERE id = ?1",
    )?
    .execute(params![
        id,
        subject.paused,
        times.last_at,
        times.ended_at,
        times.failed,
        times.started_at,
        times.open_since,
        times.due_at,
        times.deadline_at,
        times.alerted
    ])?;
    Ok(())
}

pub fn renew(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE checks SET uuid = ?2 WHERE id = ?1",
        params![id, Uuid::new_v4().into_bytes()],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM checks WHERE id = ?1", [id])?;
    Ok(())
}

pub fn change(
    conn: &mut Connection,
    id: i64,
    event: impl FnOnce(&Subject) -> Outcome,
    now: i64,
) -> rusqlite::Result<bool> {
    let transaction = conn.transaction()?;
    let Some(check) = load(&transaction, id)? else {
        return Ok(false);
    };
    apply(&transaction, id, &event(&check.subject), now)?;
    transaction.commit()?;
    Ok(true)
}

pub fn pause(conn: &mut Connection, id: i64, now: i64) -> rusqlite::Result<bool> {
    let transaction = conn.transaction()?;
    let Some(check) = load(&transaction, id)? else {
        return Ok(false);
    };
    let unsent_trouble = deliveries::has_trouble_everywhere(&transaction, id)?;
    deliveries::delete_of_check(&transaction, id)?;
    let outcome = events::pause(&check.subject, unsent_trouble);
    apply(&transaction, id, &outcome, now)?;
    transaction.commit()?;
    Ok(true)
}

pub fn report(
    conn: &mut Connection,
    id: i64,
    signal: Signal,
    now: i64,
) -> rusqlite::Result<Option<Reported>> {
    let transaction = conn.transaction()?;
    let Some(check) = load(&transaction, id)? else {
        return Ok(None);
    };
    let outcome = events::report(&check.subject, signal.kind, now);
    apply(&transaction, id, &outcome, now)?;
    let reported = match signal.kind {
        ReportKind::Start => Reported::Start,
        ReportKind::Done | ReportKind::Fail => {
            let new = NewReport {
                check_id: id,
                at: now,
                failed: signal.kind == ReportKind::Fail,
                exit_code: signal.exit_code,
                took: outcome.took,
                log_state: if signal.body_follows {
                    LogState::CutOff
                } else {
                    LogState::Complete
                },
            };
            Reported::End(reports::add(&transaction, &new)?)
        }
    };
    transaction.commit()?;
    Ok(Some(reported))
}

pub fn next_deadline(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.prepare(
        "SELECT deadline_at FROM checks \
         WHERE alerted = 0 AND paused = 0 AND deadline_at IS NOT NULL \
         ORDER BY deadline_at LIMIT 1",
    )?
    .query_row([], |row| row.get(0))
    .optional()
}

pub fn tick(conn: &mut Connection, now: i64, limit: usize) -> rusqlite::Result<usize> {
    let transaction = conn.transaction()?;
    let due = due(&transaction, now, limit)?;
    for check in &due {
        let outcome = events::tick(&check.subject, now);
        apply(&transaction, check.id, &outcome, now)?;
    }
    transaction.commit()?;
    Ok(due.len())
}

fn due(conn: &Connection, now: i64, limit: usize) -> rusqlite::Result<Vec<Check>> {
    conn.prepare(&format!(
        "SELECT {COLUMNS} FROM checks \
         WHERE alerted = 0 AND paused = 0 AND deadline_at IS NOT NULL AND deadline_at <= ?1 \
         ORDER BY deadline_at LIMIT ?2"
    ))?
    .query_map(params![now, limit as i64], check)?
    .collect()
}

pub fn restart(conn: &mut Connection, now: i64, clock_moved: i64) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    let all = transaction
        .prepare(&format!("SELECT {COLUMNS} FROM checks"))?
        .query_map([], check)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for check in all {
        let outcome = events::jump(&check.subject, now);
        if outcome.subject != check.subject {
            save_state(&transaction, check.id, &outcome.subject)?;
        }
    }
    deliveries::shift(&transaction, (clock_moved, now))?;
    transaction.commit()
}
