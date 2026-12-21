use rusqlite::{Connection, OptionalExtension, Row, params};
use std::collections::HashMap;

const WEEK_SECONDS: i64 = 7 * 24 * 60 * 60;
const VERSIONS_SQL: &str = "SELECT v.feed_id, v.version FROM favicons v JOIN feeds f ON f.id = v.feed_id WHERE f.user_id = ?1";

const FIND_FOR_USER_SQL: &str = "SELECT v.content_type, v.body, v.version FROM favicons v JOIN feeds f ON f.id = v.feed_id WHERE f.user_id = ?1 AND v.feed_id = ?2";

const STORE_SQL: &str = "INSERT INTO favicons (feed_id, content_type, body, version) SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM feeds WHERE id = ?1) ON CONFLICT (feed_id) DO UPDATE SET content_type = excluded.content_type, body = excluded.body, version = excluded.version WHERE favicons.content_type IS NOT excluded.content_type OR favicons.body IS NOT excluded.body";

const DUE_SQL: &str = "SELECT f.id, f.site_url, f.icon_url FROM feeds f WHERE (f.favicon_checked_at IS NULL OR f.favicon_checked_at < ?1) AND f.fetch_status = 'ok' ORDER BY f.site_url, f.icon_url, f.id";

pub struct Icon<'a> {
    pub content_type: &'a str,
    pub body: &'a [u8],
}

pub struct Favicon {
    pub content_type: String,
    pub body: Vec<u8>,
    pub version: i64,
}

pub struct DueFavicon {
    pub feed_id: i64,
    pub site_url: String,
    pub icon_url: Option<String>,
}

pub fn store(conn: &Connection, feed_id: i64, icon: Icon<'_>, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        STORE_SQL,
        params![feed_id, icon.content_type, icon.body, now],
    )?;
    Ok(changed > 0)
}

pub fn mark_checked(conn: &Connection, feed_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE feeds SET favicon_checked_at = ?2 WHERE id = ?1",
        params![feed_id, now],
    )?;
    Ok(())
}

pub fn find_for_user(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
) -> rusqlite::Result<Option<Favicon>> {
    conn.query_row(
        FIND_FOR_USER_SQL,
        params![user_id, feed_id],
        favicon_from_row,
    )
    .optional()
}

