use rusqlite::{Connection, OptionalExtension, Row, params};
use std::collections::HashMap;

const WEEK_SECONDS: i64 = 7 * 24 * 60 * 60;
const VERSIONS_SQL: &str = "SELECT f.feed_id, f.version FROM favicons f JOIN subscriptions s ON s.feed_id = f.feed_id WHERE s.user_id = ?1";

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
        "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (feed_id) DO UPDATE SET
             content_type = excluded.content_type,
             body = excluded.body,
             version = excluded.version
         WHERE favicons.content_type IS NOT excluded.content_type
            OR favicons.body IS NOT excluded.body",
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
        "SELECT f.content_type, f.body, f.version
         FROM favicons f
         JOIN subscriptions s ON s.feed_id = f.feed_id
         WHERE s.user_id = ?1 AND f.feed_id = ?2",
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
    let mut statement = conn.prepare(
        "SELECT f.id, f.site_url, f.icon_url
         FROM feeds f
         WHERE (f.favicon_checked_at IS NULL OR f.favicon_checked_at < ?1)
           AND f.fetch_status = 'ok'
           AND EXISTS (SELECT 1 FROM subscriptions s WHERE s.feed_id = f.id)
         ORDER BY f.id",
    )?;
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

    fn add_feed(conn: &Connection, url: &str, checked_at: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO feeds (url, title, site_url, fetch_status, favicon_checked_at) VALUES (?1, 'T', ?1, 'ok', ?2)",
            params![url, checked_at],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn subscribe(conn: &Connection, user_id: i64, feed_id: i64) {
        conn.execute(
            "INSERT INTO subscriptions (user_id, feed_id, created_at) VALUES (?1, ?2, 0)",
            params![user_id, feed_id],
        )
        .unwrap();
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

    #[test]
    fn store_writes_new_icon() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
        assert!(store(&conn, feed, icon(PNG, b"one"), NOW).unwrap());
        assert_eq!(version_of(&conn, feed), NOW);
    }

    #[test]
    fn store_skips_write_when_icon_is_unchanged() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(!store(&conn, feed, icon(PNG, b"one"), NOW + DAY).unwrap());
        assert_eq!(version_of(&conn, feed), NOW);
    }

    #[test]
    fn store_writes_when_only_bytes_change() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(store(&conn, feed, icon(PNG, b"two"), NOW + DAY).unwrap());
        assert_eq!(version_of(&conn, feed), NOW + DAY);
    }

    #[test]
    fn store_writes_when_only_content_type_changes() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        assert!(store(&conn, feed, icon("image/gif", b"one"), NOW + DAY).unwrap());
    }

    #[test]
    fn store_rejects_body_over_limit_and_unknown_type() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
        let too_big = vec![0u8; MAX_BODY + 1];
        assert!(store(&conn, feed, icon(PNG, &too_big), NOW).is_err());
        assert!(store(&conn, feed, icon("text/html", b"x"), NOW).is_err());
        let at_limit = vec![0u8; MAX_BODY];
        assert!(store(&conn, feed, icon(PNG, &at_limit), NOW).is_ok());
    }

    #[test]
    fn mark_checked_keeps_last_good_icon() {
        let conn = open();
        let feed = add_feed(&conn, "https://a.test/feed", None);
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
    fn find_for_user_is_limited_to_subscribed_feeds() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://a.test/feed", None);
        store(&conn, feed, icon(PNG, b"one"), NOW).unwrap();
        subscribe(&conn, alice, feed);
        let found = find_for_user(&conn, alice, feed).unwrap().unwrap();
        assert_eq!(found.content_type, PNG);
        assert_eq!(found.body, b"one");
        assert_eq!(found.version, NOW);
        assert!(find_for_user(&conn, bob, feed).unwrap().is_none());
    }

    #[test]
    fn versions_for_user_lists_only_subscribed_feeds_with_icons() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let with_icon = add_feed(&conn, "https://a.test/feed", None);
        let without_icon = add_feed(&conn, "https://b.test/feed", None);
        let others = add_feed(&conn, "https://c.test/feed", None);
        for feed in [with_icon, without_icon] {
            subscribe(&conn, alice, feed);
        }
        subscribe(&conn, bob, others);
        store(&conn, with_icon, icon(PNG, b"one"), NOW).unwrap();
        store(&conn, others, icon(PNG, b"two"), NOW + DAY).unwrap();
        let versions = versions_for_user(&conn, alice).unwrap();
        assert_eq!(versions, HashMap::from([(with_icon, NOW)]));
    }

    #[test]
    fn due_favicons_selects_missing_or_stale_subscribed_feeds() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let never = add_feed(&conn, "https://never.test/feed", None);
        let stale = add_feed(&conn, "https://stale.test/feed", Some(NOW - 8 * DAY));
        let fresh = add_feed(&conn, "https://fresh.test/feed", Some(NOW - 6 * DAY));
        let unsubscribed = add_feed(&conn, "https://other.test/feed", Some(NOW - 30 * DAY));
        for feed in [never, stale, fresh] {
            subscribe(&conn, user, feed);
        }
        let due: Vec<i64> = due_favicons(&conn, NOW)
            .unwrap()
            .into_iter()
            .map(|due| due.feed_id)
            .collect();
        assert_eq!(due, vec![never, stale]);
        assert!(!due.contains(&unsubscribed));
    }

    #[test]
    fn due_favicons_skips_feeds_without_a_successful_fetch() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let pending = add_feed(&conn, "https://pending.test/feed", None);
        let failed = add_feed(&conn, "https://failed.test/feed", None);
        let fetched = add_feed(&conn, "https://fetched.test/feed", None);
        for feed in [pending, failed, fetched] {
            subscribe(&conn, user, feed);
        }
        for (feed, status) in [(pending, "pending"), (failed, "failed")] {
            conn.execute(
                "UPDATE feeds SET fetch_status = ?2 WHERE id = ?1",
                params![feed, status],
            )
            .unwrap();
        }
        let due: Vec<i64> = due_favicons(&conn, NOW)
            .unwrap()
            .into_iter()
            .map(|due| due.feed_id)
            .collect();
        assert_eq!(due, vec![fetched]);
    }

    #[test]
    fn due_favicons_returns_site_and_icon_urls() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://a.test/feed", None);
        subscribe(&conn, user, feed);
        let due = due_favicons(&conn, NOW).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].site_url, "https://a.test/feed");
        assert_eq!(due[0].icon_url, None);
    }
}
