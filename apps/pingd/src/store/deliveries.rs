use super::channels::{self, Channel, Service};
use super::invalid;
use super::settings::{self, Settings};
use crate::checks::Event;
use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub id: i64,
    pub channel_id: i64,
    pub check_id: i64,
    pub user_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentPair {
    pub check_id: i64,
    pub channel_id: i64,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Letter {
    pub id: i64,
    pub check_id: i64,
    pub event: Event,
    pub at: i64,
    pub project: String,
    pub check: String,
    pub channel: Channel,
    pub settings: Settings,
}

pub fn queue(conn: &Connection, check: i64, events: &[Event], now: i64) -> rusqlite::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    if owner_is_disabled(conn, check)? {
        return delete_of_check(conn, check);
    }
    for channel in channels::enabled(conn, check)? {
        for event in events {
            queue_for_pair(conn, (check, channel), *event, now)?;
        }
    }
    Ok(())
}

fn owner_is_disabled(conn: &Connection, check: i64) -> rusqlite::Result<bool> {
    conn.prepare(
        "SELECT users.disabled_at IS NOT NULL FROM checks \
         JOIN projects ON projects.id = checks.project_id \
         JOIN users ON users.id = projects.user_id WHERE checks.id = ?1",
    )?
    .query_row([check], |row| row.get(0))
    .optional()
    .map(|disabled| disabled.unwrap_or(false))
}

