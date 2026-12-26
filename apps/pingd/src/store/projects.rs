use super::{Saved, checks};
use crate::checks::status::Status;
use rusqlite::{Connection, OptionalExtension, params};

pub const MAX_PER_USER: i64 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub project: Project,
    pub checks: i64,
    pub health: Health,
    pub undelivered: i64,
    pub has_problem: bool,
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
    fn of(statuses: &[Status]) -> Health {
        let bad = statuses.iter().filter(|status| status.is_bad()).count();
        if bad > 0 {
            return Health::Problems(bad as i64);
        }
        if statuses.is_empty() {
            return Health::NoChecks;
        }
        if statuses.iter().all(|&status| status == Status::Paused) {
            return Health::AllPaused;
        }
        let has_reported = statuses
            .iter()
            .any(|status| matches!(status, Status::Normal | Status::Running));
        if has_reported {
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
        (!left.health.has_problems(), &left.project.name)
            .cmp(&(!right.health.has_problems(), &right.project.name))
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
    let all = checks::of_project(conn, project.id)?;
    let statuses: Vec<Status> = all
        .iter()
        .map(|check| &check.subject)
        .map(|subject| Status::of(&subject.times, subject.paused, now))
        .collect();
    let (undelivered, has_problem) = delivery_trouble(conn, project.id)?;
    Ok(Overview {
        project,
        checks: all.len() as i64,
        health: Health::of(&statuses),
        undelivered,
        has_problem,
    })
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
