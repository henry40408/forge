use crate::feed::{self, FeedError, ParsedEntry, ParsedFeed};
use crate::net::{Conditional, FEED_LIMIT, FetchError, Fetched, Fetcher};
use crate::store::articles::{self, NewArticle};
use crate::store::candidates;
use crate::store::feeds::{self, FetchResult, FetchedMetadata};
use crate::store::filters;
use rusqlite::{Connection, Transaction};
use url::Url;

const OK: &str = "ok";
const FAILED: &str = "failed";
const FUTURE_TOLERANCE: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedToFetch {
    pub id: i64,
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FetchOutcome {
    NotModified,
    Parsed {
        feed: Box<ParsedFeed>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
    Failed(FetchError),
}

pub struct SaveOutcome<'a> {
    pub feed_id: i64,
    pub feed_url: &'a str,
    pub outcome: &'a FetchOutcome,
    pub now: i64,
}

pub fn fetch_feed(fetcher: &Fetcher, url: &str, conditional: &Conditional) -> FetchOutcome {
    let Ok(url) = Url::parse(url) else {
        return FetchOutcome::Failed(FetchError::Connect);
    };
    match fetcher.get(&url, conditional, FEED_LIMIT) {
        Ok(Fetched::NotModified) => FetchOutcome::NotModified,
        Ok(Fetched::Body {
            bytes,
            etag,
            last_modified,
            ..
        }) => parse_body(&bytes, &url, etag, last_modified),
        Err(error) => FetchOutcome::Failed(error),
    }
}

pub(crate) fn parse_body(
    bytes: &[u8],
    base: &Url,
    etag: Option<String>,
    last_modified: Option<String>,
) -> FetchOutcome {
    match feed::parse_feed(bytes, base) {
        Ok(feed) => FetchOutcome::Parsed {
            feed: Box::new(feed),
            etag,
            last_modified,
        },
        Err(FeedError::NotFeed) => FetchOutcome::Failed(FetchError::NotFeed),
        Err(FeedError::InvalidXml) => FetchOutcome::Failed(FetchError::InvalidXml),
    }
}

pub fn save_outcome(tx: &Transaction, save: &SaveOutcome<'_>) -> rusqlite::Result<()> {
    if feeds::matches(tx, save.feed_id, save.feed_url)? {
        apply_outcome(tx, save)?;
    }
    Ok(())
}

fn apply_outcome(tx: &Connection, save: &SaveOutcome<'_>) -> rusqlite::Result<()> {
    match save.outcome {
        FetchOutcome::NotModified => {
            set_result(tx, save, OK, None)?;
            Ok(())
        }
        FetchOutcome::Failed(error) => {
            let reason = error.code();
            set_result(tx, save, FAILED, Some(&reason))?;
            Ok(())
        }
        FetchOutcome::Parsed {
            feed,
            etag,
            last_modified,
        } => {
            let metadata = FetchedMetadata {
                title: Some(feed.title.as_str()).filter(|title| !title.trim().is_empty()),
                site_url: feed.site_url.as_str(),
                icon_url: feed.icon_url.as_ref().map(Url::as_str),
                etag: etag.as_deref(),
                last_modified: last_modified.as_deref(),
            };
            save_parsed(tx, save, &metadata, &feed.entries)
        }
    }
}

fn set_result(
    tx: &Connection,
    save: &SaveOutcome<'_>,
    status: &str,
    error: Option<&str>,
) -> rusqlite::Result<()> {
    let result = FetchResult {
        status,
        error,
        checked_at: save.now,
    };
    feeds::set_fetch_result(tx, save.feed_id, &result)
}

fn save_parsed(
    tx: &Connection,
    save: &SaveOutcome<'_>,
    metadata: &FetchedMetadata,
    entries: &[ParsedEntry],
) -> rusqlite::Result<()> {
    update_metadata_and_matches(tx, save.feed_id, metadata)?;
    set_result(tx, save, OK, None)?;
    feeds::start_counting(tx, save.feed_id, save.now)?;
    save_entries(tx, save.feed_id, entries, save.now)
}

fn update_metadata_and_matches(
    tx: &Connection,
    feed_id: i64,
    metadata: &FetchedMetadata,
) -> rusqlite::Result<()> {
    let name_before = candidates::folded_site_name(tx, feed_id)?;
    if feeds::update_metadata(tx, feed_id, metadata)? {
        filters::match_renamed(tx, feed_id, &name_before)?;
    }
    Ok(())
}

fn save_entries(
    tx: &Connection,
    feed_id: i64,
    entries: &[ParsedEntry],
    now: i64,
) -> rusqlite::Result<()> {
    let newest_before = articles::newest_id(tx)?;
    if insert_entries(tx, feed_id, entries, now)? {
        filters::match_new(tx, feed_id, newest_before)?;
    }
    Ok(())
}

fn insert_entries(
    tx: &Connection,
    feed_id: i64,
    entries: &[ParsedEntry],
    now: i64,
) -> rusqlite::Result<bool> {
    let mut inserted = false;
    for entry in entries {
        let article = new_article(entry, now);
        inserted |= articles::insert_new(tx, feed_id, &article)?;
    }
    Ok(inserted)
}

fn new_article(entry: &ParsedEntry, now: i64) -> NewArticle<'_> {
    NewArticle {
        dedup_key: &entry.key,
        title: entry.title.as_deref().unwrap_or_default(),
        url: entry.link.as_ref().map(Url::as_str),
        published_at: published_at(entry.published, now),
        fetched_at: now,
        content: entry.content.as_deref().unwrap_or_default(),
    }
}

