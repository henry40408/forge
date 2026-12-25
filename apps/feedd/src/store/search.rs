use super::home::json_array;
use crate::html::feed_display_name;
use crate::query::{Candidate, Query, collapse, fold};
use rusqlite::{Connection, Row, params};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

const FOUND_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, a.published_at, r.article_id IS NOT NULL, a.title, CASE WHEN ?2 THEN coalesce(t.text, '') ELSE '' END FROM feeds f JOIN articles a ON a.feed_id = f.id LEFT JOIN article_texts t ON t.article_id = a.id LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.user_id = ?1";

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

struct SiteName {
    shown: String,
    folded: String,
}

pub fn found(conn: &Connection, user_id: i64, query: &Query) -> rusqlite::Result<Vec<Found>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(FOUND_SQL)?;
    let mut rows = statement.query(params![user_id, query.needs_text()])?;
    let mut sites = HashMap::new();
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.extend(matching(row, query, &mut sites)?);
    }
    found.sort_unstable_by_key(|article| Reverse((article.published_at, article.id)));
    Ok(found)
}

fn matching(
    row: &Row,
    query: &Query,
    sites: &mut HashMap<i64, SiteName>,
) -> rusqlite::Result<Option<Found>> {
    let feed_id = row.get(1)?;
    let site = match sites.entry(feed_id) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(site_name(row)?),
    };
    let title = fold(row.get_ref(6)?.as_str()?);
    let text = row.get_ref(7)?.as_str()?.to_ascii_lowercase();
    let candidate = Candidate {
        title: &title,
        site: &site.folded,
        text: &text,
        published_at: row.get(4)?,
        is_read: row.get(5)?,
    };
    if !query.matches(&candidate) {
        return Ok(None);
    }
    Ok(Some(Found {
        id: row.get(0)?,
        feed_id,
        site: site.shown.clone(),
        published_at: candidate.published_at,
        is_read: candidate.is_read,
    }))
}

fn site_name(row: &Row) -> rusqlite::Result<SiteName> {
    let shown = shown_site(row)?;
    let folded = shown.to_ascii_lowercase();
    Ok(SiteName { shown, folded })
}

fn shown_site(row: &Row) -> rusqlite::Result<String> {
    let title = row.get_ref(2)?.as_str()?;
    let url = row.get_ref(3)?.as_str()?;
    Ok(collapse(&feed_display_name(title, url)))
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
        site: shown_site(row)?,
        icon_version: row.get(4)?,
        title: collapse(row.get_ref(5)?.as_str()?),
        published_at: row.get(6)?,
        is_read: row.get(7)?,
        text: row.get(8)?,
    })
}
