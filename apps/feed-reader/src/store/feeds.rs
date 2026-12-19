use crate::ingest::FeedToFetch;
use rusqlite::{Connection, OptionalExtension, params};

const INSERT_FEED_SQL: &str = "INSERT INTO feeds (user_id, url, title, site_url, icon_url, etag, last_modified, title_from_opml, level_week) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT (user_id, url) DO NOTHING RETURNING id";

const UPDATE_METADATA_SQL: &str = "UPDATE feeds SET title = CASE WHEN title_from_opml = 1 OR ?2 IS NULL THEN title ELSE ?2 END, site_url = ?3, icon_url = ?4, etag = ?5, last_modified = ?6 WHERE id = ?1 AND (title, site_url, icon_url, etag, last_modified) IS NOT (CASE WHEN title_from_opml = 1 OR ?2 IS NULL THEN title ELSE ?2 END, ?3, ?4, ?5, ?6)";

const SET_FETCH_RESULT_SQL: &str = "UPDATE feeds SET fetch_status = ?2, fetch_error = ?3 WHERE id = ?1 AND (fetch_status, fetch_error) IS NOT (?2, ?3)";

const START_COUNTING_SQL: &str =
    "UPDATE feeds SET counting_since = ?2 WHERE id = ?1 AND counting_since IS NULL";

const ALL_SQL: &str = "SELECT id, url, etag, last_modified FROM feeds ORDER BY url, id";

const PENDING_SQL: &str = "SELECT id, url, etag, last_modified FROM feeds WHERE fetch_status = 'pending' ORDER BY url, id";

pub struct FeedFields<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub site_url: &'a str,
    pub icon_url: Option<&'a str>,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub title_from_opml: bool,
    pub level_week: i64,
}

pub struct FetchedMetadata<'a> {
    pub title: Option<&'a str>,
    pub site_url: &'a str,
    pub icon_url: Option<&'a str>,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
}

pub fn insert_for_user(
    conn: &Connection,
    user_id: i64,
    fields: &FeedFields,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        INSERT_FEED_SQL,
        params![
            user_id,
            fields.url,
            fields.title,
            fields.site_url,
            fields.icon_url,
            fields.etag,
            fields.last_modified,
            fields.title_from_opml,
            fields.level_week
        ],
        |row| row.get(0),
    )
    .optional()
}

