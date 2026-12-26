mod annotations;
#[cfg(test)]
mod annotations_tests;
mod built_size;
#[cfg(test)]
mod built_size_tests;
mod config;
mod discover;
#[cfg(test)]
mod english;
mod excerpt;
mod favicon;
mod feed;
mod footnotes;
mod full_text;
#[cfg(test)]
mod full_text_tests;
mod html;
mod html_links;
mod image_type;
mod ingest;
mod level;
#[cfg(test)]
mod migration_tests;
mod net;
mod opml;
mod pages;
mod query;
#[cfg(test)]
mod query_tests;
mod raw_text;
mod rotation;
mod routes;
mod sanitize;
#[cfg(test)]
mod sanitize_full_text_tests;
mod shutdown;
mod state;
mod store;
mod url_input;
mod worker;

use auth::Auth;
use axum::Router;
use net::Fetcher;
use rusqlite::Connection;
use state::AppState;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use worker::WorkerContext;

const APP_NAME: &str = "feedd";
const VERSION: &str = match option_env!("FORGE_VERSION") {
    Some(version) => version,
    None => "dev",
};
const MIGRATIONS: &[&str] = &[
    auth::MIGRATIONS[0],
    include_str!("../migrations/0001_feeds.sql"),
    include_str!("../migrations/0002_home.sql"),
    include_str!("../migrations/0003_per_user_feeds.sql"),
    include_str!("../migrations/0004_levels.sql"),
    auth::MIGRATIONS[1],
    auth::MIGRATIONS[2],
    include_str!("../migrations/0005_read_times.sql"),
    include_str!("../migrations/0006_five_levels.sql"),
    include_str!("../migrations/0007_feed_times.sql"),
    include_str!("../migrations/0008_search.sql"),
    include_str!("../migrations/0009_full_texts.sql"),
    include_str!("../migrations/0010_home_index.sql"),
    include_str!("../migrations/0011_filter_rules.sql"),
];

#[tokio::main]
async fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|info| forge_log::log!("{info}")));
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            forge_log::log!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    forge_log::log!("{APP_NAME} {VERSION}");
    let config = config::from_env()?;
    let mut conn = db_migrate::open(&config.database_path, MIGRATIONS)?;
    store::texts::fill_missing(&mut conn)
        .map_err(|error| format!("cannot store article texts: {error}"))?;
    let state = build_state(conn, config.trusted_proxies, Fetcher::new())?;
    serve(config.addr, routes::router(state)).await
}

fn build_state(
    conn: Connection,
    trusted_proxies: Vec<IpAddr>,
    fetcher: Fetcher,
) -> Result<AppState, String> {
    let db = Arc::new(Mutex::new(conn));
    let auth = Auth::new(Arc::clone(&db), trusted_proxies, html::page)
        .map_err(|error| format!("cannot count users: {error}"))?;
    let worker = worker::spawn(WorkerContext {
        db: Arc::clone(&db),
        fetcher: fetcher.clone(),
        clock: state::now,
    });
    Ok(AppState::new(auth, db, fetcher, worker))
}

