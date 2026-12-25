use crate::html::feed_display_name;
use crate::query::{Candidate, collapse, fold};
use rusqlite::{Connection, Row};
use std::collections::HashMap;
use std::collections::hash_map::Entry;

macro_rules! scan_sql {
    ($condition:literal) => {
        concat!(
            "SELECT a.id, a.feed_id, f.title, f.url, a.published_at, r.article_id IS NOT NULL, a.title, CASE WHEN ?2 THEN coalesce(t.text, '') ELSE '' END FROM feeds f JOIN articles a ON a.feed_id = f.id LEFT JOIN article_texts t ON t.article_id = a.id LEFT JOIN read_articles r ON r.article_id = a.id WHERE ",
            $condition
        )
    };
}

pub(super) use scan_sql;

const FEED_NAME_SQL: &str = "SELECT title, url FROM feeds WHERE id = ?1";

pub(super) struct SiteName {
    pub shown: String,
    pub folded: String,
}

pub(super) struct Scanned<'a> {
    pub id: i64,
    pub feed_id: i64,
    pub site: &'a SiteName,
    pub published_at: i64,
    pub is_read: bool,
    title: String,
    text: String,
}

impl Scanned<'_> {
    pub fn candidate(&self) -> Candidate<'_> {
        Candidate {
            title: &self.title,
            site: &self.site.folded,
            text: &self.text,
            published_at: self.published_at,
            is_read: self.is_read,
        }
    }
}

#[derive(Default)]
pub(super) struct Scanner {
    sites: HashMap<i64, SiteName>,
}

impl Scanner {
    pub fn read(&mut self, row: &Row) -> rusqlite::Result<Scanned<'_>> {
        let feed_id = row.get(1)?;
        let site = match self.sites.entry(feed_id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(site_name(shown_site(row, 2)?)),
        };
        Ok(Scanned {
            id: row.get(0)?,
            feed_id,
            site,
            published_at: row.get(4)?,
            is_read: row.get(5)?,
            title: fold(row.get_ref(6)?.as_str()?),
            text: row.get_ref(7)?.as_str()?.to_ascii_lowercase(),
        })
    }
}

pub(super) fn shown_site(row: &Row, title_column: usize) -> rusqlite::Result<String> {
    let title = row.get_ref(title_column)?.as_str()?;
    let url = row.get_ref(title_column + 1)?.as_str()?;
    Ok(collapse(&feed_display_name(title, url)))
}

pub fn folded_site_name(conn: &Connection, feed_id: i64) -> rusqlite::Result<String> {
    conn.query_row(FEED_NAME_SQL, [feed_id], |row| {
        Ok(site_name(shown_site(row, 0)?).folded)
    })
}

fn site_name(shown: String) -> SiteName {
    let folded = shown.to_ascii_lowercase();
    SiteName { shown, folded }
}
