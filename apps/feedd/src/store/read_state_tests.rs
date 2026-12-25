use crate::store::articles::{NewArticle, insert_new};
use crate::store::home::{candidates, cards, kept};
use crate::store::read_marks;
use crate::store::test_support::{add_feed, add_user, open};
use crate::store::texts::fill_missing;
use rusqlite::{Connection, OptionalExtension, params};

const START: i64 = 1_700_000_400;
const DAY: i64 = 86_400;
const URL: &str = "https://example.com/feed.xml";

fn add_article(conn: &Connection, feed_id: i64, key: &str) -> i64 {
    let article = NewArticle {
        dedup_key: key,
        title: key,
        url: None,
        published_at: START - 100,
        fetched_at: START - 100,
        content: "",
    };
    insert_new(conn, feed_id, &article).unwrap();
    conn.query_row(
        "SELECT id FROM articles WHERE feed_id = ?1 AND dedup_key = ?2",
        params![feed_id, key],
        |row| row.get(0),
    )
    .unwrap()
}

fn state_of(conn: &Connection, article_id: i64) -> Option<Option<i64>> {
    conn.query_row(
        "SELECT opened_at FROM read_articles WHERE article_id = ?1",
        [article_id],
        |row| row.get(0),
    )
    .optional()
    .unwrap()
}

fn one_user() -> (Connection, i64, i64) {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = add_feed(&conn, user, URL);
    (conn, user, feed)
}

struct TwoUsers {
    conn: Connection,
    alice: i64,
    bob: i64,
    alices: i64,
    bobs: i64,
}

fn two_users() -> TwoUsers {
    let conn = open();
    let alice = add_user(&conn, "alice");
    let bob = add_user(&conn, "bob");
    let alices = add_article(&conn, add_feed(&conn, alice, URL), "a");
    let bobs = add_article(&conn, add_feed(&conn, bob, URL), "a");
    TwoUsers {
        conn,
        alice,
        bob,
        alices,
        bobs,
    }
}

#[test]
fn opening_records_when_the_article_was_first_opened() {
    let (conn, user, feed) = one_user();
    let article = add_article(&conn, feed, "a");
    assert_eq!(state_of(&conn, article), None);
    read_marks::open(&conn, user, article, 100).unwrap();
    assert_eq!(state_of(&conn, article), Some(Some(100)));
    let before = conn.total_changes();
    read_marks::open(&conn, user, article, 200).unwrap();
    assert_eq!(state_of(&conn, article), Some(Some(100)));
    assert_eq!(conn.total_changes(), before);
}

#[test]
fn opening_an_article_marked_read_counts_as_opening_it() {
    let (conn, user, feed) = one_user();
    let article = add_article(&conn, feed, "a");
    read_marks::mark(&conn, user, &[article], true).unwrap();
    assert_eq!(state_of(&conn, article), Some(None));
    read_marks::open(&conn, user, article, 100).unwrap();
    assert_eq!(state_of(&conn, article), Some(Some(100)));
}

#[test]
fn opening_another_users_article_writes_nothing() {
    let users = two_users();
    let before = users.conn.total_changes();
    read_marks::open(&users.conn, users.alice, users.bobs, 100).unwrap();
    assert_eq!(users.conn.total_changes(), before);
    read_marks::mark(&users.conn, users.bob, &[users.bobs], true).unwrap();
    read_marks::open(&users.conn, users.alice, users.bobs, 100).unwrap();
    assert_eq!(state_of(&users.conn, users.bobs), Some(None));
}

#[test]
fn marking_read_counts_only_the_articles_that_change() {
    let (conn, user, feed) = one_user();
    let opened = add_article(&conn, feed, "opened");
    let marked = add_article(&conn, feed, "marked");
    let unread = add_article(&conn, feed, "unread");
    let untouched = add_article(&conn, feed, "untouched");
    read_marks::open(&conn, user, opened, 100).unwrap();
    assert_eq!(read_marks::mark(&conn, user, &[marked], true).unwrap(), 1);
    let ids = [opened, marked, unread, unread, 9_999];
    assert_eq!(read_marks::mark(&conn, user, &ids, true).unwrap(), 1);
    assert_eq!(state_of(&conn, opened), Some(Some(100)));
    assert_eq!(state_of(&conn, marked), Some(None));
    assert_eq!(state_of(&conn, unread), Some(None));
    assert_eq!(state_of(&conn, untouched), None);
}

