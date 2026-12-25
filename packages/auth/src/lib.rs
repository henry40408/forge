mod account;
mod account_page;
mod admin;
mod admin_page;
mod admin_status;
mod audit;
mod authz;
mod cookies;
mod current_user;
mod device;
mod forward_auth;
mod identity;
mod pages;
mod password;
mod password_policy;
mod reauth;
mod routes;
mod sessions;
mod setup_code;
mod temp_password;
mod throttle;
mod users;

#[cfg(test)]
mod english;

use axum::response::Html;
use ui::{Lang, Text};

pub use current_user::CurrentUser;
pub use routes::{Auth, require_same_origin};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewer {
    pub can_log_out: bool,
    pub is_admin: bool,
    pub lang: Lang,
}

pub type PageShell = fn(title: &str, current: &str, viewer: Viewer, body: &str) -> Html<String>;

pub const ACCOUNT_LINK: (&str, Text) = (
    "/account",
    Text {
        en: "Account",
        zh: "帳號",
    },
);

pub const USERS_LINK: (&str, Text) = (
    "/account/users",
    Text {
        en: "Users",
        zh: "使用者",
    },
);

pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_users_and_sessions.sql"),
    include_str!("../migrations/0002_session_devices.sql"),
    include_str!("../migrations/0003_admin.sql"),
];

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub fn nav_links(viewer: Viewer) -> Vec<(&'static str, &'static str)> {
    let account = viewer.can_log_out.then_some(ACCOUNT_LINK);
    let users = authz::can_manage_users(viewer).then_some(USERS_LINK);
    account
        .into_iter()
        .chain(users)
        .map(|(href, label)| (href, label.get(viewer.lang)))
        .collect()
}

