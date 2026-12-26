use super::Saved;
use super::checks::{self, Check};
use crate::checks::status::Status;
use rusqlite::{Connection, OptionalExtension, params};

pub const MAX_PER_USER: i64 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub project: Project,
    pub tally: Tally,
    pub bad: Vec<BadCheck>,
    pub undelivered: i64,
    pub has_problem: bool,
}

impl Overview {
    pub fn health(&self) -> Health {
        Health::of(&self.tally)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BadCheck {
    pub check: Check,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub bad: i64,
    pub normal: i64,
    pub not_reported: i64,
    pub paused: i64,
}

impl Tally {
    pub fn total(&self) -> i64 {
        self.bad + self.normal + self.not_reported + self.paused
    }

    fn add(&mut self, status: Status) {
        let count = match status {
            _ if status.is_bad() => &mut self.bad,
            Status::New => &mut self.not_reported,
            Status::Paused => &mut self.paused,
            _ => &mut self.normal,
        };
        *count += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Problems(i64),
    AllPaused,
    Normal,
    NotReported,
    NoChecks,
}

impl Health {
    fn of(tally: &Tally) -> Health {
        if tally.bad > 0 {
            return Health::Problems(tally.bad);
        }
        if tally.total() == 0 {
            return Health::NoChecks;
        }
        if tally.paused == tally.total() {
            return Health::AllPaused;
        }
        if tally.normal > 0 {
            return Health::Normal;
        }
        Health::NotReported
    }

    fn has_problems(self) -> bool {
        matches!(self, Health::Problems(_))
    }
}

pub fn overviews(conn: &Connection, user: i64, now: i64) -> rusqlite::Result<Vec<Overview>> {
    let mut overviews = of_user(conn, user)?
        .into_iter()
        .map(|project| overview(conn, project, now))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    overviews.sort_by(|left, right| {
        (!left.health().has_problems(), &left.project.name)
            .cmp(&(!right.health().has_problems(), &right.project.name))
    });
    Ok(overviews)
}

fn of_user(conn: &Connection, user: i64) -> rusqlite::Result<Vec<Project>> {
    conn.prepare("SELECT id, name FROM projects WHERE user_id = ?1")?
        .query_map([user], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?
        .collect()
}

fn overview(conn: &Connection, project: Project, now: i64) -> rusqlite::Result<Overview> {
    let (tally, bad) = judge(checks::of_project(conn, project.id)?, now);
    let (undelivered, has_problem) = delivery_trouble(conn, project.id)?;
    Ok(Overview {
        project,
        tally,
        bad,
        undelivered,
        has_problem,
    })
}

fn judge(checks: Vec<Check>, now: i64) -> (Tally, Vec<BadCheck>) {
    let mut tally = Tally::default();
    let mut bad = Vec::new();
    for check in checks {
        let subject = &check.subject;
        let status = Status::of(&subject.times, subject.paused, now);
        tally.add(status);
        if status.is_bad() {
            bad.push(BadCheck { check, status });
        }
    }
    bad.sort_by(|left, right| left.check.name.cmp(&right.check.name));
    (tally, bad)
}

fn delivery_trouble(conn: &Connection, project: i64) -> rusqlite::Result<(i64, bool)> {
    conn.prepare(
        "SELECT \
         (SELECT count(*) FROM channels JOIN deliveries ON deliveries.channel_id = channels.id \
          WHERE channels.project_id = ?1 AND channels.problem IS NOT NULL), \
         EXISTS (SELECT 1 FROM channels WHERE project_id = ?1 AND problem IS NOT NULL)",
    )?
    .query_row([project], |row| Ok((row.get(0)?, row.get(1)?)))
}

pub fn find(conn: &Connection, user: i64, id: i64) -> rusqlite::Result<Option<Project>> {
    conn.query_row(
        "SELECT name FROM projects WHERE id = ?1 AND user_id = ?2",
        [id, user],
        |row| {
            Ok(Project {
                id,
                name: row.get(0)?,
            })
        },
    )
    .optional()
}

pub fn add(conn: &mut Connection, user: i64, name: &str) -> rusqlite::Result<Saved> {
    let transaction = conn.transaction()?;
    if named(&transaction, user, name)?.is_some() {
        return Ok(Saved::NameTaken);
    }
    if count(&transaction, user)? >= MAX_PER_USER {
        return Ok(Saved::TooMany);
    }
    transaction.execute(
        "INSERT INTO projects (user_id, name) VALUES (?1, ?2)",
        params![user, name],
    )?;
    let id = transaction.last_insert_rowid();
    transaction.commit()?;
    Ok(Saved::Id(id))
}

pub fn rename(conn: &mut Connection, id: i64, name: &str) -> rusqlite::Result<Saved> {
    let transaction = conn.transaction()?;
    let Some(user) = owner(&transaction, id)? else {
        return Ok(Saved::Gone);
    };
    if named(&transaction, user, name)?.is_some_and(|other| other != id) {
        return Ok(Saved::NameTaken);
    }
    transaction.execute(
        "UPDATE projects SET name = ?2 WHERE id = ?1",
        params![id, name],
    )?;
    transaction.commit()?;
    Ok(Saved::Id(id))
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM projects WHERE id = ?1", [id])?;
    Ok(())
}

fn owner(conn: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT user_id FROM projects WHERE id = ?1", [id], |row| {
        row.get(0)
    })
    .optional()
}

fn named(conn: &Connection, user: i64, name: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM projects WHERE user_id = ?1 AND name = ?2",
        params![user, name],
        |row| row.get(0),
    )
    .optional()
}

fn count(conn: &Connection, user: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM projects WHERE user_id = ?1",
        [user],
        |row| row.get(0),
    )
}
