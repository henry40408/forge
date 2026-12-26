use super::{Saved, invalid};
use rusqlite::{Connection, OptionalExtension, Row as SqlRow, params};
use ui::Lang;

pub const MAX_PER_PROJECT: i64 = 10;

const STATUS_BASE: i64 = 1000;
const REFUSED_BASE: i64 = 2000;

pub(super) const COLUMNS: &str = "channels.id, channels.project_id, channels.name, channels.kind, \
     channels.target, channels.lang, channels.problem";
pub(super) const COLUMN_COUNT: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i64)]
pub enum Service {
    Ntfy = 1,
    Pushover = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NoAnswer,
    Certificate,
    Status(u16),
    Refused(u16),
    GaveUp,
}

impl Problem {
    pub fn code(self) -> i64 {
        match self {
            Problem::NoAnswer => 1,
            Problem::Certificate => 2,
            Problem::GaveUp => 3,
            Problem::Status(status) => STATUS_BASE + i64::from(status),
            Problem::Refused(status) => REFUSED_BASE + i64::from(status),
        }
    }

    pub fn from_code(code: i64) -> Option<Problem> {
        let status = u16::try_from(code % STATUS_BASE).ok()?;
        match (code, code / STATUS_BASE * STATUS_BASE) {
            (1, _) => Some(Problem::NoAnswer),
            (2, _) => Some(Problem::Certificate),
            (3, _) => Some(Problem::GaveUp),
            (_, STATUS_BASE) => Some(Problem::Status(status)),
            (_, REFUSED_BASE) => Some(Problem::Refused(status)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub service: Service,
    pub target: String,
    pub lang: Lang,
    pub problem: Option<Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub channel: Channel,
    pub checks: i64,
    pub waiting: i64,
}

pub struct NewChannel<'a> {
    pub project_id: i64,
    pub name: &'a str,
    pub service: Service,
    pub target: &'a str,
    pub lang: Lang,
    pub enable_everywhere: bool,
}

pub(super) fn channel(row: &SqlRow) -> rusqlite::Result<Channel> {
    Ok(Channel {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        service: service(3, row.get(3)?)?,
        target: row.get(4)?,
        lang: lang(5, row.get(5)?)?,
        problem: row.get::<_, Option<i64>>(6)?.and_then(Problem::from_code),
    })
}

fn service(column: usize, value: i64) -> rusqlite::Result<Service> {
    match value {
        1 => Ok(Service::Ntfy),
        2 => Ok(Service::Pushover),
        _ => Err(invalid(column, value)),
    }
}

fn lang(column: usize, value: i64) -> rusqlite::Result<Lang> {
    match value {
        1 => Ok(Lang::En),
        2 => Ok(Lang::ZhHant),
        _ => Err(invalid(column, value)),
    }
}

fn lang_code(lang: Lang) -> i64 {
    match lang {
        Lang::En => 1,
        Lang::ZhHant => 2,
    }
}

pub fn rows(conn: &Connection, project: i64) -> rusqlite::Result<Vec<Row>> {
    let sql = format!(
        "SELECT {COLUMNS}, \
         (SELECT count(*) FROM check_channels WHERE channel_id = channels.id), \
         (SELECT count(*) FROM deliveries WHERE channel_id = channels.id) \
         FROM channels WHERE project_id = ?1"
    );
    let mut rows = conn
        .prepare(&sql)?
        .query_map([project], |row| {
            Ok(Row {
                channel: channel(row)?,
                checks: row.get(COLUMN_COUNT)?,
                waiting: row.get(COLUMN_COUNT + 1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.sort_by(|left, right| sort_key(&left.channel).cmp(&sort_key(&right.channel)));
    Ok(rows)
}

fn sort_key(channel: &Channel) -> (bool, &str) {
    (channel.problem.is_none(), &channel.name)
}

pub fn find(conn: &Connection, user: i64, id: i64) -> rusqlite::Result<Option<Channel>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM channels JOIN projects ON projects.id = channels.project_id \
         WHERE channels.id = ?1 AND projects.user_id = ?2"
    );
    conn.query_row(&sql, [id, user], channel).optional()
}

pub fn owner(conn: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT projects.user_id FROM channels \
         JOIN projects ON projects.id = channels.project_id WHERE channels.id = ?1",
        [id],
        |row| row.get(0),
    )
    .optional()
}

pub fn sendable(conn: &Connection, id: i64) -> rusqlite::Result<Option<Channel>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM channels JOIN projects ON projects.id = channels.project_id \
         JOIN users ON users.id = projects.user_id \
         WHERE channels.id = ?1 AND users.disabled_at IS NULL"
    );
    conn.query_row(&sql, [id], channel).optional()
}

pub fn add(conn: &mut Connection, channel: &NewChannel) -> rusqlite::Result<Saved> {
    let transaction = conn.transaction()?;
    if let Some(refused) = refusal(&transaction, channel)? {
        return Ok(refused);
    }
    let id = insert(&transaction, channel)?;
    if channel.enable_everywhere {
        transaction.execute(
            "INSERT INTO check_channels (check_id, channel_id) \
             SELECT id, ?2 FROM checks WHERE project_id = ?1",
            [channel.project_id, id],
        )?;
    }
    transaction.commit()?;
    Ok(Saved::Id(id))
}

fn refusal(conn: &Connection, channel: &NewChannel) -> rusqlite::Result<Option<Saved>> {
    let (exists, taken, count): (bool, bool, i64) = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1), \
         EXISTS (SELECT 1 FROM channels WHERE project_id = ?1 AND name = ?2), \
         (SELECT count(*) FROM channels WHERE project_id = ?1)",
        params![channel.project_id, channel.name],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if !exists {
        return Ok(Some(Saved::Gone));
    }
    if taken {
        return Ok(Some(Saved::NameTaken));
    }
    Ok((count >= MAX_PER_PROJECT).then_some(Saved::TooMany))
}

fn insert(conn: &Connection, channel: &NewChannel) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO channels (project_id, name, kind, target, lang) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            channel.project_id,
            channel.name,
            channel.service as i64,
            channel.target,
            lang_code(channel.lang)
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM channels WHERE id = ?1", [id])?;
    Ok(())
}

