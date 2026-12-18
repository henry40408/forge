use rusqlite::{Connection, OptionalExtension, Row, params};

const FIRST_PAGE_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, a.title, a.url, a.published_at FROM articles a CROSS JOIN subscriptions s ON s.feed_id = a.feed_id JOIN feeds f ON f.id = a.feed_id WHERE s.user_id = ?1 ORDER BY a.published_at DESC, a.id DESC LIMIT ?2";

pub const NEXT_PAGE_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, a.title, a.url, a.published_at FROM articles a CROSS JOIN subscriptions s ON s.feed_id = a.feed_id JOIN feeds f ON f.id = a.feed_id WHERE s.user_id = ?1 AND (a.published_at, a.id) < (?2, ?3) ORDER BY a.published_at DESC, a.id DESC LIMIT ?4";

const FIND_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, a.title, a.url, a.published_at, a.content FROM articles a CROSS JOIN subscriptions s ON s.feed_id = a.feed_id JOIN feeds f ON f.id = a.feed_id WHERE s.user_id = ?1 AND a.id = ?2";

const INSERT_ARTICLE_SQL: &str = "INSERT INTO articles (feed_id, dedup_key, title, url, published_at, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (feed_id, dedup_key) DO NOTHING";

pub struct NewArticle<'a> {
    pub dedup_key: &'a str,
    pub title: &'a str,
    pub url: Option<&'a str>,
    pub published_at: i64,
    pub content: &'a str,
}

pub struct Cursor {
    pub published_at: i64,
    pub id: i64,
}

pub struct ArticleSummary {
    pub id: i64,
    pub feed_id: i64,
    pub feed_title: String,
    pub feed_url: String,
    pub title: String,
    pub url: Option<String>,
    pub published_at: i64,
}

pub struct Article {
    pub summary: ArticleSummary,
    pub content: String,
}

pub fn insert_new(conn: &Connection, feed_id: i64, article: &NewArticle) -> rusqlite::Result<bool> {
    let inserted = conn.execute(
        INSERT_ARTICLE_SQL,
        params![
            feed_id,
            article.dedup_key,
            article.title,
            article.url,
            article.published_at,
            article.content
        ],
    )?;
    Ok(inserted > 0)
}

pub fn list_for_user(
    conn: &Connection,
    user_id: i64,
    before: Option<Cursor>,
    limit: i64,
) -> rusqlite::Result<Vec<ArticleSummary>> {
    match before {
        None => query_first_page(conn, user_id, limit),
        Some(cursor) => query_next_page(conn, user_id, cursor, limit),
    }
}

fn query_first_page(
    conn: &Connection,
    user_id: i64,
    limit: i64,
) -> rusqlite::Result<Vec<ArticleSummary>> {
    let mut statement = conn.prepare(FIRST_PAGE_SQL)?;
    let rows = statement.query_map(params![user_id, limit], summary_from_row)?;
    rows.collect()
}

fn query_next_page(
    conn: &Connection,
    user_id: i64,
    cursor: Cursor,
    limit: i64,
) -> rusqlite::Result<Vec<ArticleSummary>> {
    let mut statement = conn.prepare(NEXT_PAGE_SQL)?;
    let params = params![user_id, cursor.published_at, cursor.id, limit];
    let rows = statement.query_map(params, summary_from_row)?;
    rows.collect()
}

pub fn find_for_user(
    conn: &Connection,
    user_id: i64,
    article_id: i64,
) -> rusqlite::Result<Option<Article>> {
    conn.query_row(FIND_SQL, params![user_id, article_id], |row| {
        Ok(Article {
            summary: summary_from_row(row)?,
            content: row.get(7)?,
        })
    })
    .optional()
}

fn summary_from_row(row: &Row) -> rusqlite::Result<ArticleSummary> {
    Ok(ArticleSummary {
        id: row.get(0)?,
        feed_id: row.get(1)?,
        feed_title: row.get(2)?,
        feed_url: row.get(3)?,
        title: row.get(4)?,
        url: row.get(5)?,
        published_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};

    fn article(dedup_key: &str, published_at: i64) -> NewArticle<'_> {
        NewArticle {
            dedup_key,
            title: dedup_key,
            url: Some("https://example.com/post"),
            published_at,
            content: "<p>body</p>",
        }
    }

    #[test]
    fn duplicate_dedup_key_is_not_inserted_twice() {
        let conn = open();
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        assert!(insert_new(&conn, feed, &article("a", 10)).unwrap());
        assert!(!insert_new(&conn, feed, &article("a", 10)).unwrap());
        let count: i64 = conn
            .query_row("SELECT count(*) FROM articles", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn users_only_see_subscribed_feeds_articles() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        insert_new(&conn, feed, &article("a", 10)).unwrap();
        subscribe(&conn, alice, feed, 0).unwrap();
        let article_id: i64 = conn
            .query_row("SELECT id FROM articles", [], |row| row.get(0))
            .unwrap();
        assert_eq!(list_for_user(&conn, alice, None, 50).unwrap().len(), 1);
        assert!(list_for_user(&conn, bob, None, 50).unwrap().is_empty());
        assert!(find_for_user(&conn, alice, article_id).unwrap().is_some());
        assert!(find_for_user(&conn, bob, article_id).unwrap().is_none());
    }

    #[test]
    fn keyset_pages_follow_published_order() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, user, feed, 0).unwrap();
        for (key, published) in [("a", 30), ("b", 20), ("c", 10)] {
            insert_new(&conn, feed, &article(key, published)).unwrap();
        }
        let first = list_for_user(&conn, user, None, 2).unwrap();
        let titles: Vec<&str> = first.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["a", "b"]);
        let last = first.last().unwrap();
        let cursor = Cursor {
            published_at: last.published_at,
            id: last.id,
        };
        let second = list_for_user(&conn, user, Some(cursor), 2).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].title, "c");
    }

    #[test]
    fn article_list_uses_published_index_without_sorting() {
        let conn = open();
        let first = query_plan(&conn, FIRST_PAGE_SQL, params![1, 50]);
        let next = query_plan(&conn, NEXT_PAGE_SQL, params![1, 1, 1, 50]);
        for plan in [first, next] {
            assert!(plan.contains("articles_by_published"), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }

    fn query_plan(conn: &Connection, sql: &str, bound: impl rusqlite::Params) -> String {
        let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let details: Vec<String> = statement
            .query_map(bound, |row| row.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        details.join("\n")
    }
}
