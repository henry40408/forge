use crate::MIGRATIONS;
use crate::excerpt::{excerpt, searchable_text};
use crate::store::texts::fill_missing;
use rusqlite::Connection;

const BEFORE_SEARCH: usize = 10;

const SETUP: &[&str] = &[
    "INSERT INTO users (id, username) VALUES (1, 'alice')",
    "INSERT INTO feeds (id, user_id, url, title, site_url) VALUES (1, 1, 'https://example.com/feed', 'Example', 'https://example.com')",
    "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 1, 'a', 'A', 0, 0, '<p>first body</p>'), (2, 1, 'b', 'B', 0, 0, ''), (3, 1, 'c', 'C', 0, 0, '<pre>code</pre>')",
    "INSERT INTO read_articles (article_id, read_at) VALUES (1, 1234), (2, 0)",
];

fn version_ten() -> Connection {
    let conn = db_migrate::open_in_memory(&MIGRATIONS[..BEFORE_SEARCH]).unwrap();
    conn.execute_batch(&SETUP.join(";")).unwrap();
    conn
}

fn migrated() -> Connection {
    let mut conn = version_ten();
    db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
    conn
}

fn number(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn version(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

#[test]
fn the_search_migration_takes_version_ten_to_eleven() {
    assert_eq!(version(&version_ten()), 10);
    assert_eq!(version(&migrated()), 11);
}

#[test]
fn read_times_survive_as_opened_times() {
    let conn = migrated();
    let mut statement = conn
        .prepare("SELECT article_id, opened_at FROM read_articles ORDER BY article_id")
        .unwrap();
    let kept: Vec<(i64, Option<i64>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(kept, [(1, Some(1234)), (2, Some(0))]);
    let old_column =
        "SELECT count(*) FROM pragma_table_info('read_articles') WHERE name = 'read_at'";
    assert_eq!(number(&conn, old_column), 0);
}

#[test]
fn an_article_can_be_read_without_having_been_opened() {
    let conn = migrated();
    conn.execute_batch("INSERT INTO read_articles (article_id, opened_at) VALUES (3, NULL)")
        .unwrap();
    let again = "INSERT INTO read_articles (article_id, opened_at) VALUES (3, 1)";
    assert!(conn.execute_batch(again).is_err());
}

#[test]
fn each_article_has_at_most_one_text_and_only_text() {
    let conn = migrated();
    assert_eq!(number(&conn, "SELECT count(*) FROM article_texts"), 0);
    conn.execute_batch("INSERT INTO article_texts (article_id, text) VALUES (1, 'one')")
        .unwrap();
    for sql in [
        "INSERT INTO article_texts (article_id, text) VALUES (1, 'two')",
        "INSERT INTO article_texts (article_id, text) VALUES (2, NULL)",
        "INSERT INTO article_texts (article_id, text) VALUES (2, x'00')",
        "INSERT INTO article_texts (article_id, text) VALUES (99, 'no article')",
    ] {
        assert!(conn.execute_batch(sql).is_err(), "{sql}");
    }
}

#[test]
fn texts_are_deleted_with_their_article_feed_or_user() {
    for delete in [
        "DELETE FROM articles WHERE id = 1",
        "DELETE FROM feeds WHERE id = 1",
        "DELETE FROM users WHERE id = 1",
    ] {
        let conn = migrated();
        conn.execute_batch("INSERT INTO article_texts (article_id, text) VALUES (1, 'one')")
            .unwrap();
        conn.execute_batch(delete).unwrap();
        assert_eq!(
            number(&conn, "SELECT count(*) FROM article_texts"),
            0,
            "{delete}"
        );
    }
}

#[test]
fn articles_stored_before_the_upgrade_get_their_text() {
    let mut conn = migrated();
    fill_missing(&mut conn).unwrap();
    let mut statement = conn
        .prepare("SELECT article_id, text FROM article_texts ORDER BY article_id")
        .unwrap();
    let texts: Vec<(i64, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let expected = [
        (1, "first body".to_owned()),
        (2, String::new()),
        (3, "code".to_owned()),
    ];
    assert_eq!(texts, expected);
}

#[test]
fn searchable_text_is_the_visible_text_on_one_line() {
    for (content, expected) in [
        ("", ""),
        ("plain", "plain"),
        ("  a \t\n  b\u{a0}c  ", "a b c"),
        ("<p>a</p>\n\n<p>b</p>", "a b"),
        ("<p>a</p><p>b</p>", "a b"),
        ("<table><tr><td>a</td><td>b</td></tr></table>", "a b"),
        ("al<b>ert</b>s", "alerts"),
        ("Tom &amp; Jerry &lt;3", "Tom & Jerry <3"),
        ("<pre>let x = 1;</pre>", "let x = 1;"),
        ("<table><tr><td>cell</td></tr></table>", "cell"),
        (
            "<figure><figcaption>caption</figcaption></figure>",
            "caption",
        ),
        ("a<script>hidden()</script>", "a"),
        ("a<style>p{}</style>", "a"),
        ("a<iframe><p>hidden</p></iframe>", "a"),
        ("a<noscript>hidden</noscript>", "a"),
        ("a<svg><title>hidden</title></svg>", "a"),
        ("<img src=\"/x.png\" alt=\"hidden\">", ""),
    ] {
        assert_eq!(searchable_text(content), expected, "{content:?}");
    }
}

#[test]
fn excerpts_still_leave_out_code_and_tables() {
    let long = "words that would easily make an excerpt ".repeat(3);
    for content in [
        format!("<pre>{long}</pre>"),
        format!("<table><tr><td>{long}</td></tr></table>"),
        format!("<figure>{long}</figure>"),
    ] {
        assert_eq!(excerpt(&content, "title"), None, "{content}");
    }
}