async fn serve(addr: SocketAddr, router: Router) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("cannot listen on {addr}: {error}"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("cannot read listen address: {error}"))?;
    let signals = shutdown::install()?;
    forge_log::log!("listening on {bound}");
    let app = router.into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(signals.requested())
        .await
        .map_err(|error| format!("server error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::header::{ACCEPT_LANGUAGE, LOCATION};
    use axum::http::request::Builder;
    use axum::http::{Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;
    use ui::Lang;

    const TRUSTED_PEER: &str = "10.0.0.1:4000";
    const OTHER_PEER: &str = "192.0.2.7:4000";

    fn behind_proxy_router() -> Router {
        let trusted = vec![TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip()];
        router_trusting(trusted)
    }

    fn password_router() -> Router {
        router_trusting(Vec::new())
    }

    fn router_trusting(trusted: Vec<IpAddr>) -> Router {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let auth = Auth::new(Arc::clone(&db), trusted, html::page).unwrap();
        let (worker, _receiver) = worker::channel();
        routes::router(AppState::new(
            auth,
            db,
            Fetcher::without_discovery(),
            worker,
        ))
    }

    fn home_request(peer: &str) -> Builder {
        let peer = peer.parse::<SocketAddr>().unwrap();
        Request::builder()
            .uri("/")
            .header(ACCEPT_LANGUAGE, "zh-TW")
            .extension(ConnectInfo(peer))
    }

    async fn send(router: Router, builder: Builder) -> Response {
        let request = builder.body(Body::empty()).unwrap();
        router.oneshot(request).await.unwrap()
    }

    pub(crate) async fn body_text(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn migrations_include_auth_migrations_in_order() {
        assert!(db_migrate::includes_in_order(MIGRATIONS, auth::MIGRATIONS));
    }

    const INSERT_USER: &str = "INSERT INTO users (id, username) VALUES (1, 'alice')";
    const INSERT_FEED: &str = "INSERT INTO feeds (user_id, url, title, site_url) VALUES (1, 'https://example.com/feed', 'Example', 'https://example.com')";
    const INSERT_ARTICLE: &str = "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 'a', 'A', 0, 0, '')";

    fn insert_favicon(content_type: &str, body_sql: &str) -> String {
        format!(
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, '{content_type}', {body_sql}, 1)"
        )
    }

    #[test]
    fn migrations_create_feed_tables() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        for table in ["feeds", "articles", "favicons", "read_articles"] {
            let sql = format!(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = '{table}'"
            );
            let found: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
            assert_eq!(found, 1, "{table}");
        }
    }

    #[test]
    fn migrations_end_at_version_fourteen_with_read_marks_and_no_flat_list_index() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 14);
        let read_marks: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'read_articles'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(read_marks, 1);
        let flat_list_index: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'articles_by_published'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(flat_list_index, 0);
    }

    #[test]
    fn a_new_feed_is_automatic_and_not_counting_yet() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let stored: (String, Option<i64>) = conn
            .query_row(
                "SELECT level, counting_since FROM feeds WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, ("auto".to_owned(), None));
    }

    #[test]
    fn level_accepts_known_values_and_rejects_others() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        for value in ["auto", "now", "normal", "less", "saved"] {
            let sql = format!("UPDATE feeds SET level = '{value}' WHERE id = 1");
            conn.execute(&sql, []).unwrap();
        }
        for value in ["daily", "weekly"] {
            let sql = format!("UPDATE feeds SET level = '{value}' WHERE id = 1");
            assert!(conn.execute(&sql, []).is_err(), "{value}");
        }
    }

    #[test]
    fn an_article_must_say_when_it_was_fetched() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let without = "INSERT INTO articles (feed_id, dedup_key, title, published_at, content) VALUES (1, 'a', 'A', 0, '')";
        assert!(conn.execute(without, []).is_err());
        assert!(conn.execute_batch(INSERT_ARTICLE).is_ok());
    }

    #[test]
    fn deleting_user_cascades_to_read_marks() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let setup = [
            INSERT_USER,
            INSERT_FEED,
            INSERT_ARTICLE,
            "INSERT INTO read_articles (article_id, opened_at) VALUES (1, 1)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        conn.execute("DELETE FROM users WHERE id = 1", []).unwrap();
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM read_articles", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn deleting_article_or_feed_cascades_to_read_marks() {
        let read_mark = "INSERT INTO read_articles (article_id, opened_at) VALUES (1, 1)";
        for delete in [
            "DELETE FROM articles WHERE id = 1",
            "DELETE FROM feeds WHERE id = 1",
        ] {
            let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
            let setup = [INSERT_USER, INSERT_FEED, INSERT_ARTICLE, read_mark];
            conn.execute_batch(&setup.join(";")).unwrap();
            conn.execute(delete, []).unwrap();
            let remaining: i64 = conn
                .query_row("SELECT count(*) FROM read_articles", [], |row| row.get(0))
                .unwrap();
            assert_eq!(remaining, 0, "{delete}");
        }
    }

    #[test]
    fn favicon_rejects_content_type_outside_allowlist() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let sql = insert_favicon("text/html", "x'00'");
        assert!(conn.execute(&sql, []).is_err());
    }

    #[test]
    fn favicon_accepts_allowlisted_content_type() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let sql = insert_favicon("image/png", "x'00'");
        assert!(conn.execute(&sql, []).is_ok());
    }

    #[test]
    fn favicon_rejects_body_over_100_kib() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let sql = insert_favicon("image/png", "zeroblob(102401)");
        assert!(conn.execute(&sql, []).is_err());
    }

    #[test]
    fn favicon_accepts_body_of_exactly_100_kib() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        let sql = insert_favicon("image/png", "zeroblob(102400)");
        assert!(conn.execute(&sql, []).is_ok());
    }

    #[test]
    fn deleting_user_cascades_to_feeds_articles_favicons_and_read_marks() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let favicon = insert_favicon("image/png", "x'00'");
        let setup = [
            INSERT_USER,
            INSERT_FEED,
            INSERT_ARTICLE,
            "INSERT INTO read_articles (article_id, opened_at) VALUES (1, 1)",
            favicon.as_str(),
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        conn.execute("DELETE FROM users WHERE id = 1", []).unwrap();
        for table in ["feeds", "articles", "favicons", "read_articles"] {
            let sql = format!("SELECT count(*) FROM {table}");
            let remaining: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
            assert_eq!(remaining, 0, "{table}");
        }
    }

    #[test]
    fn deleting_feed_cascades_to_articles_and_favicons() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let favicon = insert_favicon("image/png", "x'00'");
        let setup = [INSERT_USER, INSERT_FEED, INSERT_ARTICLE, favicon.as_str()];
        conn.execute_batch(&setup.join(";")).unwrap();
        conn.execute("DELETE FROM feeds WHERE id = 1", []).unwrap();
        for table in ["articles", "favicons"] {
            let sql = format!("SELECT count(*) FROM {table}");
            let remaining: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
            assert_eq!(remaining, 0, "{table}");
        }
    }

    fn count_rows(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn deleting_one_user_leaves_the_other_users_rows() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let setup = [
            "INSERT INTO users (id, username) VALUES (1, 'alice'), (2, 'bob')",
            "INSERT INTO feeds (id, user_id, url, title, site_url) VALUES (1, 1, 'https://example.com/feed', 'A', 'https://example.com'), (2, 2, 'https://example.com/feed', 'B', 'https://example.com')",
            "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 1, 'a', 'A', 0, 0, ''), (2, 2, 'a', 'A', 0, 0, '')",
            "INSERT INTO read_articles (article_id, opened_at) VALUES (1, 1), (2, 1)",
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, 'image/png', x'00', 1), (2, 'image/png', x'00', 1)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        conn.execute("DELETE FROM users WHERE id = 1", []).unwrap();
        for (table, column) in [
            ("feeds", "id"),
            ("articles", "id"),
            ("favicons", "feed_id"),
            ("read_articles", "article_id"),
        ] {
            let total = count_rows(&conn, &format!("SELECT count(*) FROM {table}"));
            assert_eq!(total, 1, "{table}");
            let owned_by_bob = count_rows(
                &conn,
                &format!("SELECT count(*) FROM {table} WHERE {column} = 2"),
            );
            assert_eq!(owned_by_bob, 1, "{table}");
        }
    }

    #[test]
    fn migrating_from_version_three_keeps_accounts_and_clears_feed_data() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..3]).unwrap();
        let setup = [
            INSERT_USER,
            "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('token', 1, 0, 0)",
            "INSERT INTO feeds (id, url, title, site_url) VALUES (7, 'https://example.com/feed', 'Example', 'https://example.com')",
            "INSERT INTO subscriptions (user_id, feed_id, created_at) VALUES (1, 7, 0)",
            "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, content) VALUES (40, 7, 'a', 'A', 0, '')",
            "INSERT INTO read_articles (user_id, article_id) VALUES (1, 40)",
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (7, 'image/png', x'00', 1)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(count_rows(&conn, "SELECT count(*) FROM users"), 1);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM sessions"), 1);
        for table in ["feeds", "articles", "favicons", "read_articles"] {
            let sql = format!("SELECT count(*) FROM {table}");
            assert_eq!(count_rows(&conn, &sql), 0, "{table}");
        }
        let subscriptions =
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'subscriptions'";
        assert_eq!(count_rows(&conn, subscriptions), 0);
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
        drop(violations);

        conn.execute(
            "INSERT INTO feeds (user_id, url, title, site_url) VALUES (1, 'https://new.example/feed', 'New', 'https://new.example')",
            [],
        )
        .unwrap();
        let feed = conn.last_insert_rowid();
        assert!(feed > 7);
        conn.execute(
            "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (?1, 'b', 'B', 0, 0, '')",
            [feed],
        )
        .unwrap();
        assert!(conn.last_insert_rowid() > 40);
    }

    #[test]
    fn released_migrations_keep_their_positions() {
        assert_eq!(MIGRATIONS.len(), 14);
        assert_eq!(MIGRATIONS[5], auth::MIGRATIONS[1]);
        assert_eq!(MIGRATIONS[6], auth::MIGRATIONS[2]);
    }

    #[test]
    fn migrating_from_version_five_keeps_sessions_and_gives_each_a_public_id() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..5]).unwrap();
        let setup = [
            INSERT_USER,
            "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('first', 1, 10, 20), ('second', 1, 11, 21)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(count_rows(&conn, "SELECT count(*) FROM sessions"), 2);
        let kept: (i64, i64, String) = conn
            .query_row(
                "SELECT created_at, last_seen_at, device FROM sessions WHERE token = 'second'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, (11, 21, String::new()));
        let distinct =
            "SELECT count(DISTINCT public_id) FROM sessions WHERE length(public_id) = 32";
        assert_eq!(count_rows(&conn, distinct), 2);
    }

    #[test]
    fn migrating_from_version_six_makes_the_oldest_user_the_only_admin_and_keeps_the_rest() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..6]).unwrap();
        let setup = [
            "INSERT INTO users (id, username, password_hash) VALUES (4, 'alice', 'hash-a'), (2, 'bob', NULL), (7, 'carol', 'hash-c')",
            "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES ('first', 'public-1', 4, 10, 20), ('second', 'public-2', 2, 11, 21)",
            "INSERT INTO feeds (id, user_id, url, title, site_url) VALUES (1, 4, 'https://example.com/feed', 'Example', 'https://example.com')",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();

        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 14);
        let admins: Vec<String> = conn
            .prepare("SELECT username FROM users WHERE is_admin = 1")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(admins, ["bob"]);
        let flagged = "SELECT count(*) FROM users WHERE disabled_at IS NOT NULL OR must_change_password <> 0 OR temp_password_expires_at IS NOT NULL";
        assert_eq!(count_rows(&conn, flagged), 0);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM users"), 3);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM sessions"), 2);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM feeds"), 1);
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
    }

    #[test]
    fn migrating_from_version_seven_keeps_read_marks_with_an_unknown_read_time() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..7]).unwrap();
        let unread = "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 'b', 'B', 0, 0, '')";
        let read_mark = "INSERT INTO read_articles (article_id) VALUES (1)";
        let setup = [INSERT_USER, INSERT_FEED, INSERT_ARTICLE, unread, read_mark];
        conn.execute_batch(&setup.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();

        let marks: Vec<(i64, i64)> = conn
            .prepare("SELECT article_id, opened_at FROM read_articles")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(marks, [(1, 0)]);
        conn.execute("DELETE FROM articles WHERE id = 1", [])
            .unwrap();
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM read_articles"), 0);
    }

    #[test]
    fn migrating_from_version_nine_replaces_updated_at_with_an_unknown_check_time() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..9]).unwrap();
        let setup = [
            INSERT_USER,
            INSERT_FEED,
            INSERT_ARTICLE,
            "UPDATE feeds SET updated_at = 500 WHERE id = 1",
            "INSERT INTO read_articles (article_id, read_at) VALUES (1, 600)",
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, 'image/png', x'00', 1)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();

        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 14);
        for (column, expected) in [("updated_at", 0), ("checked_at", 1)] {
            let sql =
                format!("SELECT count(*) FROM pragma_table_info('feeds') WHERE name = '{column}'");
            assert_eq!(count_rows(&conn, &sql), expected, "{column}");
        }
        assert_eq!(
            count_rows(&conn, "SELECT count(*) FROM feeds WHERE checked_at IS NULL"),
            1
        );
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM feeds"), 1);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM articles"), 1);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM favicons"), 1);
        assert_eq!(
            count_rows(&conn, "SELECT opened_at FROM read_articles"),
            600
        );
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
    }

    fn seed_version_four(conn: &Connection) {
        let setup = [
            INSERT_USER,
            "INSERT INTO feeds (id, user_id, url, title, site_url, frequency, frequency_day) VALUES (1, 1, 'https://a.example/feed', 'A', 'https://a.example', 'frequent', 19000), (2, 1, 'https://b.example/feed', 'B', 'https://b.example', NULL, NULL)",
            "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, content) VALUES (40, 1, 'a', 'A', 1000, 'x'), (41, 1, 'b', 'B', 2000, 'y'), (60, 1, 'c', 'C', 3000, 'z')",
            "DELETE FROM articles WHERE id = 60",
            "INSERT INTO read_articles (article_id) VALUES (40)",
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, 'image/png', x'00', 1)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
    }

    fn migrated_from_version_four() -> (Connection, (i64, i64)) {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..4]).unwrap();
        seed_version_four(&conn);
        let before = count_rows(&conn, "SELECT unixepoch()");
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
        let after = count_rows(&conn, "SELECT unixepoch()");
        (conn, (before, after))
    }

    #[test]
    fn migrating_from_version_four_keeps_every_row_and_the_article_ids() {
        let (conn, _) = migrated_from_version_four();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 14);
        for (table, expected) in [
            ("feeds", 2),
            ("articles", 2),
            ("read_articles", 1),
            ("favicons", 1),
        ] {
            let sql = format!("SELECT count(*) FROM {table}");
            assert_eq!(count_rows(&conn, &sql), expected, "{table}");
        }
        let ids: Vec<i64> = conn
            .prepare("SELECT id FROM articles ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(ids, [40, 41]);
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
    }

    #[test]
    fn migrating_from_version_four_keeps_the_article_sequence_and_the_read_mark_cascade() {
        let (conn, _) = migrated_from_version_four();
        conn.execute(
            "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (1, 'd', 'D', 0, 0, '')",
            [],
        )
        .unwrap();
        assert!(conn.last_insert_rowid() > 60);
        conn.execute("DELETE FROM articles WHERE id = 40", [])
            .unwrap();
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM read_articles"), 0);
        let index = "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'articles_by_feed_published'";
        assert_eq!(count_rows(&conn, index), 1);
    }

    #[test]
    fn migrating_from_version_four_backfills_fetched_at_from_published_at() {
        let (conn, _) = migrated_from_version_four();
        let differing = "SELECT count(*) FROM articles WHERE fetched_at <> published_at";
        assert_eq!(count_rows(&conn, differing), 0);
        assert_eq!(
            count_rows(&conn, "SELECT fetched_at FROM articles WHERE id = 41"),
            2000
        );
    }

    #[test]
    fn migrating_from_version_four_drops_frequency_and_starts_every_feed_automatic() {
        let (conn, _) = migrated_from_version_four();
        for column in ["frequency", "frequency_day"] {
            let sql =
                format!("SELECT count(*) FROM pragma_table_info('feeds') WHERE name = '{column}'");
            assert_eq!(count_rows(&conn, &sql), 0, "{column}");
        }
        let started = "SELECT count(*) FROM feeds WHERE level = 'auto'";
        assert_eq!(count_rows(&conn, started), 2);
    }

    #[test]
    fn migrating_from_version_four_starts_counting_for_every_feed_including_empty_ones() {
        let (conn, (before, after)) = migrated_from_version_four();
        let counting =
            format!("SELECT count(*) FROM feeds WHERE counting_since BETWEEN {before} AND {after}");
        assert_eq!(count_rows(&conn, &counting), 2);
        let empty_feed_started =
            "SELECT count(*) FROM feeds WHERE id = 2 AND counting_since IS NOT NULL";
        assert_eq!(count_rows(&conn, empty_feed_started), 1);
    }

    #[test]
    fn autoincrement_does_not_reuse_deleted_feed_id() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        conn.execute("DELETE FROM feeds WHERE id = 1", []).unwrap();
        conn.execute_batch(INSERT_FEED).unwrap();
        assert_eq!(conn.last_insert_rowid(), 2);
    }

    #[test]
    fn autoincrement_does_not_reuse_deleted_article_id() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED, INSERT_ARTICLE].join(";"))
            .unwrap();
        conn.execute("DELETE FROM articles WHERE id = 1", [])
            .unwrap();
        conn.execute_batch(INSERT_ARTICLE).unwrap();
        assert_eq!(conn.last_insert_rowid(), 2);
    }

    #[test]
    fn foreign_keys_are_enforced() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        assert!(conn.execute_batch(INSERT_FEED).is_err());
        conn.execute_batch(INSERT_USER).unwrap();
        assert!(conn.execute_batch(INSERT_FEED).is_ok());
    }

    #[test]
    fn built_state_runs_the_worker_on_the_shared_database() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let setup = [
            INSERT_USER,
            "INSERT INTO feeds (user_id, url, title, site_url) VALUES (1, 'http://127.0.0.1:1/feed', 'Local', 'http://127.0.0.1:1/')",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
        let state = build_state(conn, Vec::new(), Fetcher::without_discovery()).unwrap();
        worker::test_support::wait_for(|| {
            let status: String = state
                .lock_db()
                .query_row("SELECT fetch_status FROM feeds", [], |row| row.get(0))
                .unwrap();
            status == "failed"
        });
    }

    #[tokio::test]
    async fn forward_auth_user_sees_home_without_logout_form() {
        let builder = home_request(TRUSTED_PEER).header("remote-user", "alice");
        let response = send(behind_proxy_router(), builder).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_SECURITY_POLICY],
            ui::PAGE_CSP
        );
        let body = body_text(response).await;
        ui::assert_contract(&body);
        assert!(body.contains(r#"<link rel="stylesheet" href="/ui/style.css?v="#));
        assert!(!body.contains("/logout"));
    }

    #[tokio::test]
    async fn visitor_without_identity_is_sent_to_setup() {
        let response = send(password_router(), home_request(OTHER_PEER)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(LOCATION).unwrap(), "/setup");
    }

    #[tokio::test]
    async fn home_page_footer_names_the_app_and_version() {
        let builder = home_request(TRUSTED_PEER).header("remote-user", "alice");
        let body = body_text(send(behind_proxy_router(), builder).await).await;
        assert!(body.contains(&format!("<footer>{APP_NAME} {VERSION}</footer>")));
    }

    #[tokio::test]
    async fn pages_before_login_have_no_footer_or_version() {
        let peer = OTHER_PEER.parse::<SocketAddr>().unwrap();
        for uri in ["/login", "/setup"] {
            let builder = Request::builder().uri(uri).extension(ConnectInfo(peer));
            let body = body_text(send(password_router(), builder).await).await;
            assert!(body.contains("<main>"), "{uri}");
            assert!(!body.contains("<footer"), "{uri}");
            assert!(!body.contains(&format!("feedd {VERSION}")), "{uri}");
        }
    }

    fn request_from(peer: &str, method: &str, uri: &str) -> Builder {
        let peer = peer.parse::<SocketAddr>().unwrap();
        Request::builder()
            .method(method)
            .uri(uri)
            .header("remote-user", "alice")
            .header("sec-fetch-site", "same-origin")
            .extension(ConnectInfo(peer))
    }

    #[tokio::test]
    async fn untrusted_peer_gets_403_on_every_route() {
        let routes = [
            ("GET", "/"),
            ("GET", "/articles/1"),
            ("GET", "/sites/1"),
            ("GET", "/subscriptions"),
            ("GET", "/favicons/1"),
            ("GET", "/images/1/1"),
            ("GET", "/ui/style.css"),
            ("GET", "/nope"),
            ("POST", "/subscriptions"),
        ];
        for (method, uri) in routes {
            let builder = request_from(OTHER_PEER, method, uri);
            let response = send(behind_proxy_router(), builder).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
            assert!(body_text(response).await.is_empty(), "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn stylesheet_requires_remote_user_in_forward_auth_mode() {
        let stylesheet = ui::style_href();
        let without_header = Request::builder()
            .uri(stylesheet.as_str())
            .extension(ConnectInfo(TRUSTED_PEER.parse::<SocketAddr>().unwrap()));
        let denied = send(behind_proxy_router(), without_header).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let with_header = request_from(TRUSTED_PEER, "GET", &stylesheet);
        let served = send(behind_proxy_router(), with_header).await;
        assert_eq!(served.status(), StatusCode::OK);
    }

    const SESSION_PREFIX: &str = "__Host-session=";
    const SET_PASSWORD: &str = "/account/set-password";
    const FORM: &str = "application/x-www-form-urlencoded";

    const APP_ROUTES: &[(&str, &str)] = &[
        ("GET", "/"),
        ("GET", "/articles/1"),
        ("GET", "/sites/1"),
        ("GET", "/subscriptions"),
        ("GET", "/subscriptions/export"),
        ("GET", "/subscriptions/1/delete"),
        ("GET", "/filters"),
        ("GET", "/favicons/1"),
        ("GET", "/images/1/1"),
        ("POST", "/subscriptions"),
        ("POST", "/subscriptions/import"),
        ("POST", "/subscriptions/1/delete"),
        ("POST", "/subscriptions/1/level"),
        ("POST", "/filters"),
        ("POST", "/filters/1/delete"),
    ];
    const ACCOUNT_ROUTES: &[(&str, &str)] = &[
        ("GET", "/account"),
        ("POST", "/account/password"),
        ("POST", "/account/sessions/abc/logout"),
        ("POST", "/account/sessions/logout-others"),
    ];
    const ADMIN_ROUTES: &[(&str, &str)] = &[
        ("GET", "/account/users"),
        ("GET", "/account/users/new"),
        ("GET", "/account/users/1"),
        ("POST", "/account/users"),
        ("POST", "/account/users/1/password"),
        ("POST", "/account/users/1/promote"),
        ("POST", "/account/users/1/demote"),
        ("POST", "/account/users/1/disable"),
        ("POST", "/account/users/1/enable"),
    ];

    pub(crate) struct Sweep {
        router: Router,
        db: Arc<Mutex<Connection>>,
    }

    impl Sweep {
        pub(crate) fn password() -> Self {
            Self::trusting(Vec::new())
        }

        pub(crate) fn behind_proxy() -> Self {
            let trusted = TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip();
            Self::trusting(vec![trusted])
        }

        fn trusting(trusted: Vec<IpAddr>) -> Self {
            let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
            let db = Arc::new(Mutex::new(conn));
            let auth = Auth::new(Arc::clone(&db), trusted, html::page).unwrap();
            let (worker, _receiver) = worker::channel();
            let state = AppState::new(auth, Arc::clone(&db), Fetcher::without_discovery(), worker);
            Self {
                router: routes::router(state),
                db,
            }
        }

        pub(crate) fn execute(&self, sql: &str) {
            let conn = self.db.lock().unwrap();
            conn.execute_batch(sql).unwrap();
        }

        pub(crate) fn add_session(&self, token: &str, user_id: i64) {
            self.execute(&format!(
                "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES ('{token}', 'public-{token}', {user_id}, unixepoch(), unixepoch())"
            ));
        }

        fn count_users(&self) -> i64 {
            let conn = self.db.lock().unwrap();
            count_rows(&conn, "SELECT count(*) FROM users")
        }

        pub(crate) async fn answer(&self, builder: Builder) -> Response {
            send(self.router.clone(), builder).await
        }
    }

    pub(crate) fn sweep_request(method: &str, uri: &str) -> Builder {
        sweep_request_in(method, uri, Lang::ZhHant)
    }

    pub(crate) fn sweep_request_in(method: &str, uri: &str, lang: Lang) -> Builder {
        let accept_language = match lang {
            Lang::En => "en",
            Lang::ZhHant => "zh-TW",
        };
        let peer = OTHER_PEER.parse::<SocketAddr>().unwrap();
        Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", FORM)
            .header("sec-fetch-site", "same-origin")
            .header(ACCEPT_LANGUAGE, accept_language)
            .extension(ConnectInfo(peer))
    }

    pub(crate) fn with_session(builder: Builder, token: &str) -> Builder {
        builder.header("cookie", format!("{SESSION_PREFIX}{token}"))
    }

    pub(crate) fn proxied_as(builder: Builder, username: &str) -> Builder {
        let proxy = TRUSTED_PEER.parse::<SocketAddr>().unwrap();
        builder
            .extension(ConnectInfo(proxy))
            .header("remote-user", username)
    }

    fn location_of(response: &Response) -> Option<String> {
        let location = response.headers().get(LOCATION)?;
        Some(location.to_str().unwrap().to_owned())
    }

    fn routes_of(sets: &[&[(&'static str, &'static str)]]) -> Vec<(&'static str, &'static str)> {
        sets.iter().flat_map(|set| set.iter().copied()).collect()
    }

    fn assert_set_password_redirect(response: &Response, context: &str) {
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{context}");
        assert_eq!(
            location_of(response).as_deref(),
            Some(SET_PASSWORD),
            "{context}"
        );
    }

    const FORCED_CHANGE_USERS: &str = "INSERT INTO users (id, username, password_hash, is_admin, must_change_password) VALUES (1, 'alice', 'hash-a', 1, 1), (2, 'bob', 'hash-b', 0, 1)";

    fn app_with_forced_change_sessions() -> Sweep {
        let app = Sweep::password();
        app.execute(FORCED_CHANGE_USERS);
        app.add_session("alice-token", 1);
        app.add_session("bob-token", 2);
        app
    }

    async fn assert_every_route_asks_for_a_new_password(routes: &[(&str, &str)]) {
        let app = app_with_forced_change_sessions();
        for token in ["alice-token", "bob-token"] {
            for (method, uri) in routes {
                let request = with_session(sweep_request(method, uri), token);
                let response = app.answer(request).await;
                assert_set_password_redirect(&response, &format!("{token} {method} {uri}"));
            }
        }
    }

    #[tokio::test]
    async fn must_change_session_is_sent_to_set_password_on_every_route() {
        let routes = routes_of(&[APP_ROUTES, ACCOUNT_ROUTES]);
        assert_every_route_asks_for_a_new_password(&routes).await;
    }

    #[tokio::test]
    async fn must_change_session_is_sent_to_set_password_on_every_admin_route() {
        assert_every_route_asks_for_a_new_password(ADMIN_ROUTES).await;
    }

    #[tokio::test]
    async fn must_change_session_never_gets_an_unknown_route_served() {
        let app = app_with_forced_change_sessions();
        let request = with_session(sweep_request("GET", "/nope"), "bob-token");
        let response = app.answer(request).await;
        let sent_on = response.status() == StatusCode::SEE_OTHER
            && location_of(&response).as_deref() == Some(SET_PASSWORD);
        assert!(sent_on || response.status() == StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn must_change_session_still_reaches_set_password_logout_and_the_stylesheet() {
        let app = app_with_forced_change_sessions();
        let form = with_session(sweep_request("GET", SET_PASSWORD), "bob-token");
        assert_eq!(app.answer(form).await.status(), StatusCode::OK);
        let stylesheet = with_session(sweep_request("GET", &ui::style_href()), "bob-token");
        assert_eq!(app.answer(stylesheet).await.status(), StatusCode::OK);
        let logout = with_session(sweep_request("POST", "/logout"), "bob-token");
        let response = app.answer(logout).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location_of(&response).as_deref(), Some("/login"));
    }

    const ENABLED_AND_DISABLED_USERS: &str = "INSERT INTO users (id, username, password_hash, is_admin) VALUES (1, 'alice', 'hash-a', 1), (2, 'bob', 'hash-b', 0)";

    fn signed_out_answer(response: &Response) -> (StatusCode, Option<String>) {
        (response.status(), location_of(response))
    }

    #[tokio::test]
    async fn disabled_users_old_cookie_is_signed_out_on_every_route() {
        let app = Sweep::password();
        app.execute(ENABLED_AND_DISABLED_USERS);
        app.add_session("bob-token", 2);
        let before = app
            .answer(with_session(sweep_request("GET", "/"), "bob-token"))
            .await;
        assert_eq!(before.status(), StatusCode::OK);
        app.execute("UPDATE users SET disabled_at = unixepoch() WHERE id = 2");

        let signed_in_routes = routes_of(&[
            APP_ROUTES,
            ACCOUNT_ROUTES,
            &[("GET", SET_PASSWORD), ("POST", SET_PASSWORD)],
        ]);
        for (method, uri) in &signed_in_routes {
            let cookie = with_session(sweep_request(method, uri), "bob-token");
            let response = app.answer(cookie).await;
            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{method} {uri}");
            assert_eq!(
                location_of(&response).as_deref(),
                Some("/login"),
                "{method} {uri}"
            );
        }
        let every_other_route =
            routes_of(&[ADMIN_ROUTES, &[("POST", "/logout"), ("GET", "/nope")]]);
        for (method, uri) in &every_other_route {
            let cookie = with_session(sweep_request(method, uri), "bob-token");
            let visitor = sweep_request(method, uri);
            let as_disabled = signed_out_answer(&app.answer(cookie).await);
            let as_visitor = signed_out_answer(&app.answer(visitor).await);
            assert_eq!(as_disabled, as_visitor, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn disabled_users_old_cookie_never_opens_a_page() {
        let app = Sweep::password();
        app.execute(ENABLED_AND_DISABLED_USERS);
        app.add_session("bob-token", 2);
        app.execute("UPDATE users SET disabled_at = unixepoch() WHERE id = 2");
        let every_page = routes_of(&[APP_ROUTES, ACCOUNT_ROUTES, ADMIN_ROUTES]);
        for (method, uri) in &every_page {
            let request = with_session(sweep_request(method, uri), "bob-token");
            let response = app.answer(request).await;
            assert_ne!(response.status(), StatusCode::OK, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn disabled_forward_auth_user_gets_403_on_every_route() {
        let app = Sweep::behind_proxy();
        app.execute(
            "INSERT INTO users (id, username, is_admin) VALUES (1, 'alice', 1), (2, 'bob', 0)",
        );
        app.execute("UPDATE users SET disabled_at = unixepoch() WHERE id = 2");
        let enabled = proxied_as(sweep_request("GET", "/"), "alice");
        assert_eq!(app.answer(enabled).await.status(), StatusCode::OK);

        let every_route = routes_of(&[
            APP_ROUTES,
            ACCOUNT_ROUTES,
            ADMIN_ROUTES,
            &[("GET", "/ui/style.css"), ("GET", "/nope")],
        ]);
        for (method, uri) in &every_route {
            let request = proxied_as(sweep_request(method, uri), "bob");
            let response = app.answer(request).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
            let policy = response.headers().get("content-security-policy");
            assert_eq!(policy.unwrap(), ui::PAGE_CSP, "{method} {uri}");
            assert!(
                body_text(response).await.contains("帳號已停用"),
                "{method} {uri}"
            );
        }
        assert_eq!(app.count_users(), 2);
    }

    #[tokio::test]
    async fn forward_auth_name_that_differs_only_in_case_gets_an_empty_403_on_every_route() {
        let app = Sweep::behind_proxy();
        app.execute("INSERT INTO users (id, username, is_admin) VALUES (1, 'alice', 1)");
        let every_route = routes_of(&[APP_ROUTES, ACCOUNT_ROUTES, ADMIN_ROUTES]);
        for (method, uri) in &every_route {
            let request = proxied_as(sweep_request(method, uri), "Alice");
            let response = app.answer(request).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
            assert!(body_text(response).await.is_empty(), "{method} {uri}");
        }
        assert_eq!(app.count_users(), 1);
    }

    fn seed_version_eight(conn: &Connection) {
        let setup = [
            INSERT_USER,
            "INSERT INTO feeds (id, user_id, url, title, site_url, level, level_is_manual, level_week, counting_since) VALUES (1, 1, 'https://a.example/feed', 'A', 'https://a.example', 'now', 0, 100, 11), (2, 1, 'https://b.example/feed', 'B', 'https://b.example', 'weekly', 0, 100, 12), (3, 1, 'https://c.example/feed', 'C', 'https://c.example', 'now', 1, 100, 13), (4, 1, 'https://d.example/feed', 'D', 'https://d.example', 'weekly', 1, NULL, 14), (5, 1, 'https://e.example/feed', 'E', 'https://e.example', 'saved', 1, NULL, NULL)",
            "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (40, 1, 'a', 'A', 1000, 1001, 'x'), (41, 5, 'b', 'B', 2000, 2001, 'y')",
            "INSERT INTO read_articles (article_id, read_at) VALUES (40, 0), (41, 1234)",
            "INSERT INTO favicons (feed_id, content_type, body, version) VALUES (1, 'image/png', x'00', 7)",
        ];
        conn.execute_batch(&setup.join(";")).unwrap();
    }

    fn migrated_from_version_eight() -> Connection {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..8]).unwrap();
        seed_version_eight(&conn);
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
        conn
    }

    fn texts(conn: &Connection, sql: &str) -> Vec<String> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn migrating_from_version_eight_keeps_chosen_levels_and_makes_the_rest_automatic() {
        let conn = migrated_from_version_eight();
        assert_eq!(count_rows(&conn, "PRAGMA user_version"), 14);
        assert_eq!(
            texts(&conn, "SELECT level FROM feeds ORDER BY id"),
            ["auto", "auto", "now", "less", "saved"]
        );
        for column in ["level_is_manual", "level_week"] {
            let sql =
                format!("SELECT count(*) FROM pragma_table_info('feeds') WHERE name = '{column}'");
            assert_eq!(count_rows(&conn, &sql), 0, "{column}");
        }
        let unknown = "UPDATE feeds SET level = 'weekly' WHERE id = 1";
        assert!(conn.execute(unknown, []).is_err());
    }

    #[test]
    fn migrating_from_version_eight_keeps_articles_read_times_favicons_and_foreign_keys() {
        let conn = migrated_from_version_eight();
        assert_eq!(
            texts(
                &conn,
                "SELECT concat_ws(' ', id, feed_id, published_at, fetched_at, content) FROM articles ORDER BY id"
            ),
            ["40 1 1000 1001 x", "41 5 2000 2001 y"]
        );
        assert_eq!(
            texts(
                &conn,
                "SELECT concat_ws(' ', article_id, opened_at) FROM read_articles ORDER BY article_id"
            ),
            ["40 0", "41 1234"]
        );
        assert_eq!(
            texts(
                &conn,
                "SELECT concat_ws(' ', id, coalesce(counting_since, 'never')) FROM feeds ORDER BY id"
            ),
            ["1 11", "2 12", "3 13", "4 14", "5 never"]
        );
        assert_eq!(
            count_rows(&conn, "SELECT version FROM favicons WHERE feed_id = 1"),
            7
        );
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
        conn.execute("DELETE FROM feeds WHERE id = 1", []).unwrap();
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM articles"), 1);
        assert_eq!(count_rows(&conn, "SELECT count(*) FROM favicons"), 0);
    }
}
