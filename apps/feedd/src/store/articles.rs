use rusqlite::{Connection, OptionalExtension, Row, params};

const LATEST_SQL: &str = "SELECT a.id, a.feed_id, a.title, a.published_at, r.article_id IS NOT NULL FROM feeds f JOIN articles a ON a.id IN (SELECT x.id FROM articles x WHERE x.feed_id = f.id AND (f.level = 'now' OR x.fetched_at < ?2) ORDER BY x.published_at DESC, x.id DESC LIMIT 3) LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.user_id = ?1 AND f.level <> 'saved'";

const FEED_FIRST_PAGE_SQL: &str = "SELECT a.id, a.title, a.published_at, r.article_id IS NOT NULL FROM articles a LEFT JOIN read_articles r ON r.article_id = a.id WHERE a.feed_id = ?2 AND EXISTS (SELECT 1 FROM feeds f WHERE f.id = ?2 AND f.user_id = ?1) ORDER BY a.published_at DESC, a.id DESC LIMIT ?3";

const FEED_NEXT_PAGE_SQL: &str = "SELECT a.id, a.title, a.published_at, r.article_id IS NOT NULL FROM articles a LEFT JOIN read_articles r ON r.article_id = a.id WHERE a.feed_id = ?2 AND EXISTS (SELECT 1 FROM feeds f WHERE f.id = ?2 AND f.user_id = ?1) AND (a.published_at, a.id) < (?3, ?4) ORDER BY a.published_at DESC, a.id DESC LIMIT ?5";

const FIND_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, a.title, a.url, a.published_at, a.content, r.article_id IS NOT NULL FROM articles a JOIN feeds f ON f.id = a.feed_id LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.user_id = ?1 AND a.id = ?2";

const INSERT_ARTICLE_SQL: &str = "INSERT INTO articles (feed_id, dedup_key, title, url, published_at, fetched_at, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (feed_id, dedup_key) DO NOTHING";

pub struct NewArticle<'a> {
    pub dedup_key: &'a str,
    pub title: &'a str,
    pub url: Option<&'a str>,
    pub published_at: i64,
    pub fetched_at: i64,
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

pub struct LatestPost {
    pub id: i64,
    pub feed_id: i64,
    pub title: String,
    pub published_at: i64,
    pub is_read: bool,
}

pub struct FeedPage {
    pub user_id: i64,
    pub feed_id: i64,
    pub before: Option<Cursor>,
    pub limit: i64,
}

pub struct FeedArticle {
    pub id: i64,
    pub title: String,
    pub published_at: i64,
    pub is_read: bool,
}

pub struct Article {
    pub summary: ArticleSummary,
    pub content: String,
    pub is_read: bool,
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
            article.fetched_at,
            article.content
        ],
    )?;
    Ok(inserted > 0)
}

