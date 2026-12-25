use crate::MIGRATIONS;
use crate::excerpt::{excerpt, searchable_text};
use crate::store::texts::fill_missing;
use rusqlite::Connection;
use rusqlite::types::Value;

const BEFORE_SEARCH: usize = 10;
const BEFORE_FULL_TEXT: usize = 11;
const BEFORE_HOME_INDEX: usize = 12;
const BEFORE_FILTERS: usize = 13;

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
    db_migrate::migrate(&mut conn, &MIGRATIONS[..BEFORE_FULL_TEXT]).unwrap();
    conn
}

const BEFORE_UPGRADE: &str = "INSERT INTO article_texts (article_id, text) VALUES (1, 'first body'), (2, ''), (3, 'code'); INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, 'image/png', x'00', 1)";

const KEPT_TABLES: [&str; 6] = [
    "users",
    "feeds",
    "articles",
    "article_texts",
    "read_articles",
    "favicons",
];

fn version_eleven() -> Connection {
    let conn = migrated();
    conn.execute_batch(BEFORE_UPGRADE).unwrap();
    conn
}

fn upgraded() -> Connection {
    let mut conn = version_eleven();
    db_migrate::migrate(&mut conn, &MIGRATIONS[..BEFORE_HOME_INDEX]).unwrap();
    conn
}

fn rows(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
    let sql = format!("SELECT * FROM {table} ORDER BY rowid");
    let mut statement = conn.prepare(&sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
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

#[test]
fn the_full_text_migration_takes_version_eleven_to_twelve() {
    assert_eq!(version(&version_eleven()), 11);
    assert_eq!(version(&upgraded()), 12);
}

#[test]
fn the_full_text_migration_keeps_every_row() {
    let before = version_eleven();
    let after = upgraded();
    for table in KEPT_TABLES {
        let kept = rows(&before, table);
        assert!(!kept.is_empty(), "{table}");
        assert_eq!(rows(&after, table), kept, "{table}");
    }
    assert_eq!(number(&after, "SELECT count(*) FROM full_texts"), 0);
}

#[test]
fn each_article_has_at_most_one_full_text_with_content_and_time() {
    let conn = upgraded();
    let insert = "INSERT INTO full_texts (article_id, content, fetched_at) VALUES";
    conn.execute_batch(&format!("{insert} (1, 'one', 1)"))
        .unwrap();
    for values in [
        "(1, 'two', 2)",
        "(2, NULL, 2)",
        "(2, x'00', 2)",
        "(2, 'two', NULL)",
        "(2, 'two', 'soon')",
        "(99, 'no article', 2)",
    ] {
        let sql = format!("{insert} {values}");
        assert!(conn.execute_batch(&sql).is_err(), "{sql}");
    }
}

#[test]
fn full_texts_are_deleted_with_their_article_feed_or_user() {
    for delete in [
        "DELETE FROM articles WHERE id = 1",
        "DELETE FROM feeds WHERE id = 1",
        "DELETE FROM users WHERE id = 1",
    ] {
        let conn = upgraded();
        conn.execute_batch(
            "INSERT INTO full_texts (article_id, content, fetched_at) VALUES (1, 'one', 1)",
        )
        .unwrap();
        conn.execute_batch(delete).unwrap();
        assert_eq!(
            number(&conn, "SELECT count(*) FROM full_texts"),
            0,
            "{delete}"
        );
    }
}

#[test]
fn the_home_index_migration_takes_version_twelve_to_thirteen_and_keeps_every_row() {
    let before = upgraded();
    let mut after = upgraded();
    db_migrate::migrate(&mut after, &MIGRATIONS[..BEFORE_FILTERS]).unwrap();
    assert_eq!(version(&after), 13);
    for table in KEPT_TABLES {
        assert_eq!(rows(&after, table), rows(&before, table), "{table}");
    }
}

fn version_thirteen() -> Connection {
    let mut conn = upgraded();
    conn.execute_batch(
        "INSERT INTO full_texts (article_id, content, fetched_at) VALUES (1, 'one', 1)",
    )
    .unwrap();
    db_migrate::migrate(&mut conn, &MIGRATIONS[..BEFORE_FILTERS]).unwrap();
    conn
}

#[test]
fn the_filter_rule_migration_takes_version_thirteen_to_fourteen_and_keeps_every_row() {
    let before = version_thirteen();
    let mut after = version_thirteen();
    db_migrate::migrate(&mut after, MIGRATIONS).unwrap();
    assert_eq!(version(&before), 13);
    assert_eq!(version(&after), 14);
    for table in KEPT_TABLES.into_iter().chain(["full_texts"]) {
        let kept = rows(&before, table);
        assert!(!kept.is_empty(), "{table}");
        assert_eq!(rows(&after, table), kept, "{table}");
    }
    assert_eq!(number(&after, "SELECT count(*) FROM filter_rules"), 0);
    assert_eq!(number(&after, "SELECT count(*) FROM filtered_articles"), 0);
}