pub fn logout_form(can_log_out: bool, lang: Lang) -> &'static str {
    if !can_log_out {
        return "";
    }
    match lang {
        Lang::En => {
            r#"<form method="post" action="/logout"><button type="submit">Sign out</button></form>"#
        }
        Lang::ZhHant => {
            r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn logout_form_posts_to_logout_when_the_user_can_log_out() {
        assert_eq!(
            logout_form(true, Lang::ZhHant),
            r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
        );
    }

    #[test]
    fn logout_form_is_empty_when_the_user_cannot_log_out() {
        assert_eq!(logout_form(false, Lang::ZhHant), "");
    }

    fn viewer(can_log_out: bool, is_admin: bool) -> Viewer {
        Viewer {
            can_log_out,
            is_admin,
            lang: Lang::ZhHant,
        }
    }

    #[test]
    fn nav_links_of_a_signed_in_user_are_the_account_only() {
        assert_eq!(nav_links(viewer(true, false)), vec![("/account", "帳號")]);
    }

    #[test]
    fn nav_links_of_a_signed_in_admin_are_the_account_then_the_users() {
        assert_eq!(
            nav_links(viewer(true, true)),
            vec![("/account", "帳號"), ("/account/users", "使用者")]
        );
    }

    #[test]
    fn nav_links_of_a_forward_auth_admin_are_the_users_only() {
        assert_eq!(
            nav_links(viewer(false, true)),
            vec![("/account/users", "使用者")]
        );
    }

    #[test]
    fn nav_links_of_a_forward_auth_user_are_empty() {
        assert_eq!(nav_links(viewer(false, false)), vec![]);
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
        assert_eq!(version, 3);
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

    const VERSION_TWO_ROWS: [&str; 4] = [
        "INSERT INTO users (id, username, password_hash) VALUES (5, 'alice', 'hash-a'), (3, 'bob', NULL), (9, 'carol', 'hash-c')",
        "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at, device) VALUES ('token-a', 'public-a', 5, 100, 300, 'Firefox')",
        "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at, device) VALUES ('token-b', 'public-b', 3, 7, 8, '')",
        "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at, device) VALUES ('token-c', 'public-c', 9, 1, 2, 'Safari')",
    ];

    fn upgraded_from_version_two() -> Connection {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..2]).unwrap();
        conn.execute_batch(&VERSION_TWO_ROWS.join(";")).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
        conn
    }

    fn number(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn user_version(conn: &Connection) -> i64 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn the_auth_migrations_are_three() {
        assert_eq!(MIGRATIONS.len(), 3);
    }

    #[test]
    fn upgrading_from_version_two_ends_at_version_three() {
        assert_eq!(user_version(&upgraded_from_version_two()), 3);
    }

    #[test]
    fn upgrading_from_version_two_makes_only_the_user_with_the_lowest_id_an_admin() {
        let conn = upgraded_from_version_two();
        let admins: Vec<String> = conn
            .prepare("SELECT username FROM users WHERE is_admin = 1")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(admins, ["bob"]);
    }

    #[test]
    fn upgrading_from_version_two_disables_nobody_and_forces_no_password_change() {
        let conn = upgraded_from_version_two();
        let flagged = "SELECT COUNT(*) FROM users WHERE disabled_at IS NOT NULL OR must_change_password <> 0 OR temp_password_expires_at IS NOT NULL";
        assert_eq!(number(&conn, flagged), 0);
        assert_eq!(number(&conn, "SELECT COUNT(*) FROM users"), 3);
    }

    #[test]
    fn upgrading_from_version_two_keeps_every_session_and_user_unchanged() {
        let conn = upgraded_from_version_two();
        let sessions: Vec<(String, i64, i64)> = conn
            .prepare("SELECT token, user_id, last_seen_at FROM sessions ORDER BY token")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let expected = [("token-a", 5, 300), ("token-b", 3, 8), ("token-c", 9, 2)]
            .map(|(token, user_id, last_seen_at)| (token.to_owned(), user_id, last_seen_at));
        assert_eq!(sessions, expected);
        let hashes: Vec<(String, Option<String>)> = conn
            .prepare("SELECT username, password_hash FROM users ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let expected_hashes = vec![
            ("bob".to_owned(), None),
            ("alice".to_owned(), Some("hash-a".to_owned())),
            ("carol".to_owned(), Some("hash-c".to_owned())),
        ];
        assert_eq!(hashes, expected_hashes);
        let mut violations = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!violations.exists([]).unwrap());
    }

    #[test]
    fn upgrading_an_empty_version_two_database_creates_no_admin() {
        let mut conn = db_migrate::open_in_memory(&MIGRATIONS[..2]).unwrap();
        db_migrate::migrate(&mut conn, MIGRATIONS).unwrap();
        assert_eq!(user_version(&conn), 3);
        assert_eq!(number(&conn, "SELECT COUNT(*) FROM users"), 0);
    }

    fn fresh_user() -> Connection {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        conn.execute("INSERT INTO users (username) VALUES ('alice')", [])
            .unwrap();
        conn
    }

    fn rejected(conn: &Connection, sql: &str) -> bool {
        conn.execute(sql, []).is_err()
    }

    #[test]
    fn a_user_inserted_without_the_new_columns_is_a_plain_user() {
        let conn = fresh_user();
        let row: (i64, i64, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT is_admin, must_change_password, temp_password_expires_at, disabled_at FROM users",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, (0, 0, None, None));
    }

    #[test]
    fn is_admin_accepts_only_zero_and_one() {
        let conn = fresh_user();
        for value in [2, -1] {
            let sql = format!("UPDATE users SET is_admin = {value}");
            assert!(rejected(&conn, &sql), "{value}");
        }
        for value in [1, 0] {
            let sql = format!("UPDATE users SET is_admin = {value}");
            assert!(!rejected(&conn, &sql), "{value}");
        }
    }

    #[test]
    fn must_change_password_accepts_only_zero_and_one() {
        let conn = fresh_user();
        for value in [2, -1] {
            let sql = format!("UPDATE users SET must_change_password = {value}");
            assert!(rejected(&conn, &sql), "{value}");
        }
        for value in [1, 0] {
            let sql = format!("UPDATE users SET must_change_password = {value}");
            assert!(!rejected(&conn, &sql), "{value}");
        }
    }

    #[test]
    fn a_temp_password_expiry_needs_the_forced_change_flag() {
        let conn = fresh_user();
        assert!(rejected(
            &conn,
            "UPDATE users SET temp_password_expires_at = 5"
        ));
        let both = "UPDATE users SET must_change_password = 1, temp_password_expires_at = 5";
        assert!(!rejected(&conn, both));
        assert!(rejected(&conn, "UPDATE users SET must_change_password = 0"));
        let used = "UPDATE users SET temp_password_expires_at = NULL, must_change_password = 0";
        assert!(!rejected(&conn, used));
    }

    #[test]
    fn a_forced_change_without_an_expiry_is_allowed_for_a_used_temp_password() {
        let conn = fresh_user();
        assert!(!rejected(
            &conn,
            "UPDATE users SET must_change_password = 1"
        ));
    }

    #[test]
    fn an_admin_cannot_be_disabled_and_a_disabled_user_cannot_become_an_admin() {
        let conn = fresh_user();
        assert!(!rejected(&conn, "UPDATE users SET is_admin = 1"));
        assert!(rejected(&conn, "UPDATE users SET disabled_at = 5"));
        assert!(!rejected(
            &conn,
            "UPDATE users SET is_admin = 0, disabled_at = 5"
        ));
        assert!(rejected(&conn, "UPDATE users SET is_admin = 1"));
        let both = "INSERT INTO users (username, is_admin, disabled_at) VALUES ('bob', 1, 5)";
        assert!(rejected(&conn, both));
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