pub fn all_feeds(conn: &Connection) -> rusqlite::Result<Vec<FeedToFetch>> {
    feeds_to_fetch(conn, ALL_SQL)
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
    fields: &FetchedMetadata,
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

pub fn start_counting(conn: &Connection, feed_id: i64, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(START_COUNTING_SQL, params![feed_id, now])?;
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
    use crate::store::test_support::{add_feed, add_user, open};

    const URL: &str = "https://example.com/feed.xml";

    fn fields(title: &str) -> FeedFields<'_> {
        FeedFields {
            url: URL,
            title,
            site_url: "https://example.com/",
            icon_url: None,
            etag: Some("\"v1\""),
            last_modified: None,
            title_from_opml: false,
            level_week: 0,
        }
    }

    #[test]
    fn insert_for_user_skips_a_url_the_user_already_has_without_writing() {
        let conn = open();
        let user = add_user(&conn, "alice");
        add_feed(&conn, user, URL);
        let before = conn.total_changes();
        assert_eq!(insert_for_user(&conn, user, &fields("Feed")).unwrap(), None);
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn insert_for_user_gives_each_user_an_independent_row_for_the_same_url() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let first = insert_for_user(&conn, alice, &fields("Feed")).unwrap();
        let second = insert_for_user(&conn, bob, &fields("Feed")).unwrap();
        assert!(first.is_some());
        assert!(second.is_some());
        assert_ne!(first, second);
    }

    fn metadata(title: Option<&str>) -> FetchedMetadata<'_> {
        FetchedMetadata {
            title,
            site_url: "https://example.com/",
            icon_url: None,
            etag: Some("\"v1\""),
            last_modified: None,
        }
    }

    fn title_of(conn: &Connection, id: i64) -> String {
        conn.query_row("SELECT title FROM feeds WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn update_metadata_writes_only_on_change() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let id = insert_for_user(&conn, user, &fields("Feed"))
            .unwrap()
            .unwrap();
        let before = conn.total_changes();
        assert!(!update_metadata(&conn, id, &metadata(Some("Feed"))).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert!(update_metadata(&conn, id, &metadata(Some("Renamed"))).unwrap());
        assert_eq!(conn.total_changes(), before + 1);
    }

    #[test]
    fn update_metadata_keeps_a_manual_name_when_the_fetch_has_no_title() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let id = insert_for_user(&conn, user, &fields("Feed"))
            .unwrap()
            .unwrap();
        let before = conn.total_changes();
        assert!(!update_metadata(&conn, id, &metadata(None)).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(title_of(&conn, id), "Feed");
    }

    #[test]
    fn update_metadata_never_changes_a_name_from_opml() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let imported = FeedFields {
            title_from_opml: true,
            ..fields("My Name")
        };
        let id = insert_for_user(&conn, user, &imported).unwrap().unwrap();
        let before = conn.total_changes();
        assert!(!update_metadata(&conn, id, &metadata(Some("Feed Title"))).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(title_of(&conn, id), "My Name");
    }

    #[test]
    fn set_fetch_result_writes_only_on_change() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let id = add_feed(&conn, user, URL);
        assert!(set_fetch_result(&conn, id, "failed", Some("boom")).unwrap());
        let before = conn.total_changes();
        assert!(!set_fetch_result(&conn, id, "failed", Some("boom")).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert!(set_fetch_result(&conn, id, "failed", Some("other")).unwrap());
    }

    #[test]
    fn matches_requires_same_id_and_url() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let id = add_feed(&conn, user, URL);
        assert!(matches(&conn, id, URL).unwrap());
        assert!(!matches(&conn, id, "https://example.com/other.xml").unwrap());
        assert!(!matches(&conn, id + 1, URL).unwrap());
    }

    fn ids(feeds: Vec<FeedToFetch>) -> Vec<i64> {
        feeds.into_iter().map(|feed| feed.id).collect()
    }

    #[test]
    fn all_feeds_lists_every_users_rows() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = insert_for_user(&conn, alice, &fields("Feed"))
            .unwrap()
            .unwrap();
        let bobs_fields = FeedFields {
            etag: Some("\"v2\""),
            ..fields("Feed")
        };
        let bobs = insert_for_user(&conn, bob, &bobs_fields).unwrap().unwrap();
        let listed = all_feeds(&conn).unwrap();
        assert_eq!(listed[0].id, alices);
        assert_eq!(listed[1].id, bobs);
        assert_eq!(listed[0].url, URL);
        assert_eq!(listed[0].etag.as_deref(), Some("\"v1\""));
        assert_eq!(listed[0].last_modified, None);
        assert_eq!(listed[1].url, URL);
        assert_eq!(listed[1].etag.as_deref(), Some("\"v2\""));
        assert_eq!(listed.len(), 2);
    }

    #[test]
    fn all_feeds_orders_by_url_then_id() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let later = add_feed(&conn, alice, "https://z.test/feed.xml");
        let first_a = add_feed(&conn, alice, "https://a.test/feed.xml");
        let second_a = add_feed(&conn, bob, "https://a.test/feed.xml");
        assert_eq!(
            ids(all_feeds(&conn).unwrap()),
            vec![first_a, second_a, later]
        );
    }

    #[test]
    fn pending_feeds_skips_feeds_that_were_fetched() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let pending = add_feed(&conn, alice, "https://a.test/feed.xml");
        let fetched = add_feed(&conn, alice, "https://b.test/feed.xml");
        let failed = add_feed(&conn, alice, "https://c.test/feed.xml");
        let others_pending = add_feed(&conn, bob, "https://d.test/feed.xml");
        set_fetch_result(&conn, fetched, "ok", None).unwrap();
        set_fetch_result(&conn, failed, "failed", Some("boom")).unwrap();
        assert_eq!(
            ids(pending_feeds(&conn).unwrap()),
            vec![pending, others_pending]
        );
        assert_eq!(ids(all_feeds(&conn).unwrap()).len(), 4);
    }
}
