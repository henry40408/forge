use super::invalid;
use rusqlite::{Connection, OptionalExtension, Row, params};

pub const KEEP: i64 = 100;
pub const PAGE: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum LogState {
    Complete = 0,
    TooLarge = 1,
    CutOff = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: i64,
    pub at: i64,
    pub failed: bool,
    pub exit_code: Option<u8>,
    pub took: Option<i64>,
    pub log: Vec<u8>,
    pub log_state: LogState,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub reports: Vec<Report>,
    pub older: Option<i64>,
}

pub(super) struct NewReport {
    pub check_id: i64,
    pub at: i64,
    pub failed: bool,
    pub exit_code: Option<u8>,
    pub took: Option<i64>,
    pub log_state: LogState,
}

pub(super) fn add(conn: &Connection, new: &NewReport) -> rusqlite::Result<i64> {
    conn.prepare(
        "INSERT INTO reports (check_id, at, failed, took, log_state, exit_code) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        new.check_id,
        new.at,
        new.failed,
        new.took,
        new.log_state as i64,
        new.exit_code
    ])?;
    let id = conn.last_insert_rowid();
    conn.prepare(
        "DELETE FROM reports WHERE check_id = ?1 AND id <= \
         (SELECT id FROM reports WHERE check_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
    )?
    .execute([new.check_id, KEEP])?;
    Ok(id)
}

pub fn page(conn: &Connection, check: i64, before: Option<i64>) -> rusqlite::Result<Page> {
    let mut reports = conn
        .prepare(
            "SELECT id, at, failed, took, log, log_state, exit_code FROM reports \
             WHERE check_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3",
        )?
        .query_map(
            params![check, before.unwrap_or(i64::MAX), PAGE as i64 + 1],
            report,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let has_older = reports.len() > PAGE;
    reports.truncate(PAGE);
    let older = reports.last().filter(|_| has_older).map(|last| last.id);
    Ok(Page { reports, older })
}

fn report(row: &Row) -> rusqlite::Result<Report> {
    Ok(Report {
        id: row.get(0)?,
        at: row.get(1)?,
        failed: row.get(2)?,
        took: row.get(3)?,
        log: row.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
        log_state: log_state(5, row.get(5)?)?,
        exit_code: row.get(6)?,
    })
}

fn log_state(column: usize, value: i64) -> rusqlite::Result<LogState> {
    match value {
        0 => Ok(LogState::Complete),
        1 => Ok(LogState::TooLarge),
        2 => Ok(LogState::CutOff),
        _ => Err(invalid(column, value)),
    }
}

pub fn is_of(conn: &Connection, report: i64, check: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT 1 FROM reports WHERE id = ?1 AND check_id = ?2",
        [report, check],
        |_| Ok(()),
    )
    .optional()
    .map(|found| found.is_some())
}

pub fn add_log(
    conn: &Connection,
    report: i64,
    log: &[u8],
    state: LogState,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE reports SET log = ?2, log_state = ?3 WHERE id = ?1",
        params![report, (!log.is_empty()).then_some(log), state as i64],
    )?;
    Ok(())
}

pub fn delete_orphans(conn: &Connection, limit: usize) -> rusqlite::Result<bool> {
    let Some(check) = deleted_check(conn)? else {
        return Ok(false);
    };
    let deleted = conn
        .prepare(
            "DELETE FROM reports WHERE id IN \
             (SELECT id FROM reports WHERE check_id = ?1 LIMIT ?2)",
        )?
        .execute(params![check, limit as i64])?;
    if deleted < limit {
        conn.prepare("DELETE FROM deleted_checks WHERE id = ?1")?
            .execute([check])?;
    }
    Ok(true)
}

fn deleted_check(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.prepare("SELECT id FROM deleted_checks LIMIT 1")?
        .query_row([], |row| row.get(0))
        .optional()
}
