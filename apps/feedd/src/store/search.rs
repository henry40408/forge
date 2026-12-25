use super::candidates::{Scanned, Scanner, scan_sql, shown_site};
use super::home::json_array;
use crate::query::{Query, collapse};
use rusqlite::{Connection, Row, params};
use std::cmp::Reverse;

const FOUND_SQL: &str = scan_sql!("f.user_id = ?1");

const ROWS_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, v.version, a.title, a.published_at, r.article_id IS NOT NULL, coalesce(t.text, '') FROM articles a CROSS JOIN feeds f ON f.id = a.feed_id LEFT JOIN favicons v ON v.feed_id = f.id LEFT JOIN article_texts t ON t.article_id = a.id LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.user_id = ?1 AND a.id IN (SELECT value FROM json_each(?2)) ORDER BY a.published_at DESC, a.id DESC";

pub struct Found {
    pub id: i64,
    pub feed_id: i64,
    pub site: String,
    pub published_at: i64,
    pub is_read: bool,
}

pub struct FoundRow {
    pub id: i64,
    pub feed_id: i64,
    pub site: String,
    pub icon_version: Option<i64>,
    pub title: String,
    pub published_at: i64,
    pub is_read: bool,
    pub text: String,
}

pub fn found(conn: &Connection, user_id: i64, query: &Query) -> rusqlite::Result<Vec<Found>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(FOUND_SQL)?;
    let mut rows = statement.query(params![user_id, query.needs_text()])?;
    let mut scanner = Scanner::default();
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.extend(matching(&scanner.read(row)?, query));
    }
    found.sort_unstable_by_key(|article| Reverse((article.published_at, article.id)));
    Ok(found)
}

fn matching(article: &Scanned, query: &Query) -> Option<Found> {
    query.matches(&article.candidate()).then(|| Found {
        id: article.id,
        feed_id: article.feed_id,
        site: article.site.shown.clone(),
        published_at: article.published_at,
        is_read: article.is_read,
    })
}

pub fn rows(conn: &Connection, user_id: i64, ids: &[i64]) -> rusqlite::Result<Vec<FoundRow>> {
    let mut statement = conn.prepare(ROWS_SQL)?;
    let rows = statement.query_map(params![user_id, json_array(ids)], found_row)?;
    rows.collect()
}

fn found_row(row: &Row) -> rusqlite::Result<FoundRow> {
    Ok(FoundRow {
        id: row.get(0)?,
        feed_id: row.get(1)?,
        site: shown_site(row, 2)?,
        icon_version: row.get(4)?,
        title: collapse(row.get_ref(5)?.as_str()?),
        published_at: row.get(6)?,
        is_read: row.get(7)?,
        text: row.get(8)?,
    })
}
