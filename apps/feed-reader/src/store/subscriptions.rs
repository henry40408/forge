use rusqlite::{Connection, Transaction, params};

const DELETE_SUBSCRIPTION_SQL: &str =
    "DELETE FROM subscriptions WHERE user_id = ?1 AND feed_id = ?2";

const DELETE_READ_MARKS_SQL: &str = "DELETE FROM read_articles WHERE user_id = ?1 AND article_id IN (SELECT id FROM articles WHERE feed_id = ?2)";

const DELETE_ORPHAN_FEED_SQL: &str = "DELETE FROM feeds WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM subscriptions WHERE feed_id = ?1)";

const LIST_SQL: &str = "SELECT f.id, f.url, f.title, f.site_url, f.fetch_status, f.fetch_error, f.updated_at FROM subscriptions s JOIN feeds f ON f.id = s.feed_id WHERE s.user_id = ?1 ORDER BY f.title";

pub struct Subscription {
    pub feed_id: i64,
    pub feed_url: String,
    pub title: String,
    pub site_url: String,
    pub fetch_status: String,
    pub fetch_error: Option<String>,
    pub updated_at: Option<i64>,
}

pub fn subscribe(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
    now: i64,
) -> rusqlite::Result<bool> {
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO subscriptions (user_id, feed_id, created_at) VALUES (?1, ?2, ?3)",
        params![user_id, feed_id, now],
    )?;
    Ok(inserted > 0)
}

pub fn unsubscribe(tx: &Transaction, user_id: i64, feed_id: i64) -> rusqlite::Result<bool> {
    let removed = tx.execute(DELETE_SUBSCRIPTION_SQL, params![user_id, feed_id])?;
    if removed == 0 {
        return Ok(false);
    }
    tx.execute(DELETE_READ_MARKS_SQL, params![user_id, feed_id])?;
    tx.execute(DELETE_ORPHAN_FEED_SQL, [feed_id])?;
    Ok(true)
}

pub fn list_for_user(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<Subscription>> {
    let mut statement = conn.prepare(LIST_SQL)?;
    let rows = statement.query_map([user_id], |row| {
        Ok(Subscription {
            feed_id: row.get(0)?,
            feed_url: row.get(1)?,
            title: row.get(2)?,
            site_url: row.get(3)?,
            fetch_status: row.get(4)?,
            fetch_error: row.get(5)?,
            updated_at: row.get(6)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, find_for_user, insert_new};
    use crate::store::read_marks;
    use crate::store::test_support::{add_feed, add_user, open};

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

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
            .is_some_and(|article| article.is_read)
    }

    fn read_mark_owners(conn: &Connection) -> Vec<(i64, i64)> {
        let mut statement = conn
            .prepare("SELECT user_id, article_id FROM read_articles ORDER BY user_id, article_id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn subscribing_twice_writes_once() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        assert!(subscribe(&conn, user, feed, 1).unwrap());
        let before = conn.total_changes();
        assert!(!subscribe(&conn, user, feed, 2).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(list_for_user(&conn, user).unwrap().len(), 1);
    }

    #[test]
    fn list_is_isolated_per_user() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        assert_eq!(list_for_user(&conn, alice).unwrap().len(), 1);
        assert!(list_for_user(&conn, bob).unwrap().is_empty());
    }

    #[test]
    fn unsubscribe_keeps_feed_for_remaining_subscriber() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        subscribe(&conn, bob, feed, 1).unwrap();
        let tx = conn.transaction().unwrap();
        assert!(unsubscribe(&tx, alice, feed).unwrap());
        tx.commit().unwrap();
        assert_eq!(count(&conn, "feeds"), 1);
        assert!(list_for_user(&conn, alice).unwrap().is_empty());
        assert_eq!(list_for_user(&conn, bob).unwrap().len(), 1);
    }

    #[test]
    fn last_unsubscribe_deletes_feed_articles_and_favicon() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        let article = NewArticle {
            dedup_key: "a",
            title: "a",
            url: None,
            published_at: 1,
            content: "",
        };
        insert_new(&conn, feed, &article).unwrap();
        conn.execute(
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (?1, 'image/png', x'00', 1)",
            [feed],
        )
        .unwrap();
        let tx = conn.transaction().unwrap();
        assert!(unsubscribe(&tx, alice, feed).unwrap());
        tx.commit().unwrap();
        assert_eq!(count(&conn, "feeds"), 0);
        assert_eq!(count(&conn, "articles"), 0);
        assert_eq!(count(&conn, "favicons"), 0);
    }

    #[test]
    fn unsubscribing_unknown_feed_changes_nothing() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        let tx = conn.transaction().unwrap();
        assert!(!unsubscribe(&tx, alice, feed).unwrap());
        tx.commit().unwrap();
        assert_eq!(count(&conn, "feeds"), 1);
    }

    #[test]
    fn unsubscribe_removes_only_that_users_marks_for_that_feed() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let shared = add_feed(&conn, "https://example.com/shared.xml");
        let other = add_feed(&conn, "https://example.com/other.xml");
        for feed in [shared, other] {
            subscribe(&conn, alice, feed, 1).unwrap();
        }
        subscribe(&conn, bob, shared, 1).unwrap();
        let in_shared = add_article(&conn, shared);
        let in_other = add_article(&conn, other);
        for (user, article) in [(alice, in_shared), (alice, in_other), (bob, in_shared)] {
            read_marks::mark(&conn, user, article).unwrap();
        }
        let tx = conn.transaction().unwrap();
        assert!(unsubscribe(&tx, alice, shared).unwrap());
        tx.commit().unwrap();
        assert_eq!(
            read_mark_owners(&conn),
            [(alice, in_other), (bob, in_shared)]
        );
    }

    #[test]
    fn resubscribing_shows_articles_as_unread() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        subscribe(&conn, bob, feed, 1).unwrap();
        let article = add_article(&conn, feed);
        read_marks::mark(&conn, alice, article).unwrap();
        let tx = conn.transaction().unwrap();
        unsubscribe(&tx, alice, feed).unwrap();
        tx.commit().unwrap();
        subscribe(&conn, alice, feed, 2).unwrap();
        assert!(!is_read(&conn, alice, article));
    }

    #[test]
    fn abandoned_unsubscribe_keeps_marks() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        let article = add_article(&conn, feed);
        read_marks::mark(&conn, alice, article).unwrap();
        let tx = conn.transaction().unwrap();
        unsubscribe(&tx, alice, feed).unwrap();
        drop(tx);
        assert!(is_read(&conn, alice, article));
    }

    #[test]
    fn last_unsubscribe_leaves_no_read_marks() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 1).unwrap();
        let article = add_article(&conn, feed);
        read_marks::mark(&conn, alice, article).unwrap();
        let tx = conn.transaction().unwrap();
        unsubscribe(&tx, alice, feed).unwrap();
        tx.commit().unwrap();
        assert_eq!(count(&conn, "read_articles"), 0);
    }
}
