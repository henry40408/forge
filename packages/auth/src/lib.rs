mod cookies;
mod current_user;
mod identity;
mod pages;
mod password;
mod routes;
mod sessions;
mod setup_code;
mod users;

pub use current_user::CurrentUser;
pub use routes::{Auth, require_same_origin};

pub const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_users_and_sessions.sql")];

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

#[cfg(test)]
mod tests {
    use super::*;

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
