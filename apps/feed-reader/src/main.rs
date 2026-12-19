mod config;
mod discover;
mod favicon;
mod feed;
mod frequency;
mod html;
mod html_links;
mod image_type;
mod ingest;
mod net;
mod opml;
mod pages;
mod routes;
mod sanitize;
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

const MIGRATIONS: &[&str] = &[
    auth::MIGRATIONS[0],
    include_str!("../migrations/0001_feeds.sql"),
    include_str!("../migrations/0002_home.sql"),
    include_str!("../migrations/0003_per_user_feeds.sql"),
];

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = config::from_env()?;
    let conn = db_migrate::open(&config.database_path, MIGRATIONS)?;
    let state = build_state(conn, config.trusted_proxies, Fetcher::new())?;
    serve(config.addr, routes::router(state)).await
}

fn build_state(
    conn: Connection,
    trusted_proxies: Vec<IpAddr>,
    fetcher: Fetcher,
) -> Result<AppState, String> {
    let db = Arc::new(Mutex::new(conn));
    let auth = Auth::new(Arc::clone(&db), trusted_proxies)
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
    eprintln!("listening on {addr}");
    let app = router.into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .await
        .map_err(|error| format!("server error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::header::LOCATION;
    use axum::http::request::Builder;
    use axum::http::{Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;

    const TRUSTED_PEER: &str = "10.0.0.1:4000";
    const OTHER_PEER: &str = "192.0.2.7:4000";

    fn test_router() -> Router {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let trusted = vec![TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip()];
        let auth = Auth::new(Arc::clone(&db), trusted).unwrap();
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
        Request::builder().uri("/").extension(ConnectInfo(peer))
    }

    async fn send(builder: Builder) -> Response {
        let request = builder.body(Body::empty()).unwrap();
        test_router().oneshot(request).await.unwrap()
    }

    async fn body_text(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn migrations_include_auth_migrations_in_order() {
        assert!(db_migrate::includes_in_order(MIGRATIONS, auth::MIGRATIONS));
    }

    const INSERT_USER: &str = "INSERT INTO users (id, username) VALUES (1, 'alice')";
    const INSERT_FEED: &str = "INSERT INTO feeds (user_id, url, title, site_url) VALUES (1, 'https://example.com/feed', 'Example', 'https://example.com')";
    const INSERT_ARTICLE: &str = "INSERT INTO articles (feed_id, dedup_key, title, published_at, content) VALUES (1, 'a', 'A', 0, '')";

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
    fn migrations_add_home_columns_and_read_marks_table() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 4);
        for column in ["frequency", "frequency_day"] {
            let found: i64 = conn
                .query_row(
                    "SELECT count(*) FROM pragma_table_info('feeds') WHERE name = ?1",
                    [column],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "{column}");
        }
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
    fn frequency_accepts_known_values_and_rejects_others() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute_batch(&[INSERT_USER, INSERT_FEED].join(";"))
            .unwrap();
        for value in ["occasional", "regular", "frequent"] {
            let sql = format!("UPDATE feeds SET frequency = '{value}' WHERE id = 1");
            conn.execute(&sql, []).unwrap();
        }
        assert!(
            conn.execute("UPDATE feeds SET frequency = 'weekly' WHERE id = 1", [])
                .is_err()
        );
    }

    #[test]
    fn deleting_user_cascades_to_read_marks() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let setup = [
            INSERT_USER,
            INSERT_FEED,
            INSERT_ARTICLE,
            "INSERT INTO read_articles (article_id) VALUES (1)",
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
        let read_mark = "INSERT INTO read_articles (article_id) VALUES (1)";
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
            "INSERT INTO read_articles (article_id) VALUES (1)",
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
            "INSERT INTO articles (id, feed_id, dedup_key, title, published_at, content) VALUES (1, 1, 'a', 'A', 0, ''), (2, 2, 'a', 'A', 0, '')",
            "INSERT INTO read_articles (article_id) VALUES (1), (2)",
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
            "INSERT INTO articles (feed_id, dedup_key, title, published_at, content) VALUES (?1, 'b', 'B', 0, '')",
            [feed],
        )
        .unwrap();
        assert!(conn.last_insert_rowid() > 40);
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
        let response = send(builder).await;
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
        let response = send(home_request(OTHER_PEER)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(LOCATION).unwrap(), "/setup");
    }
}
