use rusqlite::{Connection, OptionalExtension, Row, params};

pub const MAX_PER_USER: i64 = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub token: String,
    pub origin: String,
}

pub struct NewDevice<'a> {
    pub user_id: i64,
    pub name: &'a str,
    pub token: &'a str,
    pub origin: &'a str,
    pub now: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Device(i64),
    NameTaken,
    TooMany,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Renamed {
    Done,
    NameTaken,
    Missing,
}

pub fn add(conn: &mut Connection, new: &NewDevice) -> rusqlite::Result<Added> {
    let transaction = conn.transaction()?;
    if named(&transaction, new.user_id, new.name)?.is_some() {
        return Ok(Added::NameTaken);
    }
    if count(&transaction, new.user_id)? >= MAX_PER_USER {
        return Ok(Added::TooMany);
    }
    transaction.execute(
        "INSERT INTO devices (user_id, name, token, origin, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![new.user_id, new.name, new.token, new.origin, new.now],
    )?;
    let id = transaction.last_insert_rowid();
    transaction.commit()?;
    Ok(Added::Device(id))
}

fn named(conn: &Connection, user_id: i64, name: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM devices WHERE user_id = ?1 AND name = ?2",
        params![user_id, name],
        |row| row.get(0),
    )
    .optional()
}

fn count(conn: &Connection, user_id: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM devices WHERE user_id = ?1",
        [user_id],
        |row| row.get(0),
    )
}

fn device(row: &Row) -> rusqlite::Result<Device> {
    Ok(Device {
        id: row.get(0)?,
        name: row.get(1)?,
        token: row.get(2)?,
        origin: row.get(3)?,
    })
}

pub fn list(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<Device>> {
    conn.prepare("SELECT id, name, token, origin FROM devices WHERE user_id = ?1 ORDER BY id")?
        .query_map([user_id], device)?
        .collect()
}

pub fn find(conn: &Connection, user_id: i64, id: i64) -> rusqlite::Result<Option<Device>> {
    conn.query_row(
        "SELECT id, name, token, origin FROM devices WHERE user_id = ?1 AND id = ?2",
        [user_id, id],
        device,
    )
    .optional()
}

pub fn rename(
    conn: &mut Connection,
    user_id: i64,
    id: i64,
    name: &str,
) -> rusqlite::Result<Renamed> {
    let transaction = conn.transaction()?;
    if named(&transaction, user_id, name)?.is_some_and(|owner| owner != id) {
        return Ok(Renamed::NameTaken);
    }
    let changed = transaction.execute(
        "UPDATE devices SET name = ?3 WHERE user_id = ?1 AND id = ?2",
        params![user_id, id, name],
    )?;
    transaction.commit()?;
    if changed == 0 {
        return Ok(Renamed::Missing);
    }
    Ok(Renamed::Done)
}

pub fn delete(conn: &Connection, user_id: i64, id: i64) -> rusqlite::Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM devices WHERE user_id = ?1 AND id = ?2",
        [user_id, id],
    )?;
    Ok(deleted > 0)
}

pub fn active_tokens(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    conn.prepare(
        "SELECT devices.token, devices.id FROM devices
         JOIN users ON users.id = devices.user_id
         WHERE users.disabled_at IS NULL",
    )?
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}
