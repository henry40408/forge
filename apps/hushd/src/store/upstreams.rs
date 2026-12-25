use crate::dns::upstream::address::Address;
use rusqlite::{Connection, OptionalExtension, params};

pub const MAX_UPSTREAMS: i64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: i64,
    pub address: Address,
}

#[derive(Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Added {
    Upstream(i64),
    AlreadyAdded,
    TooMany,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

pub fn all(conn: &Connection) -> rusqlite::Result<Vec<Row>> {
    let mut statement = conn.prepare("SELECT id, address FROM upstreams ORDER BY position")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.filter_map(|row| row.map(parsed).transpose()).collect()
}

fn parsed((id, address): (i64, String)) -> Option<Row> {
    let address = Address::parse(&address)?;
    Some(Row { id, address })
}

pub fn add(conn: &mut Connection, address: &Address) -> rusqlite::Result<Added> {
    let address = address.to_string();
    let transaction = conn.transaction()?;
    let (taken, count): (bool, i64) = transaction.query_row(
        "SELECT coalesce(max(address = ?1), 0), count(*) FROM upstreams",
        [&address],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if taken {
        return Ok(Added::AlreadyAdded);
    }
    if count >= MAX_UPSTREAMS {
        return Ok(Added::TooMany);
    }
    transaction.execute(
        "INSERT INTO upstreams (position, address)
         SELECT coalesce(max(position), 0) + 1, ?1 FROM upstreams",
        [&address],
    )?;
    let id = transaction.last_insert_rowid();
    transaction.commit()?;
    Ok(Added::Upstream(id))
}

pub fn move_one(conn: &mut Connection, id: i64, direction: Direction) -> rusqlite::Result<bool> {
    let transaction = conn.transaction()?;
    let Some(from) = position(&transaction, id)? else {
        return Ok(false);
    };
    let Some((other, to)) = neighbour(&transaction, from, direction)? else {
        return Ok(false);
    };
    set_position(&transaction, id, to)?;
    set_position(&transaction, other, from)?;
    transaction.commit()?;
    Ok(true)
}

fn position(conn: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT position FROM upstreams WHERE id = ?1",
        [id],
        |row| row.get(0),
    )
    .optional()
}

fn neighbour(
    conn: &Connection,
    from: i64,
    direction: Direction,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let query = match direction {
        Direction::Up => {
            "SELECT id, position FROM upstreams WHERE position < ?1 ORDER BY position DESC LIMIT 1"
        }
        Direction::Down => {
            "SELECT id, position FROM upstreams WHERE position > ?1 ORDER BY position LIMIT 1"
        }
    };
    conn.query_row(query, [from], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
}

fn set_position(conn: &Connection, id: i64, position: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE upstreams SET position = ?2 WHERE id = ?1",
        params![id, position],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let deleted = conn.execute("DELETE FROM upstreams WHERE id = ?1", [id])?;
    Ok(deleted > 0)
}