pub fn versions_for_user(conn: &Connection, user_id: i64) -> rusqlite::Result<HashMap<i64, i64>> {
    let mut statement = conn.prepare(VERSIONS_SQL)?;
    let rows = statement.query_map([user_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

fn favicon_from_row(row: &Row) -> rusqlite::Result<Favicon> {
    Ok(Favicon {
        content_type: row.get(0)?,
        body: row.get(1)?,
        version: row.get(2)?,
    })
}

pub fn due_favicons(conn: &Connection, now: i64) -> rusqlite::Result<Vec<DueFavicon>> {
    let mut statement = conn.prepare(DUE_SQL)?;
    statement
        .query_map(params![now - WEEK_SECONDS], due_from_row)?
        .collect()
}

fn due_from_row(row: &Row) -> rusqlite::Result<DueFavicon> {
    Ok(DueFavicon {
        feed_id: row.get(0)?,
        site_url: row.get(1)?,
        icon_url: row.get(2)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;
    const DAY: i64 = 24 * 60 * 60;
    const PNG: &str = "image/png";
    const MAX_BODY: usize = 102_400;

    fn open() -> Connection {
        db_migrate::open_in_memory(crate::MIGRATIONS).unwrap()
    }

    fn add_user(conn: &Connection, username: &str) -> i64 {
        conn.execute("INSERT INTO users (username) VALUES (?1)", [username])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn add_feed(conn: &Connection, user_id: i64, url: &str, checked_at: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO feeds (user_id, url, title, site_url, fetch_status, favicon_checked_at) VALUES (?1, ?2, 'T', ?2, 'ok', ?3)",
            params![user_id, url, checked_at],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn favicon_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM favicons", [], |row| row.get(0))
            .unwrap()
    }

    fn icon<'a>(content_type: &'a str, body: &'a [u8]) -> Icon<'a> {
        Icon { content_type, body }
    }

    fn version_of(conn: &Connection, feed_id: i64) -> i64 {
        conn.query_row(
            "SELECT version FROM favicons WHERE feed_id = ?1",
            [feed_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn single_user_feed(conn: &Connection) -> i64 {
        let user = add_user(conn, "alice");
        add_feed(conn, user, "https://a.test/feed", None)
    }

    #[test]
    fn store_writes_new_icon() {
        let conn = open();
        let feed = single_user_feed(&conn);
        assert!(store(&conn, feed, icon(PNG, b"one"), NOW).unwrap());
        assert_eq!(version_of(&conn, feed), NOW);
    }

    #[test]
    fn store_skips_write_when_icon_is_unchanged() {
        let conn = open();
        let feed = single_user_feed(&conn);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(!store(&conn, feed, icon(PNG, b"one"), NOW + DAY).unwrap());
        assert_eq!(version_of(&conn, feed), NOW);
    }

    #[test]
    fn store_writes_when_only_bytes_change() {
        let conn = open();
        let feed = single_user_feed(&conn);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(store(&conn, feed, icon(PNG, b"two"), NOW + DAY).unwrap());
        assert_eq!(version_of(&conn, feed), NOW + DAY);
    }

    #[test]
    fn store_writes_when_only_content_type_changes() {
        let conn = open();
        let feed = single_user_feed(&conn);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(store(&conn, feed, icon("image/gif", b"one"), NOW + DAY).unwrap());
    }

    #[test]
    fn store_rejects_body_over_limit_and_unknown_type() {
        let conn = open();
        let feed = single_user_feed(&conn);
        let too_big = vec![0u8; MAX_BODY + 1];
        assert!(store(&conn, feed, icon(PNG, &too_big), NOW).is_err());
        assert!(store(&conn, feed, icon("text/html", b"x"), NOW).is_err());
        let at_limit = vec![0u8; MAX_BODY];
        assert!(store(&conn, feed, icon(PNG, &at_limit), NOW).is_ok());
    }

    #[test]
    fn store_on_a_deleted_feed_writes_nothing() {
        let conn = open();
        let feed = single_user_feed(&conn);
        conn.execute("DELETE FROM feeds WHERE id = ?1", [feed])
            .unwrap();
        assert!(!store(&conn, feed, icon(PNG, b"one"), NOW).unwrap());
        assert_eq!(favicon_count(&conn), 0);
    }

    #[test]
    fn mark_checked_keeps_last_good_icon() {
        let conn = open();
        let feed = single_user_feed(&conn);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        mark_checked(&conn, feed, NOW + DAY).unwrap();
        let checked: i64 = conn
            .query_row(
                "SELECT favicon_checked_at FROM feeds WHERE id = ?1",
                [feed],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(checked, NOW + DAY);
        assert_eq!(version_of(&conn, feed), NOW);
    }

    #[test]
    fn find_for_user_is_limited_to_the_owners_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://a.test/feed", None);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        let found = find_for_user(&conn, alice, feed).unwrap().unwrap();
        assert_eq!(found.content_type, PNG);
        assert_eq!(found.body, b"one");
        assert_eq!(found.version, NOW);
        assert!(find_for_user(&conn, bob, feed).unwrap().is_none());
    }

    #[test]
    fn versions_for_user_lists_only_the_owners_feeds_with_icons() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let with_icon = add_feed(&conn, alice, "https://a.test/feed", None);
        add_feed(&conn, alice, "https://b.test/feed", None);
        let others = add_feed(&conn, bob, "https://c.test/feed", None);
        store(&conn, with_icon, icon(PNG, b"one"), NOW).unwrap();
        store(&conn, others, icon(PNG, b"two"), NOW + DAY).unwrap();
        let versions = versions_for_user(&conn, alice).unwrap();
        assert_eq!(versions, HashMap::from([(with_icon, NOW)]));
        let others_versions = versions_for_user(&conn, bob).unwrap();
        assert_eq!(others_versions, HashMap::from([(others, NOW + DAY)]));
    }

    fn due_ids(conn: &Connection) -> Vec<i64> {
        due_favicons(conn, NOW)
            .unwrap()
            .into_iter()
            .map(|due| due.feed_id)
            .collect()
    }

    #[test]
    fn due_favicons_selects_missing_or_stale_feeds_of_every_user() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let never = add_feed(&conn, alice, "https://never.test/feed", None);
        let stale = add_feed(&conn, alice, "https://stale.test/feed", Some(NOW - 8 * DAY));
        add_feed(&conn, alice, "https://fresh.test/feed", Some(NOW - 6 * DAY));
        let bobs_never = add_feed(&conn, bob, "https://never.test/feed", None);
        let bobs_fresh = add_feed(&conn, bob, "https://fresh.test/feed", Some(NOW - DAY));
        let due = due_ids(&conn);
        assert_eq!(due, vec![never, bobs_never, stale]);
        assert!(!due.contains(&bobs_fresh));
    }

    #[test]
    fn due_favicons_skips_feeds_without_a_successful_fetch() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let pending = add_feed(&conn, user, "https://pending.test/feed", None);
        let failed = add_feed(&conn, user, "https://failed.test/feed", None);
        let fetched = add_feed(&conn, user, "https://fetched.test/feed", None);
        for (feed, status) in [(pending, "pending"), (failed, "failed")] {
            conn.execute(
                "UPDATE feeds SET fetch_status = ?2 WHERE id = ?1",
                params![feed, status],
            )
            .unwrap();
        }
        assert_eq!(due_ids(&conn), vec![fetched]);
    }

    #[test]
    fn due_favicons_returns_site_and_icon_urls() {
        let conn = open();
        let feed = single_user_feed(&conn);
        let due = due_favicons(&conn, NOW).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].feed_id, feed);
        assert_eq!(due[0].site_url, "https://a.test/feed");
        assert_eq!(due[0].icon_url, None);
    }

    #[test]
    fn due_favicons_order_copies_of_one_site_together() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let first = add_feed(&conn, alice, "https://b.test/feed", None);
        let other_site = add_feed(&conn, alice, "https://a.test/feed", None);
        let second = add_feed(&conn, bob, "https://b.test/feed", None);
        assert_eq!(due_ids(&conn), vec![other_site, first, second]);
    }
}