fn published_at(published: Option<i64>, now: i64) -> i64 {
    match published {
        Some(time) if time <= now + FUTURE_TOLERANCE => time,
        _ => now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{TestServer, response};
    use crate::store::test_support::{add_feed, add_user, open};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const NOW: i64 = 1_700_000_000;
    const BLANK_TITLE_RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>   </title><link>https://example.com/</link><item><guid>a</guid><title>First</title><link>https://example.com/a</link><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item></channel></rss>"#;
    const ETAG: &str = "\"v1\"";
    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example</title><link>https://example.com/</link><item><guid>a</guid><title>First</title><link>https://example.com/a</link><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item><item><guid>b</guid><title>Second</title><link>https://example.com/b</link><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate><description>two</description></item></channel></rss>"#;

    fn add_alices_feed(conn: &Connection, url: &str) -> i64 {
        let user = add_user(conn, "alice");
        add_feed(conn, user, url)
    }

    fn feed_url(server: &TestServer) -> String {
        server.url("/feed.xml").to_string()
    }

    fn conditional(etag: Option<&str>) -> Conditional {
        Conditional {
            etag: etag.map(str::to_owned),
            last_modified: None,
        }
    }

    fn save(
        conn: &mut Connection,
        id: i64,
        url: &str,
        outcome: &FetchOutcome,
    ) -> rusqlite::Result<()> {
        let save = SaveOutcome {
            feed_id: id,
            feed_url: url,
            outcome,
            now: NOW,
        };
        commit_save(conn, &save)
    }

    fn commit_save(conn: &mut Connection, save: &SaveOutcome<'_>) -> rusqlite::Result<()> {
        let tx = conn.transaction()?;
        save_outcome(&tx, save)?;
        tx.commit()
    }

    fn article_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM articles", [], |row| row.get(0))
            .unwrap()
    }

    fn feed_state(conn: &Connection, id: i64) -> (String, Option<String>) {
        conn.query_row(
            "SELECT fetch_status, fetch_error FROM feeds WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    fn feed_title(conn: &Connection, id: i64) -> String {
        conn.query_row("SELECT title FROM feeds WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn checked_at(conn: &Connection, id: i64) -> Option<i64> {
        conn.query_row("SELECT checked_at FROM feeds WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn new_feed_is_ingested() {
        let server = TestServer::start(|_| response("200 OK", &[("ETag", ETAG)], RSS.as_bytes()));
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        let outcome = fetch_feed(&fetcher, &url, &conditional(None));
        save(&mut conn, id, &url, &outcome).unwrap();
        assert_eq!(article_count(&conn), 2);
        assert_eq!(feed_state(&conn, id), ("ok".to_owned(), None));
        assert_eq!(feed_title(&conn, id), "Example");
        assert_eq!(checked_at(&conn, id), Some(NOW));
    }

    #[test]
    fn not_modified_response_only_moves_the_check_time() {
        let server = TestServer::start(|request| {
            if request.header("If-None-Match") == Some(ETAG) {
                response("304 Not Modified", &[("ETag", ETAG)], b"")
            } else {
                response("200 OK", &[("ETag", ETAG)], RSS.as_bytes())
            }
        });
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        let first = fetch_feed(&fetcher, &url, &conditional(None));
        save(&mut conn, id, &url, &first).unwrap();
        let before = conn.total_changes();
        let second = fetch_feed(&fetcher, &url, &conditional(Some(ETAG)));
        assert_eq!(second, FetchOutcome::NotModified);
        let later = SaveOutcome {
            feed_id: id,
            feed_url: &url,
            outcome: &second,
            now: NOW + 60,
        };
        commit_save(&mut conn, &later).unwrap();
        assert_eq!(conn.total_changes(), before + 1);
        assert_eq!(checked_at(&conn, id), Some(NOW + 60));
    }

    #[test]
    fn repeated_entries_are_not_inserted_twice() {
        let server = TestServer::start(|_| response("200 OK", &[], RSS.as_bytes()));
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        for now in [NOW, NOW + 60] {
            let outcome = fetch_feed(&fetcher, &url, &conditional(None));
            let save = SaveOutcome {
                feed_id: id,
                feed_url: &url,
                outcome: &outcome,
                now,
            };
            commit_save(&mut conn, &save).unwrap();
        }
        assert_eq!(article_count(&conn), 2);
        assert_eq!(checked_at(&conn, id), Some(NOW + 60));
    }

    #[test]
    fn failed_fetch_keeps_articles_and_records_reason_once() {
        let failing = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&failing);
        let server = TestServer::start(move |_| {
            if flag.load(Ordering::SeqCst) {
                response("500 Internal Server Error", &[], b"")
            } else {
                response("200 OK", &[], RSS.as_bytes())
            }
        });
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        let first = fetch_feed(&fetcher, &url, &conditional(None));
        save(&mut conn, id, &url, &first).unwrap();
        failing.store(true, Ordering::SeqCst);
        let failure = fetch_feed(&fetcher, &url, &conditional(None));
        assert_eq!(failure, FetchOutcome::Failed(FetchError::Status(500)));
        save(&mut conn, id, &url, &failure).unwrap();
        assert_eq!(article_count(&conn), 2);
        assert_eq!(
            feed_state(&conn, id),
            ("failed".to_owned(), Some("status-500".to_owned()))
        );
        assert_eq!(checked_at(&conn, id), Some(NOW));
        let before = conn.total_changes();
        let again = fetch_feed(&fetcher, &url, &conditional(None));
        let later = SaveOutcome {
            feed_id: id,
            feed_url: &url,
            outcome: &again,
            now: NOW + 60,
        };
        commit_save(&mut conn, &later).unwrap();
        assert_eq!(conn.total_changes(), before + 1);
        assert_eq!(checked_at(&conn, id), Some(NOW + 60));
    }

    #[test]
    fn feed_deleted_between_fetch_and_save_writes_nothing() {
        let server = TestServer::start(|_| response("200 OK", &[], RSS.as_bytes()));
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let user = add_user(&conn, "alice");
        let id = add_feed(&conn, user, &url);
        let outcome = fetch_feed(&fetcher, &url, &conditional(None));
        conn.execute("DELETE FROM feeds WHERE id = ?1", [id])
            .unwrap();
        let resubscribed = add_feed(&conn, user, &url);
        let before = conn.total_changes();
        save(&mut conn, id, &url, &outcome).unwrap();
        assert_eq!(conn.total_changes(), before);
        assert_ne!(resubscribed, id);
        assert_eq!(article_count(&conn), 0);
        assert_eq!(
            feed_state(&conn, resubscribed),
            ("pending".to_owned(), None)
        );
    }

    #[test]
    fn blank_fetched_title_never_replaces_a_stored_name() {
        let server = TestServer::start(|_| response("200 OK", &[], BLANK_TITLE_RSS.as_bytes()));
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        conn.execute("UPDATE feeds SET title = 'Manual Name' WHERE id = ?1", [id])
            .unwrap();
        let outcome = fetch_feed(&fetcher, &url, &conditional(None));
        save(&mut conn, id, &url, &outcome).unwrap();
        assert_eq!(feed_state(&conn, id), ("ok".to_owned(), None));
        assert_eq!(feed_title(&conn, id), "Manual Name");
    }

    #[test]
    fn fetched_title_replaces_a_stored_manual_name() {
        let server = TestServer::start(|_| response("200 OK", &[], RSS.as_bytes()));
        let fetcher = server.fetcher();
        let url = feed_url(&server);
        let mut conn = open();
        let id = add_alices_feed(&conn, &url);
        conn.execute("UPDATE feeds SET title = 'Manual Name' WHERE id = ?1", [id])
            .unwrap();
        let outcome = fetch_feed(&fetcher, &url, &conditional(None));
        save(&mut conn, id, &url, &outcome).unwrap();
        assert_eq!(feed_title(&conn, id), "Example");
    }

    const DAY: i64 = 86_400;
    const EMPTY_RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Empty</title><link>https://example.com/</link></channel></rss>"#;
    const RSS_WITH_THIRD: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example</title><link>https://example.com/</link><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate></item><item><guid>b</guid><title>Second</title><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate></item><item><guid>c</guid><title>Third</title><pubDate>Thu, 03 Nov 2022 10:00:00 +0000</pubDate></item></channel></rss>"#;

    fn parsed(body: &str) -> FetchOutcome {
        let base = Url::parse("https://example.com/feed.xml").unwrap();
        parse_body(body.as_bytes(), &base, None, None)
    }

    fn save_at(conn: &mut Connection, id: i64, outcome: &FetchOutcome, now: i64) {
        let save = SaveOutcome {
            feed_id: id,
            feed_url: "https://example.com/feed.xml",
            outcome,
            now,
        };
        commit_save(conn, &save).unwrap();
    }

    fn counting_since(conn: &Connection, id: i64) -> Option<i64> {
        conn.query_row(
            "SELECT counting_since FROM feeds WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn subscribed(conn: &Connection) -> i64 {
        add_alices_feed(conn, "https://example.com/feed.xml")
    }

    #[test]
    fn articles_are_stamped_with_the_fetch_time_not_their_publication_time() {
        let mut conn = open();
        let id = subscribed(&conn);
        save_at(&mut conn, id, &parsed(RSS), NOW);
        let stamped = "SELECT count(*) FROM articles WHERE fetched_at = ?1 AND published_at < ?1";
        let count: i64 = conn.query_row(stamped, [NOW], |row| row.get(0)).unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn the_first_successful_fetch_starts_counting_at_its_articles_fetch_time() {
        let mut conn = open();
        let id = subscribed(&conn);
        assert_eq!(counting_since(&conn, id), None);
        save_at(&mut conn, id, &parsed(RSS), NOW);
        assert_eq!(counting_since(&conn, id), Some(NOW));
        let backlog =
            "SELECT count(*) FROM articles WHERE fetched_at > (SELECT counting_since FROM feeds)";
        let counted: i64 = conn.query_row(backlog, [], |row| row.get(0)).unwrap();
        assert_eq!(counted, 0);
    }

    #[test]
    fn a_first_fetch_without_articles_starts_counting_too() {
        let mut conn = open();
        let id = subscribed(&conn);
        save_at(&mut conn, id, &parsed(EMPTY_RSS), NOW);
        assert_eq!(article_count(&conn), 0);
        assert_eq!(counting_since(&conn, id), Some(NOW));
    }

    #[test]
    fn later_fetches_keep_the_counting_start() {
        let mut conn = open();
        let id = subscribed(&conn);
        save_at(&mut conn, id, &parsed(RSS), NOW);
        save_at(&mut conn, id, &parsed(RSS_WITH_THIRD), NOW + DAY);
        assert_eq!(counting_since(&conn, id), Some(NOW));
        let before = conn.total_changes();
        save_at(&mut conn, id, &parsed(RSS_WITH_THIRD), NOW + 2 * DAY);
        assert_eq!(conn.total_changes(), before + 1);
        assert_eq!(checked_at(&conn, id), Some(NOW + 2 * DAY));
    }

    #[test]
    fn a_failed_fetch_does_not_start_counting_and_a_later_success_does() {
        let mut conn = open();
        let id = subscribed(&conn);
        let failure = FetchOutcome::Failed(FetchError::Status(500));
        save_at(&mut conn, id, &failure, NOW);
        assert_eq!(counting_since(&conn, id), None);
        save_at(&mut conn, id, &parsed(RSS), NOW + DAY);
        assert_eq!(counting_since(&conn, id), Some(NOW + DAY));
    }

    #[test]
    fn missing_or_future_dates_fall_back_to_fetch_time() {
        assert_eq!(published_at(None, NOW), NOW);
        assert_eq!(published_at(Some(NOW + 2 * FUTURE_TOLERANCE), NOW), NOW);
        assert_eq!(
            published_at(Some(NOW + FUTURE_TOLERANCE), NOW),
            NOW + FUTURE_TOLERANCE
        );
        assert_eq!(published_at(Some(NOW - 1), NOW), NOW - 1);
    }
}
