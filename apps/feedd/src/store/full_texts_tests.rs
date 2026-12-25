use crate::excerpt::searchable_text;
use crate::store::articles::{NewArticle, find_for_user, insert_new};
use crate::store::full_texts::{FullText, NewFullText, delete, find, save};
use crate::store::subscriptions::unsubscribe;
use crate::store::test_support::{add_feed, add_user, open};
use crate::store::texts::fill_missing;
use rusqlite::Connection;

const URL: &str = "https://example.com/feed.xml";
const FEED_CONTENT: &str = "<p>feed <b>summary</b></p>";
const FULL_CONTENT: &str = "<p>the whole story</p>";
const FULL_TEXT: &str = "the whole story";

struct Seeded {
    conn: Connection,
    alice: i64,
    bob: i64,
    feed: i64,
    article: i64,
}

fn seeded() -> Seeded {
    let conn = open();
    let alice = add_user(&conn, "alice");
    let bob = add_user(&conn, "bob");
    let feed = add_feed(&conn, alice, URL);
    let article = NewArticle {
        dedup_key: "a",
        title: "A",
        url: Some("https://example.com/a"),
        published_at: 1,
        fetched_at: 1,
        content: FEED_CONTENT,
    };
    assert!(insert_new(&conn, feed, &article).unwrap());
    let article = conn.last_insert_rowid();
    Seeded {
        conn,
        alice,
        bob,
        feed,
        article,
    }
}

fn save_as(seeded: &mut Seeded, user_id: i64, content: &str) -> bool {
    let new = NewFullText {
        user_id,
        article_id: seeded.article,
        content,
        text: &searchable_text(content),
        fetched_at: 100,
    };
    save(&mut seeded.conn, &new).unwrap()
}

fn saved() -> Seeded {
    let mut seeded = seeded();
    let alice = seeded.alice;
    assert!(save_as(&mut seeded, alice, FULL_CONTENT));
    seeded
}

fn found(seeded: &Seeded, user_id: i64) -> Option<FullText> {
    find(&seeded.conn, user_id, seeded.article).unwrap()
}

fn stored_text(conn: &Connection) -> String {
    conn.query_row("SELECT text FROM article_texts", [], |row| row.get(0))
        .unwrap()
}

fn full_text_rows(conn: &Connection) -> i64 {
    conn.query_row("SELECT count(*) FROM full_texts", [], |row| row.get(0))
        .unwrap()
}

