mod audit;
mod cookies;
mod current_user;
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

pub use current_user::CurrentUser;
pub use routes::{Auth, require_same_origin};

pub const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_users_and_sessions.sql")];

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub fn logout_form(can_log_out: bool) -> &'static str {
    if !can_log_out {
        return "";
    }
    r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