fn queue_for_pair(
    conn: &Connection,
    (check, channel): (i64, i64),
    event: Event,
    now: i64,
) -> rusqlite::Result<()> {
    let ids = conn
        .prepare("SELECT id FROM deliveries WHERE check_id = ?1 AND channel_id = ?2 ORDER BY id")?
        .query_map([check, channel], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let [older, .., newer] = ids[..] else {
        conn.prepare(
            "INSERT INTO deliveries (channel_id, check_id, event, at) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![channel, check, event as i64, now])?;
        return Ok(());
    };
    delete(conn, newer)?;
    conn.prepare("UPDATE deliveries SET event = ?2, at = ?3, refused = 0 WHERE id = ?1")?
        .execute(params![older, event as i64, now])?;
    Ok(())
}

pub fn waiting(conn: &Connection, service: Service) -> rusqlite::Result<Vec<Waiting>> {
    conn.prepare(
        "SELECT deliveries.id, deliveries.channel_id, deliveries.check_id, projects.user_id \
         FROM deliveries \
         JOIN channels ON channels.id = deliveries.channel_id \
         JOIN projects ON projects.id = channels.project_id \
         WHERE channels.kind = ?1 AND deliveries.refused = 0 \
         AND NOT EXISTS (SELECT 1 FROM deliveries AS older \
         WHERE older.check_id = deliveries.check_id AND older.channel_id = deliveries.channel_id \
         AND older.id < deliveries.id AND older.refused = 1) \
         ORDER BY deliveries.id",
    )?
    .query_map([service as i64], |row| {
        Ok(Waiting {
            id: row.get(0)?,
            channel_id: row.get(1)?,
            check_id: row.get(2)?,
            user_id: row.get(3)?,
        })
    })?
    .collect()
}

pub fn letter(conn: &Connection, id: i64) -> rusqlite::Result<Option<Letter>> {
    let settings = settings::load(conn)?;
    let sql = format!(
        "SELECT {}, deliveries.id, deliveries.check_id, deliveries.event, deliveries.at, \
         projects.name, checks.name FROM deliveries \
         JOIN channels ON channels.id = deliveries.channel_id \
         JOIN checks ON checks.id = deliveries.check_id \
         JOIN projects ON projects.id = checks.project_id \
         WHERE deliveries.id = ?1",
        channels::COLUMNS
    );
    conn.prepare(&sql)?
        .query_row([id], |row| read_letter(row, settings))
        .optional()
}

fn read_letter(row: &Row, settings: Settings) -> rusqlite::Result<Letter> {
    let first = channels::COLUMN_COUNT;
    Ok(Letter {
        channel: channels::channel(row)?,
        id: row.get(first)?,
        check_id: row.get(first + 1)?,
        event: event(first + 2, row.get(first + 2)?)?,
        at: row.get(first + 3)?,
        project: row.get(first + 4)?,
        check: row.get(first + 5)?,
        settings,
    })
}

fn event(column: usize, value: i64) -> rusqlite::Result<Event> {
    match value {
        1 => Ok(Event::Late),
        2 => Ok(Event::RanLong),
        3 => Ok(Event::Failed),
        4 => Ok(Event::Recovered),
        _ => Err(invalid(column, value)),
    }
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.prepare("DELETE FROM deliveries WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

pub fn delivered(conn: &mut Connection, row: &Waiting, sent_at: i64) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    transaction
        .prepare("UPDATE check_channels SET sent_at = ?3 WHERE check_id = ?1 AND channel_id = ?2")?
        .execute([row.check_id, row.channel_id, sent_at])?;
    delete(&transaction, row.id)?;
    accept(&transaction, row.channel_id, sent_at)?;
    transaction.commit()
}

pub fn tested(conn: &mut Connection, channel: i64, now: i64) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    accept(&transaction, channel, now)?;
    transaction.commit()
}

fn accept(conn: &Connection, channel: i64, now: i64) -> rusqlite::Result<()> {
    conn.prepare("UPDATE deliveries SET refused = 0 WHERE channel_id = ?1 AND refused = 1")?
        .execute([channel])?;
    channels::set_problem(conn, channel, None, now)
}

pub fn refuse(conn: &Connection, id: i64, at: i64) -> rusqlite::Result<()> {
    conn.prepare("UPDATE deliveries SET refused = 1 WHERE id = ?1 AND at = ?2")?
        .execute([id, at])?;
    Ok(())
}

pub fn forgive(conn: &Connection, service: Service) -> rusqlite::Result<()> {
    conn.prepare(
        "UPDATE deliveries SET refused = 0 \
         WHERE channel_id IN (SELECT id FROM channels WHERE kind = ?1) AND refused = 1",
    )?
    .execute([service as i64])?;
    Ok(())
}

pub fn refused_channels(conn: &Connection, service: Service) -> rusqlite::Result<Vec<i64>> {
    conn.prepare(
        "SELECT id FROM channels WHERE kind = ?1 AND EXISTS (SELECT 1 FROM deliveries \
         WHERE deliveries.channel_id = channels.id AND deliveries.refused = 1)",
    )?
    .query_map([service as i64], |row| row.get(0))?
    .collect()
}

pub fn sent_after(
    conn: &Connection,
    service: Service,
    after: i64,
) -> rusqlite::Result<Vec<SentPair>> {
    conn.prepare(
        "SELECT check_channels.check_id, check_channels.channel_id, check_channels.sent_at \
         FROM channels JOIN check_channels ON check_channels.channel_id = channels.id \
         WHERE channels.kind = ?1 AND check_channels.sent_at > ?2",
    )?
    .query_map([service as i64, after], |row| {
        Ok(SentPair {
            check_id: row.get(0)?,
            channel_id: row.get(1)?,
            at: row.get(2)?,
        })
    })?
    .collect()
}

pub(super) fn has_trouble_everywhere(conn: &Connection, check: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM check_channels WHERE check_id = ?1) \
         AND NOT EXISTS (SELECT 1 FROM check_channels AS enabled WHERE enabled.check_id = ?1 \
         AND (SELECT min(deliveries.event <> ?2) FROM deliveries WHERE deliveries.check_id = ?1 \
         AND deliveries.channel_id = enabled.channel_id) IS NOT 1)",
        [check, Event::Recovered as i64],
        |row| row.get(0),
    )
}

pub(super) fn delete_of_check(conn: &Connection, check: i64) -> rusqlite::Result<()> {
    conn.prepare("DELETE FROM deliveries WHERE check_id = ?1")?
        .execute([check])?;
    Ok(())
}

pub(super) fn shift(conn: &Connection, (moved, now): (i64, i64)) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE deliveries SET at = min(at + ?1, ?2) WHERE ?1 <> 0 OR at > ?2",
        [moved, now],
    )?;
    Ok(())
}

pub fn delete_older(conn: &Connection, before: i64) -> rusqlite::Result<Vec<i64>> {
    let mut channels = conn
        .prepare("DELETE FROM deliveries WHERE at < ?1 RETURNING channel_id")?
        .query_map([before], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    channels.sort_unstable();
    channels.dedup();
    Ok(channels)
}

pub fn delete_for_disabled_users(conn: &Connection) -> rusqlite::Result<()> {
    conn.prepare(
        "DELETE FROM deliveries WHERE check_id IN ( \
         SELECT checks.id FROM users \
         CROSS JOIN projects ON projects.user_id = users.id \
         CROSS JOIN checks ON checks.project_id = projects.id \
         WHERE users.disabled_at IS NOT NULL)",
    )?
    .execute([])?;
    Ok(())
}
