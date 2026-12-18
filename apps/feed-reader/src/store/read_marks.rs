use rusqlite::{Connection, params};

const MARK_SQL: &str = "INSERT OR IGNORE INTO read_articles (user_id, article_id) \
    SELECT ?1, a.id FROM articles a \
    JOIN subscriptions s ON s.feed_id = a.feed_id AND s.user_id = ?1 \
    WHERE a.id = ?2";

pub fn mark(conn: &Connection, user_id: i64, article_id: i64) -> rusqlite::Result<()> {
    conn.execute(MARK_SQL, params![user_id, article_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, find_for_user, insert_new};
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};

    fn add_article(conn: &Connection, feed_id: i64) -> i64 {
        let article = NewArticle {
            dedup_key: "a",
            title: "a",
            url: None,
            published_at: 1,
            content: "",
        };
        insert_new(conn, feed_id, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn is_read(conn: &Connection, user_id: i64, article_id: i64) -> bool {
        find_for_user(conn, user_id, article_id)
            .unwrap()
            .unwrap()
            .is_read
    }

    #[test]
    fn marking_makes_the_article_read_for_that_user_only() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 0).unwrap();
        subscribe(&conn, bob, feed, 0).unwrap();
        let article = add_article(&conn, feed);
        assert!(!is_read(&conn, alice, article));
        mark(&conn, alice, article).unwrap();
        assert!(is_read(&conn, alice, article));
        assert!(!is_read(&conn, bob, article));
    }

    #[test]
    fn marking_twice_writes_once() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, user, feed, 0).unwrap();
        let article = add_article(&conn, feed);
        mark(&conn, user, article).unwrap();
        let before = conn.total_changes();
        mark(&conn, user, article).unwrap();
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn marking_an_article_of_an_unsubscribed_feed_writes_nothing() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, bob, feed, 0).unwrap();
        let article = add_article(&conn, feed);
        let before = conn.total_changes();
        mark(&conn, alice, article).unwrap();
        assert_eq!(conn.total_changes(), before);
        assert!(!is_read(&conn, bob, article));
    }
}
