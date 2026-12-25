use crate::excerpt::searchable_text;
use rusqlite::{Connection, params};

const BATCH_SIZE: i64 = 200;

const INSERT_SQL: &str = "INSERT INTO article_texts (article_id, text) VALUES (?1, ?2)";

const REPLACE_SQL: &str = "INSERT INTO article_texts (article_id, text) VALUES (?1, ?2) ON CONFLICT (article_id) DO UPDATE SET text = excluded.text";

const MISSING_SQL: &str = "SELECT a.id, a.content FROM articles a LEFT JOIN article_texts t ON t.article_id = a.id WHERE t.article_id IS NULL LIMIT ?1";

pub fn insert(conn: &Connection, article_id: i64, content: &str) -> rusqlite::Result<()> {
    conn.execute(INSERT_SQL, params![article_id, searchable_text(content)])?;
    Ok(())
}

pub fn replace(conn: &Connection, article_id: i64, text: &str) -> rusqlite::Result<()> {
    conn.execute(REPLACE_SQL, params![article_id, text])?;
    Ok(())
}

pub fn fill_missing(conn: &mut Connection) -> rusqlite::Result<()> {
    while fill_batch(conn)? > 0 {}
    Ok(())
}

fn fill_batch(conn: &mut Connection) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    let missing = missing_batch(&tx)?;
    for (article_id, content) in &missing {
        insert(&tx, *article_id, content)?;
    }
    tx.commit()?;
    Ok(missing.len())
}

fn missing_batch(conn: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut statement = conn.prepare(MISSING_SQL)?;
    let rows = statement.query_map([BATCH_SIZE], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}
