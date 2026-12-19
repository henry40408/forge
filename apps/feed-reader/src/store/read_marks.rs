use rusqlite::{Connection, params};

const MARK_SQL: &str = "INSERT OR IGNORE INTO read_articles (article_id) \
    SELECT a.id FROM articles a \
    JOIN feeds f ON f.id = a.feed_id \
    WHERE f.user_id = ?1 AND a.id = ?2";

pub fn mark(conn: &Connection, user_id: i64, article_id: i64) -> rusqlite::Result<()> {
    conn.execute(MARK_SQL, params![user_id, article_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, find_for_user, insert_new};
    use crate::store::test_support::{add_feed, add_user, open};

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
        find_for_user(conn, user_id, article_id)
            .unwrap()
            .unwrap()
            .is_read
    }

    #[test]
    fn marking_makes_the_article_read_for_its_owner_only() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, URL);
        let bobs = add_feed(&conn, bob, URL);
        let alices_article = add_article(&conn, alices);
        let bobs_article = add_article(&conn, bobs);
        assert!(!is_read(&conn, alice, alices_article));
        mark(&conn, alice, alices_article).unwrap();
        assert!(is_read(&conn, alice, alices_article));
        assert!(!is_read(&conn, bob, bobs_article));
    }

    #[test]
    fn marking_twice_writes_once() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let article = add_article(&conn, feed);
        mark(&conn, user, article).unwrap();
        let before = conn.total_changes();
        mark(&conn, user, article).unwrap();
        assert_eq!(conn.total_changes(), before);
    }

    #[test]
    fn marking_an_article_of_another_users_feed_writes_nothing() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, bob, URL);
        let article = add_article(&conn, feed);
        let before = conn.total_changes();
        mark(&conn, alice, article).unwrap();
        assert_eq!(conn.total_changes(), before);
        assert!(!is_read(&conn, bob, article));
        mark(&conn, bob, article).unwrap();
        assert!(is_read(&conn, bob, article));
    }
}