#[test]
fn marking_unread_removes_the_record_and_counts_only_the_read_ones() {
    let (conn, user, feed) = one_user();
    let opened = add_article(&conn, feed, "opened");
    let marked = add_article(&conn, feed, "marked");
    let unread = add_article(&conn, feed, "unread");
    let other = add_article(&conn, feed, "other");
    read_marks::open(&conn, user, opened, 100).unwrap();
    read_marks::open(&conn, user, other, 100).unwrap();
    read_marks::mark(&conn, user, &[marked], true).unwrap();
    let ids = [opened, marked, unread, 9_999];
    assert_eq!(read_marks::mark(&conn, user, &ids, false).unwrap(), 2);
    for article in [opened, marked, unread] {
        assert_eq!(state_of(&conn, article), None, "{article}");
    }
    assert_eq!(state_of(&conn, other), Some(Some(100)));
}

#[test]
fn marking_never_touches_another_users_articles() {
    let users = two_users();
    let both = [users.alices, users.bobs];
    let changed = read_marks::mark(&users.conn, users.alice, &both, true).unwrap();
    assert_eq!(changed, 1);
    assert_eq!(state_of(&users.conn, users.bobs), None);
    read_marks::mark(&users.conn, users.bob, &[users.bobs], true).unwrap();
    let changed = read_marks::mark(&users.conn, users.alice, &both, false).unwrap();
    assert_eq!(changed, 1);
    assert_eq!(state_of(&users.conn, users.alices), None);
    assert_eq!(state_of(&users.conn, users.bobs), Some(None));
}

#[test]
fn marking_no_ids_changes_nothing() {
    let (conn, user, _) = one_user();
    for read in [true, false] {
        assert_eq!(read_marks::mark(&conn, user, &[], read).unwrap(), 0);
    }
}

fn candidate_ids(conn: &Connection, user: i64) -> Vec<i64> {
    let mut ids: Vec<i64> = candidates(conn, user, START)
        .unwrap()
        .iter()
        .map(|candidate| candidate.article_id)
        .collect();
    ids.sort_unstable();
    ids
}

fn kept_ids(conn: &Connection, user: i64) -> Vec<i64> {
    kept(conn, user, START)
        .unwrap()
        .iter()
        .map(|item| item.article_id)
        .collect()
}

fn is_less(conn: &Connection, user: i64, article_id: i64) -> bool {
    candidates(conn, user, START)
        .unwrap()
        .iter()
        .find(|candidate| candidate.article_id == article_id)
        .unwrap()
        .is_less
}

fn old_automatic_site() -> (Connection, i64, i64, i64) {
    let (conn, user, feed) = one_user();
    conn.execute(
        "UPDATE feeds SET level = 'auto', counting_since = ?2 WHERE id = ?1",
        params![feed, START - 60 * DAY],
    )
    .unwrap();
    let first = add_article(&conn, feed, "first");
    let second = add_article(&conn, feed, "second");
    (conn, user, first, second)
}

#[test]
fn an_article_marked_read_leaves_the_home_page_at_once() {
    let (conn, user, feed) = one_user();
    let marked = add_article(&conn, feed, "marked");
    let unread = add_article(&conn, feed, "unread");
    read_marks::mark(&conn, user, &[marked], true).unwrap();
    assert_eq!(candidate_ids(&conn, user), [unread]);
    assert!(kept_ids(&conn, user).is_empty());
    assert!(cards(&conn, user, &[marked]).unwrap()[0].is_read);
}

#[test]
fn an_article_marked_unread_returns_to_the_home_page() {
    let (conn, user, feed) = one_user();
    let article = add_article(&conn, feed, "a");
    read_marks::open(&conn, user, article, START - DAY).unwrap();
    assert!(candidate_ids(&conn, user).is_empty());
    read_marks::mark(&conn, user, &[article], false).unwrap();
    assert_eq!(candidate_ids(&conn, user), [article]);
    assert!(!cards(&conn, user, &[article]).unwrap()[0].is_read);
}

