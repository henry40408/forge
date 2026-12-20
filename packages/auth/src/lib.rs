mod account;
mod account_page;
mod audit;
mod cookies;
mod current_user;
mod device;
mod forward_auth;
mod identity;
mod pages;
mod password;
mod password_policy;
mod routes;
mod sessions;
mod setup_code;
mod throttle;
mod users;

use axum::response::Html;

pub use current_user::CurrentUser;
pub use routes::{Auth, require_same_origin};

pub type PageShell = fn(title: &str, current: &str, can_log_out: bool, body: &str) -> Html<String>;

pub const ACCOUNT_LINK: (&str, &str) = ("/account", "帳號");

pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_users_and_sessions.sql"),
    include_str!("../migrations/0002_session_devices.sql"),
];

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub fn account_link(can_log_out: bool) -> Option<(&'static str, &'static str)> {
    can_log_out.then_some(ACCOUNT_LINK)
}

pub fn logout_form(can_log_out: bool) -> &'static str {
    if !can_log_out {
        return "";
    }
    r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn logout_form_posts_to_logout_when_the_user_can_log_out() {
        assert_eq!(
            logout_form(true),
            r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
        );
    }

    #[test]
    fn logout_form_is_empty_when_the_user_cannot_log_out() {
        assert_eq!(logout_form(false), "");
    }

    #[test]
    fn account_link_is_offered_only_to_users_who_can_log_out() {
        assert_eq!(account_link(true), Some(("/account", "帳號")));
        assert_eq!(account_link(false), None);
    }

    #[test]
    fn migrations_create_users_and_sessions_tables() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(version, MIGRATIONS.len() as i64);
        assert_eq!(tables, vec!["sessions", "users"]);
    }

    const VERSION_ONE_ROWS: [&str; 4] = [
        "INSERT INTO users (id, username, password_hash) VALUES (1, 'alice', 'hash-a'), (2, 'bob', NULL)",
        "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('token-a', 1, 100, 300)",
        "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('token-b', 1, 100, 300)",
        "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('token-c', 2, 7, 8)",
    ];

    fn upgraded_from_version_one() -> Connection {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..1]).unwrap();
        conn.execute_batch(&VERSION_ONE_ROWS.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
        conn
    }

    #[test]
    fn upgrading_from_version_one_keeps_every_session_with_an_empty_device() {
        let conn = upgraded_from_version_one();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let rows: Vec<(String, i64, i64, i64, String)> = conn
            .prepare("SELECT token, user_id, created_at, last_seen_at, device FROM sessions ORDER BY token")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let expected = [
            ("token-a", 1, 100, 300),
            ("token-b", 1, 100, 300),
            ("token-c", 2, 7, 8),
        ]
        .map(|(token, user_id, created_at, last_seen_at)| {
            (
                token.to_owned(),
                user_id,
                created_at,
                last_seen_at,
                String::new(),
            )
        });
        assert_eq!(version, 2);
        assert_eq!(rows, expected);
    }

    #[test]
    fn upgrading_from_version_one_gives_each_session_its_own_random_public_id() {
        let conn = upgraded_from_version_one();
        let mut public_ids: Vec<String> = conn
            .prepare("SELECT public_id FROM sessions")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for public_id in &public_ids {
            let is_lower_hex = public_id
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            assert!(public_id.len() == 32 && is_lower_hex, "{public_id}");
        }
        public_ids.sort();
        public_ids.dedup();
        assert_eq!(public_ids.len(), 3);
    }

    #[test]
    fn upgrading_from_version_one_keeps_users_and_valid_references() {
        let conn = upgraded_from_version_one();
        let users: Vec<(i64, String, Option<String>)> = conn
            .prepare("SELECT id, username, password_hash FROM users ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let expected = vec![
            (1, "alice".to_owned(), Some("hash-a".to_owned())),
            (2, "bob".to_owned(), None),
        ];
        assert_eq!(users, expected);
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
    }

    #[test]
    fn upgrading_from_version_one_indexes_sessions_by_user() {
        let conn = upgraded_from_version_one();
        let indexed: String = conn
            .query_row(
                "SELECT tbl_name FROM sqlite_master WHERE type = 'index' AND name = 'sessions_by_user'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, "sessions");
    }

    #[test]
    fn a_session_without_a_public_id_is_rejected() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute("INSERT INTO users (username) VALUES ('alice')", [])
            .unwrap();
        let inserted = conn.execute(
            "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES ('t', 1, 0, 0)",
            [],
        );
        assert!(inserted.is_err());
    }

    #[test]
    fn two_sessions_cannot_share_a_public_id() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute("INSERT INTO users (username) VALUES ('alice')", [])
            .unwrap();
        let insert = "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES (?1, 'same', 1, 0, 0)";
        conn.execute(insert, ["first"]).unwrap();
        assert!(conn.execute(insert, ["second"]).is_err());
    }

    #[test]
    fn a_session_without_a_device_gets_the_empty_device() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute("INSERT INTO users (username) VALUES ('alice')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES ('t', 'p', 1, 0, 0)",
            [],
        )
        .unwrap();
        let device: String = conn
            .query_row("SELECT device FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(device, "");
    }

    #[test]
    fn the_sessions_table_is_strict() {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute("INSERT INTO users (username) VALUES ('alice')", [])
            .unwrap();
        let inserted = conn.execute(
            "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES ('t', 'p', 1, 'not a number', 0)",
            [],
        );
        assert!(inserted.is_err());
    }
}
