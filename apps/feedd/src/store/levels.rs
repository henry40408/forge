use crate::level::Level;
use rusqlite::{Connection, params};

const OWNS_FEED_SQL: &str = "SELECT EXISTS (SELECT 1 FROM feeds WHERE id = ?2 AND user_id = ?1)";

const SET_SQL: &str =
    "UPDATE feeds SET level = ?3 WHERE id = ?2 AND user_id = ?1 AND level IS NOT ?3";

pub fn owns_feed(conn: &Connection, user_id: i64, feed_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(OWNS_FEED_SQL, params![user_id, feed_id], |row| row.get(0))
}

pub fn set(conn: &Connection, user_id: i64, feed_id: i64, level: Level) -> rusqlite::Result<bool> {
    let changed = conn.execute(SET_SQL, params![user_id, feed_id, level])?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_support::{add_feed, add_user, open};

    fn level_of(conn: &Connection, feed: i64) -> Level {
        conn.query_row("SELECT level FROM feeds WHERE id = ?1", [feed], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn only_the_subscriber_owns_a_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://a.example/feed");
        assert!(owns_feed(&conn, alice, feed).unwrap());
        assert!(!owns_feed(&conn, bob, feed).unwrap());
        assert!(!owns_feed(&conn, alice, feed + 1).unwrap());
        assert!(!owns_feed(&conn, alice, -1).unwrap());
    }

    #[test]
    fn choosing_a_level_stores_it() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://a.example/feed");
        for level in [
            Level::Now,
            Level::Normal,
            Level::Less,
            Level::Saved,
            Level::Auto,
        ] {
            assert!(set(&conn, user, feed, level).unwrap());
            assert_eq!(level_of(&conn, feed), level);
        }
    }

    #[test]
    fn pressing_the_pressed_level_writes_nothing() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://a.example/feed");
        let before = conn.total_changes();
        assert!(!set(&conn, user, feed, Level::Auto).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert!(set(&conn, user, feed, Level::Less).unwrap());
        let settled = conn.total_changes();
        assert!(!set(&conn, user, feed, Level::Less).unwrap());
        assert_eq!(conn.total_changes(), settled);
    }

    #[test]
    fn choosing_a_level_only_changes_the_users_own_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let bobs = add_feed(&conn, bob, "https://a.example/feed");
        let before = conn.total_changes();
        assert!(!set(&conn, alice, bobs, Level::Saved).unwrap());
        assert!(!set(&conn, alice, bobs + 100, Level::Saved).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(level_of(&conn, bobs), Level::Auto);
    }
}
