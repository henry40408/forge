use super::home::json_array;
use rusqlite::{Connection, params};

const OPEN_SQL: &str = "INSERT INTO read_articles (article_id, opened_at) \
    SELECT a.id, ?3 FROM articles a \
    JOIN feeds f ON f.id = a.feed_id \
    WHERE f.user_id = ?1 AND a.id = ?2 \
    ON CONFLICT (article_id) DO UPDATE SET opened_at = excluded.opened_at \
    WHERE opened_at IS NULL";

const MARK_READ_SQL: &str = "INSERT INTO read_articles (article_id, opened_at) \
    SELECT a.id, NULL FROM articles a \
    JOIN feeds f ON f.id = a.feed_id \
    WHERE f.user_id = ?1 AND a.id IN (SELECT value FROM json_each(?2)) \
    ON CONFLICT DO NOTHING";

const MARK_UNREAD_SQL: &str = "DELETE FROM read_articles WHERE article_id IN (\
    SELECT a.id FROM articles a \
    JOIN feeds f ON f.id = a.feed_id \
    WHERE f.user_id = ?1 AND a.id IN (SELECT value FROM json_each(?2)))";

pub fn open(
    conn: &Connection,
    user_id: i64,
    article_id: i64,
    opened_at: i64,
) -> rusqlite::Result<()> {
    conn.execute(OPEN_SQL, params![user_id, article_id, opened_at])?;
    Ok(())
}

#[allow(dead_code)]
pub fn mark(conn: &Connection, user_id: i64, ids: &[i64], read: bool) -> rusqlite::Result<usize> {
    let sql = if read { MARK_READ_SQL } else { MARK_UNREAD_SQL };
    conn.execute(sql, params![user_id, json_array(ids)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::test_support::{self, add_feed, add_user};

    const URL: &str = "https://example.com/feed.xml";

    fn add_article(conn: &Connection, feed_id: i64) -> i64 {
        let article = NewArticle {
            dedup_key: "a",
            title: "a",
            url: None,
            published_at: 1,
            fetched_at: 1,
            content: "",
        };
        insert_new(conn, feed_id, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn is_read(conn: &Connection, user_id: i64, article_id: i64) -> bool {
        let sql = "SELECT EXISTS (SELECT 1 FROM read_articles r JOIN articles a ON a.id = r.article_id JOIN feeds f ON f.id = a.feed_id WHERE f.user_id = ?1 AND a.id = ?2)";
        conn.query_row(sql, [user_id, article_id], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn marking_makes_the_article_read_for_its_owner_only() {
        let conn = test_support::open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, URL);
        let bobs = add_feed(&conn, bob, URL);
        let alices_article = add_article(&conn, alices);
        let bobs_article = add_article(&conn, bobs);
        assert!(!is_read(&conn, alice, alices_article));
        open(&conn, alice, alices_article, 1).unwrap();
        assert!(is_read(&conn, alice, alices_article));
        assert!(!is_read(&conn, bob, bobs_article));
    }

    #[test]
    fn marking_again_keeps_the_first_read_time() {
        let conn = test_support::open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let article = add_article(&conn, feed);
        open(&conn, user, article, 100).unwrap();
        open(&conn, user, article, 200).unwrap();
        let opened_at: i64 = conn
            .query_row(
                "SELECT opened_at FROM read_articles WHERE article_id = ?1",
                [article],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(opened_at, 100);
    }

    #[test]
    fn marking_twice_writes_once() {
        let conn = test_support::open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let article = add_article(&conn, feed);
        open(&conn, user, article, 1).unwrap();
        let before = conn.total_changes();
        open(&conn, user, article, 1).unwrap();
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn marking_an_article_of_another_users_feed_writes_nothing() {
        let conn = test_support::open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, bob, URL);
        let article = add_article(&conn, feed);
        let before = conn.total_changes();
        open(&conn, alice, article, 1).unwrap();
        assert_eq!(conn.total_changes(), before);
        assert!(!is_read(&conn, bob, article));
        open(&conn, bob, article, 1).unwrap();
        assert!(is_read(&conn, bob, article));
    }
}
