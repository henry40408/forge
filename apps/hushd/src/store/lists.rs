use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub etag: Option<String>,
    pub fetched_at: i64,
    pub attempted_at: i64,
    pub failed: bool,
    pub rules: i64,
    pub skipped: i64,
}

pub struct Content<'a> {
    pub body: &'a [u8],
    pub etag: Option<&'a str>,
    pub rules: i64,
    pub skipped: i64,
    pub now: i64,
}

fn list(row: &Row) -> rusqlite::Result<List> {
    Ok(List {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        etag: row.get(3)?,
        fetched_at: row.get(4)?,
        attempted_at: row.get(5)?,
        failed: row.get(6)?,
        rules: row.get(7)?,
        skipped: row.get(8)?,
    })
}

pub fn all(conn: &Connection) -> rusqlite::Result<Vec<List>> {
    conn.prepare(
        "SELECT id, name, url, etag, fetched_at, attempted_at, failed, rules, skipped
         FROM lists ORDER BY id",
    )?
    .query_map([], list)?
    .collect()
}

pub fn body(conn: &Connection, id: i64) -> rusqlite::Result<Option<Vec<u8>>> {
    conn.query_row(
        "SELECT body FROM list_bodies WHERE list_id = ?1",
        [id],
        |row| row.get(0),
    )
    .optional()
}

pub fn add(
    conn: &mut Connection,
    name: &str,
    url: &str,
    content: &Content,
) -> rusqlite::Result<i64> {
    let transaction = conn.transaction()?;
    transaction.execute(
        "INSERT INTO lists (name, url, etag, fetched_at, attempted_at, rules, skipped)
         VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6)",
        params![
            name,
            url,
            content.etag,
            content.now,
            content.rules,
            content.skipped
        ],
    )?;
    let id = transaction.last_insert_rowid();
    store_body(&transaction, id, content.body)?;
    transaction.commit()?;
    Ok(id)
}

fn store_body(conn: &Connection, id: i64, body: &[u8]) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO list_bodies (list_id, body) VALUES (?1, ?2)
         ON CONFLICT (list_id) DO UPDATE SET body = excluded.body",
        params![id, body],
    )?;
    Ok(())
}

pub fn store_content(conn: &mut Connection, id: i64, content: &Content) -> rusqlite::Result<bool> {
    let transaction = conn.transaction()?;
    let updated = transaction.execute(
        "UPDATE lists SET etag = ?2, fetched_at = ?3, attempted_at = ?3, failed = 0,
         rules = ?4, skipped = ?5 WHERE id = ?1",
        params![
            id,
            content.etag,
            content.now,
            content.rules,
            content.skipped
        ],
    )?;
    if updated == 0 {
        return Ok(false);
    }
    store_body(&transaction, id, content.body)?;
    transaction.commit()?;
    Ok(true)
}

pub fn mark_unchanged(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE lists SET fetched_at = ?2, attempted_at = ?2, failed = 0 WHERE id = ?1",
        [id, now],
    )?;
    Ok(())
}

pub fn mark_failed(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE lists SET attempted_at = ?2, failed = 1 WHERE id = ?1",
        [id, now],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<Option<String>> {
    let name = conn
        .query_row("SELECT name FROM lists WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    conn.execute("DELETE FROM lists WHERE id = ?1", [id])?;
    Ok(name)
}