fn feed_content(conn: &Connection) -> String {
    conn.query_row("SELECT content FROM articles", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_article_has_no_full_text_before_it_is_saved() {
    let seeded = seeded();
    assert!(found(&seeded, seeded.alice).is_none());
}

#[test]
fn a_saved_full_text_is_found_with_its_fetch_time() {
    let seeded = saved();
    let full = found(&seeded, seeded.alice).unwrap();
    assert_eq!(full.content, FULL_CONTENT);
    assert_eq!(full.fetched_at, 100);
}

#[test]
fn another_user_does_not_find_the_full_text() {
    let seeded = saved();
    assert!(found(&seeded, seeded.bob).is_none());
}

#[test]
fn another_user_cannot_save_a_full_text() {
    let mut seeded = seeded();
    let bob = seeded.bob;
    assert!(!save_as(&mut seeded, bob, FULL_CONTENT));
    assert_eq!(full_text_rows(&seeded.conn), 0);
    assert_eq!(stored_text(&seeded.conn), searchable_text(FEED_CONTENT));
}

#[test]
fn another_user_cannot_replace_a_full_text() {
    let mut seeded = saved();
    let bob = seeded.bob;
    assert!(!save_as(&mut seeded, bob, "<p>bob was here</p>"));
    assert_eq!(found(&seeded, seeded.alice).unwrap().content, FULL_CONTENT);
    assert_eq!(stored_text(&seeded.conn), FULL_TEXT);
}

#[test]
fn saving_after_unsubscribing_writes_nothing() {
    let mut seeded = seeded();
    let alice = seeded.alice;
    assert!(unsubscribe(&seeded.conn, alice, seeded.feed).unwrap());
    assert!(!save_as(&mut seeded, alice, FULL_CONTENT));
    assert_eq!(full_text_rows(&seeded.conn), 0);
}

#[test]
fn saving_again_replaces_the_full_text() {
    let mut seeded = saved();
    let new = NewFullText {
        user_id: seeded.alice,
        article_id: seeded.article,
        content: "<p>second</p>",
        text: "second",
        fetched_at: 200,
    };
    assert!(save(&mut seeded.conn, &new).unwrap());
    let full = found(&seeded, seeded.alice).unwrap();
    assert_eq!(full.content, "<p>second</p>");
    assert_eq!(full.fetched_at, 200);
    assert_eq!(full_text_rows(&seeded.conn), 1);
    assert_eq!(stored_text(&seeded.conn), "second");
}

#[test]
fn saving_leaves_the_feed_content_untouched() {
    let seeded = saved();
    assert_eq!(feed_content(&seeded.conn), FEED_CONTENT);
    let article = find_for_user(&seeded.conn, seeded.alice, seeded.article)
        .unwrap()
        .unwrap();
    assert_eq!(article.content, FEED_CONTENT);
}

fn article_row(conn: &Connection) -> String {
    conn.query_row(
        "SELECT json_array(id, feed_id, dedup_key, title, url, published_at, fetched_at, content) FROM articles",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn saving_changes_nothing_in_the_article_row() {
    let mut seeded = seeded();
    let before = article_row(&seeded.conn);
    let alice = seeded.alice;
    assert!(save_as(&mut seeded, alice, FULL_CONTENT));
    assert_eq!(article_row(&seeded.conn), before);
}

fn opened_at(conn: &Connection) -> i64 {
    conn.query_row("SELECT opened_at FROM read_articles", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn saving_and_deleting_keep_when_the_article_was_opened() {
    let mut seeded = seeded();
    seeded
        .conn
        .execute(
            "INSERT INTO read_articles (article_id, opened_at) VALUES (?1, 7)",
            [seeded.article],
        )
        .unwrap();
    let alice = seeded.alice;
    assert!(save_as(&mut seeded, alice, FULL_CONTENT));
    assert_eq!(opened_at(&seeded.conn), 7);
    assert!(delete(&mut seeded.conn, alice, seeded.article).unwrap());
    assert_eq!(opened_at(&seeded.conn), 7);
}

#[test]
fn the_article_text_follows_the_saved_full_text() {
    let seeded = saved();
    assert_eq!(stored_text(&seeded.conn), FULL_TEXT);
}

#[test]
fn filling_missing_texts_keeps_the_full_text_as_the_article_text() {
    let mut seeded = saved();
    fill_missing(&mut seeded.conn).unwrap();
    assert_eq!(stored_text(&seeded.conn), FULL_TEXT);
}

#[test]
fn deleting_removes_the_full_text_and_restores_the_feed_text() {
    let mut seeded = saved();
    assert!(delete(&mut seeded.conn, seeded.alice, seeded.article).unwrap());
    assert!(found(&seeded, seeded.alice).is_none());
    assert_eq!(full_text_rows(&seeded.conn), 0);
    assert_eq!(stored_text(&seeded.conn), searchable_text(FEED_CONTENT));
    assert_eq!(feed_content(&seeded.conn), FEED_CONTENT);
}

#[test]
fn deleting_without_a_full_text_succeeds_and_keeps_the_text() {
    let mut seeded = seeded();
    assert!(delete(&mut seeded.conn, seeded.alice, seeded.article).unwrap());
    assert_eq!(stored_text(&seeded.conn), searchable_text(FEED_CONTENT));
}

#[test]
fn another_user_cannot_delete_a_full_text() {
    let mut seeded = saved();
    assert!(!delete(&mut seeded.conn, seeded.bob, seeded.article).unwrap());
    assert!(found(&seeded, seeded.alice).is_some());
    assert_eq!(stored_text(&seeded.conn), FULL_TEXT);
}

#[test]
fn deleting_for_an_unknown_article_reports_nothing_of_this_user() {
    let mut seeded = saved();
    assert!(!delete(&mut seeded.conn, seeded.alice, seeded.article + 1).unwrap());
    assert_eq!(full_text_rows(&seeded.conn), 1);
}

fn refuse_text_changes(conn: &Connection) {
    for operation in ["INSERT", "UPDATE", "DELETE"] {
        conn.execute_batch(&format!(
            "CREATE TRIGGER refuse_{operation} BEFORE {operation} ON article_texts BEGIN SELECT RAISE(ABORT, 'refused'); END"
        ))
        .unwrap();
    }
}

#[test]
fn a_full_text_is_not_saved_when_its_article_text_cannot_be() {
    let mut seeded = seeded();
    refuse_text_changes(&seeded.conn);
    let new = NewFullText {
        user_id: seeded.alice,
        article_id: seeded.article,
        content: FULL_CONTENT,
        text: FULL_TEXT,
        fetched_at: 100,
    };
    assert!(save(&mut seeded.conn, &new).is_err());
    assert_eq!(full_text_rows(&seeded.conn), 0);
}

#[test]
fn a_full_text_is_not_deleted_when_the_article_text_cannot_be_restored() {
    let mut seeded = saved();
    refuse_text_changes(&seeded.conn);
    assert!(delete(&mut seeded.conn, seeded.alice, seeded.article).is_err());
    assert_eq!(full_text_rows(&seeded.conn), 1);
}

#[test]
fn unsubscribing_deletes_the_full_text() {
    let seeded = saved();
    assert!(unsubscribe(&seeded.conn, seeded.alice, seeded.feed).unwrap());
    assert_eq!(full_text_rows(&seeded.conn), 0);
}

#[test]
fn deleting_the_article_or_user_deletes_the_full_text() {
    for delete_sql in ["DELETE FROM articles", "DELETE FROM users"] {
        let seeded = saved();
        seeded.conn.execute_batch(delete_sql).unwrap();
        assert_eq!(full_text_rows(&seeded.conn), 0, "{delete_sql}");
    }
}
