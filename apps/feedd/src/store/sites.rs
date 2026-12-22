use rusqlite::{Connection, OptionalExtension, params};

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
    use crate::store::favicons::{self, Icon};
    use crate::store::test_support::{add_feed, add_user, open};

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

    fn set_level(conn: &Connection, feed: i64, level: &str) {
        conn.execute(
            "UPDATE feeds SET level = ?2 WHERE id = ?1",
            params![feed, level],
        )
        .unwrap();
    }

    #[test]
    fn saved_sites_are_found_only_for_their_owner() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://a.example/feed.xml");
        add_feed(&conn, bob, "https://b.example/feed.xml");
        assert!(!has_saved(&conn, alice).unwrap());
        set_level(&conn, feed, "saved");
        assert!(has_saved(&conn, alice).unwrap());
        assert!(!has_saved(&conn, bob).unwrap());
    }
}