pub fn latest_for_user(
    conn: &Connection,
    user_id: i64,
    week_start: i64,
) -> rusqlite::Result<Vec<LatestPost>> {
    let mut statement = conn.prepare(LATEST_SQL)?;
    let rows = statement.query_map(params![user_id, week_start], |row| {
        Ok(LatestPost {
            id: row.get(0)?,
            feed_id: row.get(1)?,
            title: row.get(2)?,
            published_at: row.get(3)?,
            is_read: row.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn list_for_feed(conn: &Connection, page: &FeedPage) -> rusqlite::Result<Vec<FeedArticle>> {
    match &page.before {
        None => query_feed_first_page(conn, page),
        Some(cursor) => query_feed_next_page(conn, page, cursor),
    }
}

fn query_feed_first_page(conn: &Connection, page: &FeedPage) -> rusqlite::Result<Vec<FeedArticle>> {
    let mut statement = conn.prepare(FEED_FIRST_PAGE_SQL)?;
    let params = params![page.user_id, page.feed_id, page.limit];
    let rows = statement.query_map(params, feed_article_from_row)?;
    rows.collect()
}

fn query_feed_next_page(
    conn: &Connection,
    page: &FeedPage,
    cursor: &Cursor,
) -> rusqlite::Result<Vec<FeedArticle>> {
    let mut statement = conn.prepare(FEED_NEXT_PAGE_SQL)?;
    let params = params![
        page.user_id,
        page.feed_id,
        cursor.published_at,
        cursor.id,
        page.limit
    ];
    let rows = statement.query_map(params, feed_article_from_row)?;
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
            is_read: row.get(8)?,
        })
    })
    .optional()
}

fn feed_article_from_row(row: &Row) -> rusqlite::Result<FeedArticle> {
    Ok(FeedArticle {
        id: row.get(0)?,
        title: row.get(1)?,
        published_at: row.get(2)?,
        is_read: row.get(3)?,
    })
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
    use crate::store::read_marks;
    use crate::store::test_support::{add_feed, add_user, open};
    use std::cmp::Reverse;

    const URL: &str = "https://example.com/feed.xml";
    const OTHER_URL: &str = "https://other.example/feed.xml";
    const WEEK: i64 = 1_000;

    fn article(dedup_key: &str, published_at: i64) -> NewArticle<'_> {
        NewArticle {
            dedup_key,
            title: dedup_key,
            url: Some("https://example.com/post"),
            published_at,
            fetched_at: published_at,
            content: "<p>body</p>",
        }
    }

    fn insert_article(conn: &Connection, feed_id: i64, dedup_key: &str, published_at: i64) -> i64 {
        insert_new(conn, feed_id, &article(dedup_key, published_at)).unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn duplicate_dedup_key_is_not_inserted_twice() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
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
        let feed = add_feed(&conn, alice, URL);
        let article_id = insert_article(&conn, feed, "a", 10);
        assert_eq!(latest_for_user(&conn, alice, WEEK).unwrap().len(), 1);
        assert!(latest_for_user(&conn, bob, WEEK).unwrap().is_empty());
        assert!(find_for_user(&conn, alice, article_id).unwrap().is_some());
        assert!(find_for_user(&conn, bob, article_id).unwrap().is_none());
    }

    fn latest_titles(conn: &Connection, user_id: i64) -> Vec<String> {
        let mut posts = latest_for_user(conn, user_id, WEEK).unwrap();
        posts.sort_by_key(|post| (post.feed_id, Reverse((post.published_at, post.id))));
        posts.into_iter().map(|post| post.title).collect()
    }

    #[test]
    fn latest_keeps_only_the_newest_three_posts_of_each_feed() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let other = add_feed(&conn, user, OTHER_URL);
        for (key, published) in [("a", 10), ("b", 20), ("c", 30), ("d", 40), ("e", 50)] {
            insert_new(&conn, feed, &article(key, published)).unwrap();
        }
        insert_new(&conn, other, &article("only", 5)).unwrap();
        assert_eq!(latest_titles(&conn, user), ["e", "d", "c", "only"]);
    }

    #[test]
    fn latest_breaks_publish_ties_by_newest_id() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        for key in ["a", "b", "c", "d"] {
            insert_new(&conn, feed, &article(key, 10)).unwrap();
        }
        assert_eq!(latest_titles(&conn, user), ["d", "c", "b"]);
    }

    #[test]
    fn latest_reports_read_marks_for_the_asking_user_only() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, URL);
        let bobs = add_feed(&conn, bob, URL);
        let alices_article = insert_article(&conn, alices, "a", 10);
        insert_article(&conn, bobs, "a", 10);
        read_marks::mark(&conn, alice, alices_article, 1).unwrap();
        let flag = |user| latest_for_user(&conn, user, WEEK).unwrap()[0].is_read;
        assert!(flag(alice));
        assert!(!flag(bob));
    }

    #[test]
    fn latest_ignores_feeds_the_user_does_not_subscribe_to() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, URL);
        let private = add_feed(&conn, bob, "https://private.example/feed.xml");
        insert_new(&conn, feed, &article("public", 10)).unwrap();
        insert_new(&conn, private, &article("secret", 10)).unwrap();
        assert_eq!(latest_titles(&conn, alice), ["public"]);
        assert_eq!(latest_titles(&conn, bob), ["secret"]);
    }

    fn set_level(conn: &Connection, feed_id: i64, level: &str) {
        conn.execute(
            "UPDATE feeds SET level = ?2, level_is_manual = 1 WHERE id = ?1",
            params![feed_id, level],
        )
        .unwrap();
    }

    fn insert_fetched(conn: &Connection, feed_id: i64, key: &str, times: (i64, i64)) {
        let fetched = NewArticle {
            fetched_at: times.1,
            ..article(key, times.0)
        };
        insert_new(conn, feed_id, &fetched).unwrap();
    }

    #[test]
    fn latest_of_a_weekly_feed_leaves_out_articles_fetched_since_the_week_started() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        set_level(&conn, feed, "weekly");
        insert_fetched(&conn, feed, "released", (10, WEEK - 1));
        insert_fetched(&conn, feed, "on-monday", (20, WEEK));
        insert_fetched(&conn, feed, "held", (30, WEEK + 500));
        assert_eq!(latest_titles(&conn, user), ["released"]);
    }

    #[test]
    fn held_articles_of_a_weekly_feed_do_not_take_one_of_the_three_places() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        set_level(&conn, feed, "weekly");
        for (key, published) in [("a", 10), ("b", 20), ("c", 30), ("d", 40)] {
            insert_fetched(&conn, feed, key, (published, WEEK - 1));
        }
        insert_fetched(&conn, feed, "held-newest", (50, WEEK));
        assert_eq!(latest_titles(&conn, user), ["d", "c", "b"]);
    }

    #[test]
    fn latest_of_a_now_feed_ignores_the_week() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        insert_fetched(&conn, feed, "old", (10, WEEK - 1));
        insert_fetched(&conn, feed, "new", (20, WEEK + 500));
        assert_eq!(latest_titles(&conn, user), ["new", "old"]);
    }

    #[test]
    fn latest_leaves_out_saved_feeds() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let shown = add_feed(&conn, user, URL);
        let saved = add_feed(&conn, user, OTHER_URL);
        insert_fetched(&conn, shown, "shown", (10, WEEK - 1));
        insert_fetched(&conn, saved, "saved", (10, WEEK - 1));
        set_level(&conn, saved, "saved");
        assert_eq!(latest_titles(&conn, user), ["shown"]);
        assert_eq!(
            list_for_feed(&conn, &feed_page(user, saved, None, 50))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn latest_uses_the_feed_index_without_sorting() {
        let conn = open();
        let plan = query_plan(&conn, LATEST_SQL, params![1, WEEK]);
        assert!(plan.contains("articles_by_feed_published"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        assert!(!plan.contains("SCAN"), "{plan}");
    }

    fn feed_page(user_id: i64, feed_id: i64, before: Option<Cursor>, limit: i64) -> FeedPage {
        FeedPage {
            user_id,
            feed_id,
            before,
            limit,
        }
    }

    fn titles(articles: &[FeedArticle]) -> Vec<&str> {
        articles.iter().map(|item| item.title.as_str()).collect()
    }

    #[test]
    fn feed_page_lists_one_feed_newest_first_with_ties_by_id() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let other = add_feed(&conn, user, OTHER_URL);
        for (key, published) in [("old", 10), ("tie-1", 20), ("tie-2", 20), ("new", 30)] {
            insert_new(&conn, feed, &article(key, published)).unwrap();
        }
        insert_new(&conn, other, &article("elsewhere", 99)).unwrap();
        let listed = list_for_feed(&conn, &feed_page(user, feed, None, 50)).unwrap();
        assert_eq!(titles(&listed), ["new", "tie-2", "tie-1", "old"]);
    }

    #[test]
    fn feed_page_follows_the_cursor_without_gaps() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        for (key, published) in [("a", 30), ("b", 20), ("c", 20), ("d", 10)] {
            insert_new(&conn, feed, &article(key, published)).unwrap();
        }
        let first = list_for_feed(&conn, &feed_page(user, feed, None, 2)).unwrap();
        assert_eq!(titles(&first), ["a", "c"]);
        let last = first.last().unwrap();
        let cursor = Cursor {
            published_at: last.published_at,
            id: last.id,
        };
        let second = list_for_feed(&conn, &feed_page(user, feed, Some(cursor), 2)).unwrap();
        assert_eq!(titles(&second), ["b", "d"]);
    }

    #[test]
    fn feed_page_reports_read_marks_for_the_asking_user_only() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_feed(&conn, alice, URL);
        let bobs = add_feed(&conn, bob, URL);
        let read_id = insert_article(&conn, alices, "a", 10);
        insert_article(&conn, alices, "b", 20);
        insert_article(&conn, bobs, "a", 10);
        insert_article(&conn, bobs, "b", 20);
        read_marks::mark(&conn, alice, read_id, 1).unwrap();
        let for_alice = list_for_feed(&conn, &feed_page(alice, alices, None, 50)).unwrap();
        let for_bob = list_for_feed(&conn, &feed_page(bob, bobs, None, 50)).unwrap();
        let flags =
            |items: &[FeedArticle]| items.iter().map(|item| item.is_read).collect::<Vec<_>>();
        assert_eq!(flags(&for_alice), [false, true]);
        assert_eq!(flags(&for_bob), [false, false]);
    }

    #[test]
    fn feed_page_is_empty_for_a_user_who_is_not_subscribed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, URL);
        insert_new(&conn, feed, &article("a", 10)).unwrap();
        let cursor = Cursor {
            published_at: 99,
            id: 99,
        };
        assert!(
            list_for_feed(&conn, &feed_page(bob, feed, None, 50))
                .unwrap()
                .is_empty()
        );
        assert!(
            list_for_feed(&conn, &feed_page(bob, feed, Some(cursor), 50))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            list_for_feed(&conn, &feed_page(alice, feed, None, 50))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn feed_page_uses_the_feed_index_without_sorting() {
        let conn = open();
        let first = query_plan(&conn, FEED_FIRST_PAGE_SQL, params![1, 2, 50]);
        let next = query_plan(&conn, FEED_NEXT_PAGE_SQL, params![1, 2, 3, 4, 50]);
        for plan in [first, next] {
            assert!(plan.contains("articles_by_feed_published"), "{plan}");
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
