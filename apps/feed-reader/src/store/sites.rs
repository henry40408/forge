use crate::level::Level;
use rusqlite::{Connection, OptionalExtension, params};

const LIST_SQL: &str = "SELECT f.id, f.title, f.url, f.level, v.version, EXISTS (SELECT 1 FROM articles h WHERE h.feed_id = f.id AND h.fetched_at >= ?2) FROM feeds f LEFT JOIN favicons v ON v.feed_id = f.id WHERE f.user_id = ?1 AND f.level <> 'saved'";

const HAS_SAVED_SQL: &str =
    "SELECT EXISTS (SELECT 1 FROM feeds WHERE user_id = ?1 AND level = 'saved')";

const FIND_SQL: &str = "SELECT f.id, f.title, f.url, f.site_url, v.version FROM feeds f LEFT JOIN favicons v ON v.feed_id = f.id WHERE f.user_id = ?1 AND f.id = ?2";

pub struct Site {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub site_url: String,
    pub icon_version: Option<i64>,
}

pub struct HomeSite {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub level: Level,
    pub icon_version: Option<i64>,
    pub has_held: bool,
}

pub fn list_for_user(
    conn: &Connection,
    user_id: i64,
    week_start: i64,
) -> rusqlite::Result<Vec<HomeSite>> {
    let mut statement = conn.prepare(LIST_SQL)?;
    let rows = statement.query_map(params![user_id, week_start], |row| {
        Ok(HomeSite {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            level: row.get(3)?,
            icon_version: row.get(4)?,
            has_held: row.get(5)?,
        })
    })?;
    rows.collect()
}

pub fn has_saved(conn: &Connection, user_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(HAS_SAVED_SQL, [user_id], |row| row.get(0))
}

pub fn find_for_user(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
) -> rusqlite::Result<Option<Site>> {
    conn.query_row(FIND_SQL, params![user_id, feed_id], |row| {
        Ok(Site {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            site_url: row.get(3)?,
            icon_version: row.get(4)?,
        })
    })
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::favicons::{self, Icon};
    use crate::store::test_support::{add_feed, add_user, open};

    const WEEK: i64 = 1_000;

    #[test]
    fn subscriber_finds_the_site_with_its_fields() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://example.com/feed.xml");
        let site = find_for_user(&conn, user, feed).unwrap().unwrap();
        assert_eq!(site.id, feed);
        assert_eq!(site.title, "Feed");
        assert_eq!(site.url, "https://example.com/feed.xml");
        assert_eq!(site.site_url, "https://example.com/");
        assert_eq!(site.icon_version, None);
    }

    #[test]
    fn site_carries_the_favicon_version_when_one_is_stored() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://example.com/feed.xml");
        let icon = Icon {
            content_type: "image/png",
            body: &[1, 2, 3],
        };
        favicons::store(&conn, feed, icon, 42).unwrap();
        let site = find_for_user(&conn, user, feed).unwrap().unwrap();
        assert_eq!(site.icon_version, Some(42));
    }

    #[test]
    fn only_subscribers_find_a_site() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://example.com/feed.xml");
        assert!(find_for_user(&conn, bob, feed).unwrap().is_none());
        assert!(find_for_user(&conn, alice, feed).unwrap().is_some());
        assert!(find_for_user(&conn, alice, feed + 1).unwrap().is_none());
        assert!(find_for_user(&conn, alice, -1).unwrap().is_none());
    }

    fn set_level(conn: &Connection, feed: i64, level: &str, is_manual: i64) {
        conn.execute(
            "UPDATE feeds SET level = ?2, level_is_manual = ?3 WHERE id = ?1",
            params![feed, level, is_manual],
        )
        .unwrap();
    }

    #[test]
    fn home_lists_the_users_sites_with_their_level_and_icon() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, "https://alice.example/feed.xml");
        add_feed(&conn, bob, "https://bob.example/feed.xml");
        let icon = Icon {
            content_type: "image/png",
            body: &[1],
        };
        favicons::store(&conn, alices, icon, 9).unwrap();
        let before = list_for_user(&conn, alice, WEEK).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, alices);
        assert_eq!(before[0].title, "Feed");
        assert_eq!(before[0].url, "https://alice.example/feed.xml");
        assert_eq!(before[0].level, Level::Now);
        assert_eq!(before[0].icon_version, Some(9));
        set_level(&conn, alices, "weekly", 0);
        let after = list_for_user(&conn, alice, WEEK).unwrap();
        assert_eq!(after[0].level, Level::Weekly);
        assert!(
            list_for_user(&conn, add_user(&conn, "carol"), WEEK)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn home_does_not_list_saved_sites() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let shown = add_feed(&conn, user, "https://shown.example/feed.xml");
        let saved = add_feed(&conn, user, "https://saved.example/feed.xml");
        set_level(&conn, saved, "saved", 1);
        let ids: Vec<i64> = list_for_user(&conn, user, WEEK)
            .unwrap()
            .iter()
            .map(|site| site.id)
            .collect();
        assert_eq!(ids, [shown]);
        assert!(find_for_user(&conn, user, saved).unwrap().is_some());
    }

    fn add_article(conn: &Connection, feed: i64, key: &str, fetched_at: i64) {
        let article = NewArticle {
            dedup_key: key,
            title: key,
            url: None,
            published_at: 1,
            fetched_at,
            content: "",
        };
        insert_new(conn, feed, &article).unwrap();
    }

    fn held_flags(conn: &Connection, user: i64) -> Vec<(i64, bool)> {
        let mut flags: Vec<(i64, bool)> = list_for_user(conn, user, WEEK)
            .unwrap()
            .iter()
            .map(|site| (site.id, site.has_held))
            .collect();
        flags.sort();
        flags
    }

    #[test]
    fn a_site_has_held_articles_when_one_was_fetched_since_the_week_started() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let empty = add_feed(&conn, user, "https://empty.example/feed.xml");
        let released = add_feed(&conn, user, "https://released.example/feed.xml");
        let held = add_feed(&conn, user, "https://held.example/feed.xml");
        let monday = add_feed(&conn, user, "https://monday.example/feed.xml");
        add_article(&conn, released, "a", WEEK - 1);
        add_article(&conn, held, "a", WEEK + 1);
        add_article(&conn, monday, "a", WEEK);
        let expected = [
            (empty, false),
            (released, false),
            (held, true),
            (monday, true),
        ];
        assert_eq!(held_flags(&conn, user), expected);
    }

    #[test]
    fn held_articles_of_another_site_do_not_count() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let quiet = add_feed(&conn, user, "https://quiet.example/feed.xml");
        let busy = add_feed(&conn, user, "https://busy.example/feed.xml");
        add_article(&conn, busy, "a", WEEK + 1);
        assert_eq!(held_flags(&conn, user), [(quiet, false), (busy, true)]);
    }

    #[test]
    fn saved_sites_are_found_only_for_their_owner() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://a.example/feed.xml");
        add_feed(&conn, bob, "https://b.example/feed.xml");
        assert!(!has_saved(&conn, alice).unwrap());
        set_level(&conn, feed, "saved", 1);
        assert!(has_saved(&conn, alice).unwrap());
        assert!(!has_saved(&conn, bob).unwrap());
    }
}
