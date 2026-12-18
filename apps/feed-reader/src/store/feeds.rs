use crate::ingest::FeedToFetch;
use rusqlite::{Connection, params};

const INSERT_FEED_SQL: &str = "INSERT INTO feeds (url, title, site_url, icon_url, etag, last_modified) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (url) DO NOTHING";

const UPDATE_METADATA_SQL: &str = "UPDATE feeds SET title = ?2, site_url = ?3, icon_url = ?4, etag = ?5, last_modified = ?6 WHERE id = ?1 AND (title, site_url, icon_url, etag, last_modified) IS NOT (?2, ?3, ?4, ?5, ?6)";

const SET_FETCH_RESULT_SQL: &str = "UPDATE feeds SET fetch_status = ?2, fetch_error = ?3 WHERE id = ?1 AND (fetch_status, fetch_error) IS NOT (?2, ?3)";

const SUBSCRIBED_SQL: &str = "SELECT id, url, etag, last_modified FROM feeds WHERE EXISTS (SELECT 1 FROM subscriptions WHERE feed_id = feeds.id) ORDER BY id";

const PENDING_SQL: &str = "SELECT id, url, etag, last_modified FROM feeds WHERE fetch_status = 'pending' AND EXISTS (SELECT 1 FROM subscriptions WHERE feed_id = feeds.id) ORDER BY id";

pub struct FeedFields<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub site_url: &'a str,
    pub icon_url: Option<&'a str>,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
}

pub fn find_or_insert(conn: &Connection, fields: &FeedFields) -> rusqlite::Result<i64> {
    conn.execute(
        INSERT_FEED_SQL,
        params![
            fields.url,
            fields.title,
            fields.site_url,
            fields.icon_url,
            fields.etag,
            fields.last_modified
        ],
    )?;
    conn.query_row("SELECT id FROM feeds WHERE url = ?1", [fields.url], |row| {
        row.get(0)
    })
}

pub fn subscribed_feeds(conn: &Connection) -> rusqlite::Result<Vec<FeedToFetch>> {
    feeds_to_fetch(conn, SUBSCRIBED_SQL)
}

pub fn pending_feeds(conn: &Connection) -> rusqlite::Result<Vec<FeedToFetch>> {
    feeds_to_fetch(conn, PENDING_SQL)
}

fn feeds_to_fetch(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<FeedToFetch>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([], |row| {
        Ok(FeedToFetch {
            id: row.get(0)?,
            url: row.get(1)?,
            etag: row.get(2)?,
            last_modified: row.get(3)?,
        })
    })?;
    rows.collect()
}

pub fn matches(conn: &Connection, feed_id: i64, url: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM feeds WHERE id = ?1 AND url = ?2)",
        params![feed_id, url],
        |row| row.get(0),
    )
}

pub fn update_metadata(
    conn: &Connection,
    feed_id: i64,
    fields: &FeedFields,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        UPDATE_METADATA_SQL,
        params![
            feed_id,
            fields.title,
            fields.site_url,
            fields.icon_url,
            fields.etag,
            fields.last_modified
        ],
    )?;
    Ok(changed > 0)
}

pub fn set_fetch_result(
    conn: &Connection,
    feed_id: i64,
    status: &str,
    error: Option<&str>,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(SET_FETCH_RESULT_SQL, params![feed_id, status, error])?;
    Ok(changed > 0)
}

pub fn touch_updated_at(conn: &Connection, feed_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE feeds SET updated_at = ?2 WHERE id = ?1",
        params![feed_id, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};

    fn fields(title: &str) -> FeedFields<'_> {
        FeedFields {
            url: "https://example.com/feed.xml",
            title,
            site_url: "https://example.com/",
            icon_url: None,
            etag: Some("\"v1\""),
            last_modified: None,
        }
    }

    #[test]
    fn find_or_insert_returns_existing_row_without_writing() {
        let conn = open();
        let first = add_feed(&conn, "https://example.com/feed.xml");
        let before = conn.total_changes();
        let second = find_or_insert(&conn, &fields("Feed")).unwrap();
        assert_eq!(first, second);
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn update_metadata_writes_only_on_change() {
        let conn = open();
        let id = find_or_insert(&conn, &fields("Feed")).unwrap();
        let before = conn.total_changes();
        assert!(!update_metadata(&conn, id, &fields("Feed")).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert!(update_metadata(&conn, id, &fields("Renamed")).unwrap());
        assert_eq!(conn.total_changes(), before + 1);
    }

    #[test]
    fn set_fetch_result_writes_only_on_change() {
        let conn = open();
        let id = add_feed(&conn, "https://example.com/feed.xml");
        assert!(set_fetch_result(&conn, id, "failed", Some("boom")).unwrap());
        let before = conn.total_changes();
        assert!(!set_fetch_result(&conn, id, "failed", Some("boom")).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert!(set_fetch_result(&conn, id, "failed", Some("other")).unwrap());
    }

    #[test]
    fn matches_requires_same_id_and_url() {
        let conn = open();
        let id = add_feed(&conn, "https://example.com/feed.xml");
        assert!(matches(&conn, id, "https://example.com/feed.xml").unwrap());
        assert!(!matches(&conn, id, "https://example.com/other.xml").unwrap());
        assert!(!matches(&conn, id + 1, "https://example.com/feed.xml").unwrap());
    }

    fn ids(feeds: Vec<FeedToFetch>) -> Vec<i64> {
        feeds.into_iter().map(|feed| feed.id).collect()
    }

    #[test]
    fn subscribed_feeds_lists_only_feeds_with_a_subscriber() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let kept = find_or_insert(&conn, &fields("Feed")).unwrap();
        add_feed(&conn, "https://orphan.test/feed.xml");
        subscribe(&conn, user, kept, 0).unwrap();
        let listed = subscribed_feeds(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, kept);
        assert_eq!(listed[0].url, "https://example.com/feed.xml");
        assert_eq!(listed[0].etag.as_deref(), Some("\"v1\""));
        assert_eq!(listed[0].last_modified, None);
    }

    #[test]
    fn pending_feeds_skips_feeds_that_were_fetched() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let pending = add_feed(&conn, "https://a.test/feed.xml");
        let fetched = add_feed(&conn, "https://b.test/feed.xml");
        let failed = add_feed(&conn, "https://c.test/feed.xml");
        let orphan = add_feed(&conn, "https://d.test/feed.xml");
        for feed in [pending, fetched, failed] {
            subscribe(&conn, user, feed, 0).unwrap();
        }
        set_fetch_result(&conn, fetched, "ok", None).unwrap();
        set_fetch_result(&conn, failed, "failed", Some("boom")).unwrap();
        assert_eq!(ids(pending_feeds(&conn).unwrap()), vec![pending]);
        assert!(!ids(subscribed_feeds(&conn).unwrap()).contains(&orphan));
    }
}