pub fn set_problem(
    conn: &Connection,
    id: i64,
    problem: Option<Problem>,
    now: i64,
) -> rusqlite::Result<()> {
    let code = problem.map(Problem::code);
    conn.execute(
        "UPDATE channels SET problem = ?2, problem_at = ?3 WHERE id = ?1 AND problem IS NOT ?2",
        params![id, code, code.map(|_| now)],
    )?;
    Ok(())
}

pub fn enabled(conn: &Connection, check: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare("SELECT channel_id FROM check_channels WHERE check_id = ?1 ORDER BY channel_id")?
        .query_map([check], |row| row.get(0))?
        .collect()
}

pub fn enable_only(conn: &mut Connection, check: i64, channels: &[i64]) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    for channel in enabled(&transaction, check)? {
        if channels.contains(&channel) {
            continue;
        }
        transaction.execute(
            "DELETE FROM check_channels WHERE check_id = ?1 AND channel_id = ?2",
            [check, channel],
        )?;
    }
    for channel in channels {
        transaction.execute(
            "INSERT OR IGNORE INTO check_channels (check_id, channel_id) \
             SELECT checks.id, channels.id FROM checks \
             JOIN channels ON channels.project_id = checks.project_id \
             WHERE checks.id = ?1 AND channels.id = ?2",
            [check, *channel],
        )?;
    }
    transaction.execute(
        "DELETE FROM deliveries WHERE check_id = ?1 AND channel_id NOT IN \
         (SELECT channel_id FROM check_channels WHERE check_id = ?1)",
        [check],
    )?;
    transaction.commit()
}
