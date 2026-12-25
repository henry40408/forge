use crate::level::Level;
use crate::store::home::is_less;
use rusqlite::{Connection, named_params, params};

const DELETE_FEED_SQL: &str = "DELETE FROM feeds WHERE id = ?2 AND user_id = ?1";

const LIST_SQL: &str = concat!(
    "SELECT f.id, f.url, f.title, f.site_url, f.fetch_status, f.fetch_error, f.checked_at, (SELECT max(published_at) FROM articles WHERE feed_id = f.id), f.level, ",
    is_less!(),
    " FROM feeds f WHERE f.user_id = :user ORDER BY CASE WHEN trim(f.title) = '' THEN f.url ELSE f.title END"
);

const IS_SUBSCRIBED_SQL: &str =
    "SELECT EXISTS (SELECT 1 FROM feeds WHERE user_id = ?1 AND url = ?2)";

pub struct Subscription {
    pub feed_id: i64,
    pub feed_url: String,
    pub title: String,
    pub site_url: String,
    pub fetch_status: String,
    pub fetch_error: Option<String>,
    pub checked_at: Option<i64>,
    pub last_published_at: Option<i64>,
    pub level: Level,
    pub is_less: bool,
}

pub fn unsubscribe(conn: &Connection, user_id: i64, feed_id: i64) -> rusqlite::Result<bool> {
    let removed = conn.execute(DELETE_FEED_SQL, params![user_id, feed_id])?;
    Ok(removed > 0)
}

pub fn is_subscribed(conn: &Connection, user_id: i64, feed_url: &str) -> rusqlite::Result<bool> {
    conn.query_row(IS_SUBSCRIBED_SQL, params![user_id, feed_url], |row| {
        row.get(0)
    })
}