#[test]
fn an_article_opened_in_this_batch_stays_when_marked_read() {
    let (conn, user, feed) = one_user();
    let article = add_article(&conn, feed, "a");
    read_marks::open(&conn, user, article, START).unwrap();
    read_marks::mark(&conn, user, &[article], true).unwrap();
    assert_eq!(candidate_ids(&conn, user), [article]);
}

#[test]
fn marking_read_does_not_count_as_opening_for_an_automatic_site() {
    let (conn, user, first, second) = old_automatic_site();
    read_marks::mark(&conn, user, &[first], true).unwrap();
    assert!(is_less(&conn, user, second));
}

#[test]
fn opening_after_marking_read_counts_for_an_automatic_site() {
    let (conn, user, first, second) = old_automatic_site();
    read_marks::mark(&conn, user, &[first], true).unwrap();
    read_marks::open(&conn, user, first, START - 1).unwrap();
    assert!(!is_less(&conn, user, second));
    assert_eq!(kept_ids(&conn, user), [first]);
}

#[test]
fn unmarking_the_only_opened_article_makes_an_automatic_site_less_again() {
    let (conn, user, first, second) = old_automatic_site();
    read_marks::open(&conn, user, first, START - DAY).unwrap();
    assert!(!is_less(&conn, user, second));
    read_marks::mark(&conn, user, &[first], false).unwrap();
    assert!(is_less(&conn, user, second));
}

fn add_without_text(conn: &Connection, feed_id: i64, key: &str, content: &str) -> i64 {
    conn.execute(
        "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (?1, ?2, ?2, 0, 0, ?3)",
        params![feed_id, key, content],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn text_of(conn: &Connection, article_id: i64) -> Option<String> {
    conn.query_row(
        "SELECT text FROM article_texts WHERE article_id = ?1",
        [article_id],
        |row| row.get(0),
    )
    .optional()
    .unwrap()
}

#[test]
fn every_article_without_text_gets_one_across_batches() {
    let (mut conn, _, feed) = one_user();
    let ids: Vec<i64> = (0..450)
        .map(|n| add_without_text(&conn, feed, &n.to_string(), &format!("<p>body  {n}</p>")))
        .collect();
    fill_missing(&mut conn).unwrap();
    for (n, id) in ids.iter().enumerate() {
        assert_eq!(text_of(&conn, *id), Some(format!("body {n}")), "{n}");
    }
}

#[test]
fn an_article_without_visible_text_gets_an_empty_text() {
    let (mut conn, _, feed) = one_user();
    let cases = [
        ("empty", ""),
        ("script", "<script>x()</script>"),
        ("image", "<img src=\"/a.png\">"),
    ];
    let ids: Vec<i64> = cases
        .iter()
        .map(|(key, content)| add_without_text(&conn, feed, key, content))
        .collect();
    fill_missing(&mut conn).unwrap();
    for (id, (key, _)) in ids.iter().zip(cases) {
        assert_eq!(text_of(&conn, *id).as_deref(), Some(""), "{key}");
    }
}

#[test]
fn filled_texts_include_code_and_are_not_written_twice() {
    let (mut conn, _, feed) = one_user();
    let done = add_without_text(&conn, feed, "done", "<p>new</p>");
    conn.execute(
        "INSERT INTO article_texts (article_id, text) VALUES (?1, 'kept')",
        [done],
    )
    .unwrap();
    let missing = add_without_text(&conn, feed, "missing", "<pre>cargo run</pre>");
    fill_missing(&mut conn).unwrap();
    assert_eq!(text_of(&conn, done).as_deref(), Some("kept"));
    assert_eq!(text_of(&conn, missing).as_deref(), Some("cargo run"));
    let before = conn.total_changes();
    fill_missing(&mut conn).unwrap();
    assert_eq!(conn.total_changes(), before);
}

#[test]
fn filling_an_empty_database_does_nothing() {
    let mut conn = open();
    let before = conn.total_changes();
    fill_missing(&mut conn).unwrap();
    assert_eq!(conn.total_changes(), before);
}

#[test]
fn a_new_article_without_visible_text_is_stored_with_an_empty_text() {
    let (conn, _, feed) = one_user();
    let id = add_article(&conn, feed, "bare");
    assert_eq!(text_of(&conn, id).as_deref(), Some(""));
}