pub fn list_for_user(
    conn: &Connection,
    user_id: i64,
    start: i64,
) -> rusqlite::Result<Vec<Subscription>> {
    let mut statement = conn.prepare(LIST_SQL)?;
    let params = named_params! { ":user": user_id, ":start": start };
    let rows = statement.query_map(params, |row| {
        Ok(Subscription {
            feed_id: row.get(0)?,
            feed_url: row.get(1)?,
            title: row.get(2)?,
            site_url: row.get(3)?,
            fetch_status: row.get(4)?,
            fetch_error: row.get(5)?,
            checked_at: row.get(6)?,
            last_published_at: row.get(7)?,
            level: row.get(8)?,
            is_less: row.get(9)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::feed_display_name;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::read_marks;
    use crate::store::test_support::{add_feed, add_user, open};

    const URL: &str = "https://example.com/feed.xml";

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn add_titled_feed(conn: &Connection, user_id: i64, url: &str, title: &str) -> i64 {
        let feed = add_feed(conn, user_id, url);
        conn.execute(
            "UPDATE feeds SET title = ?1 WHERE id = ?2",
            params![title, feed],
        )
        .unwrap();
        feed
    }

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

    fn read_mark_articles(conn: &Connection) -> Vec<i64> {
        let mut statement = conn
            .prepare("SELECT article_id FROM read_articles ORDER BY article_id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn list_is_isolated_per_user() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        add_feed(&conn, alice, URL);
        assert_eq!(list_for_user(&conn, alice, 0).unwrap().len(), 1);
        assert!(list_for_user(&conn, bob, 0).unwrap().is_empty());
    }

    #[test]
    fn times_belong_to_that_feed_only_even_when_another_user_has_the_same_url() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, URL);
        let other = add_feed(&conn, bob, URL);
        let articles = format!(
            "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES ({feed}, 'a', 'A', 100, 0, ''), ({feed}, 'b', 'B', 300, 0, ''), ({other}, 'c', 'C', 900, 0, '')"
        );
        conn.execute_batch(&articles).unwrap();
        conn.execute("UPDATE feeds SET checked_at = 700 WHERE id = ?1", [feed])
            .unwrap();
        let listed = list_for_user(&conn, alice, 0).unwrap();
        assert_eq!(listed[0].checked_at, Some(700));
        assert_eq!(listed[0].last_published_at, Some(300));
    }

    #[test]
    fn last_published_is_none_without_articles() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        add_feed(&conn, alice, URL);
        let listed = list_for_user(&conn, alice, 0).unwrap();
        assert_eq!(listed[0].last_published_at, None);
    }

    #[test]
    fn list_orders_by_the_displayed_name_so_a_blank_title_sorts_by_its_url() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        add_titled_feed(&conn, alice, "https://b.example/feed", "b-site");
        add_titled_feed(&conn, alice, "https://a.example/feed", "");
        add_titled_feed(&conn, alice, "https://c.example/feed", "c-site");
        let names: Vec<String> = list_for_user(&conn, alice, 0)
            .unwrap()
            .iter()
            .map(|subscription| feed_display_name(&subscription.title, &subscription.feed_url))
            .collect();
        assert_eq!(names, ["b-site", "c-site", "https://a.example/feed"]);
    }

    #[test]
    fn unsubscribe_keeps_the_other_users_row_for_the_same_url() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, URL);
        let bobs = add_feed(&conn, bob, URL);
        assert!(unsubscribe(&conn, alice, alices).unwrap());
        assert_eq!(count(&conn, "feeds"), 1);
        assert!(list_for_user(&conn, alice, 0).unwrap().is_empty());
        let remaining = list_for_user(&conn, bob, 0).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].feed_id, bobs);
    }

    #[test]
    fn unsubscribe_deletes_the_feed_articles_and_favicon() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, alice, URL);
        add_article(&conn, feed);
        conn.execute(
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (?1, 'image/png', x'00', 1)",
            [feed],
        )
        .unwrap();
        assert_eq!(count(&conn, "articles"), 1);
        assert_eq!(count(&conn, "favicons"), 1);
        assert!(unsubscribe(&conn, alice, feed).unwrap());
        assert_eq!(count(&conn, "feeds"), 0);
        assert_eq!(count(&conn, "articles"), 0);
        assert_eq!(count(&conn, "favicons"), 0);
    }

    #[test]
    fn unsubscribing_another_users_feed_changes_nothing() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, URL);
        let before = conn.total_changes();
        assert!(!unsubscribe(&conn, bob, feed).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(count(&conn, "feeds"), 1);
        assert!(unsubscribe(&conn, alice, feed).unwrap());
        assert_eq!(count(&conn, "feeds"), 0);
    }

    #[test]
    fn unsubscribing_unknown_feed_changes_nothing() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, alice, URL);
        assert!(!unsubscribe(&conn, alice, feed + 1).unwrap());
        assert_eq!(count(&conn, "feeds"), 1);
    }

    #[test]
    fn unsubscribe_removes_only_that_feeds_marks() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let removed = add_feed(&conn, alice, URL);
        let kept = add_feed(&conn, alice, "https://example.com/other.xml");
        let bobs = add_feed(&conn, bob, URL);
        let in_removed = add_article(&conn, removed);
        let in_kept = add_article(&conn, kept);
        let in_bobs = add_article(&conn, bobs);
        for (user, article) in [(alice, in_removed), (alice, in_kept), (bob, in_bobs)] {
            read_marks::open(&conn, user, article, 1).unwrap();
        }
        assert_eq!(read_mark_articles(&conn).len(), 3);
        assert!(unsubscribe(&conn, alice, removed).unwrap());
        assert_eq!(read_mark_articles(&conn), [in_kept, in_bobs]);
    }

    #[test]
    fn resubscribing_gives_a_new_row_with_unread_articles() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, alice, URL);
        let article = add_article(&conn, feed);
        read_marks::open(&conn, alice, article, 1).unwrap();
        assert!(is_read(&conn, alice, article));
        assert!(unsubscribe(&conn, alice, feed).unwrap());
        let resubscribed = add_feed(&conn, alice, URL);
        assert_ne!(resubscribed, feed);
        let new_article = add_article(&conn, resubscribed);
        assert_ne!(new_article, article);
        assert!(!is_read(&conn, alice, article));
        assert!(!is_read(&conn, alice, new_article));
    }

    #[test]
    fn unsubscribe_leaves_no_read_marks() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, alice, URL);
        let article = add_article(&conn, feed);
        read_marks::open(&conn, alice, article, 1).unwrap();
        assert_eq!(count(&conn, "read_articles"), 1);
        assert!(unsubscribe(&conn, alice, feed).unwrap());
        assert_eq!(count(&conn, "read_articles"), 0);
    }

    #[test]
    fn abandoned_unsubscribe_keeps_marks() {
        let mut conn = open();
        let alice = add_user(&conn, "alice");
        let feed = add_feed(&conn, alice, URL);
        let article = add_article(&conn, feed);
        read_marks::open(&conn, alice, article, 1).unwrap();
        let tx = conn.transaction().unwrap();
        assert!(unsubscribe(&tx, alice, feed).unwrap());
        drop(tx);
        assert!(is_read(&conn, alice, article));
    }

    #[test]
    fn a_url_is_subscribed_only_for_the_user_who_added_it() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        add_feed(&conn, alice, "https://a.example/feed");
        assert!(is_subscribed(&conn, alice, "https://a.example/feed").unwrap());
        assert!(!is_subscribed(&conn, bob, "https://a.example/feed").unwrap());
        assert!(!is_subscribed(&conn, alice, "https://b.example/feed").unwrap());
    }
}
