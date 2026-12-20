use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub password_hash: Option<String>,
}

impl User {
    pub(crate) fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            username: row.get(1)?,
            password_hash: row.get(2)?,
        })
    }
}

pub fn count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
}

pub fn find_by_username(conn: &Connection, username: &str) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        "SELECT id, username, password_hash FROM users WHERE username = ?1",
        [username],
        User::from_row,
    )
    .optional()
}

pub fn create_first_with_password(
    conn: &Connection,
    username: &str,
    password_hash: &str,
) -> rusqlite::Result<bool> {
    let inserted = conn.execute(
        "INSERT INTO users (username, password_hash) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM users)",
        [username, password_hash],
    )?;
    Ok(inserted == 1)
}

pub fn replace_password_hash(
    conn: &Connection,
    user_id: i64,
    verified_hash: &str,
    new_hash: &str,
) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        "UPDATE users SET password_hash = ?3 WHERE id = ?1 AND password_hash = ?2",
        params![user_id, verified_hash, new_hash],
    )?;
    Ok(updated == 1)
}

pub fn find_or_create_passwordless(
    conn: &Connection,
    username: &str,
) -> rusqlite::Result<(User, bool)> {
    let inserted = conn.execute(
        "INSERT INTO users (username) VALUES (?1) ON CONFLICT (username) DO NOTHING",
        [username],
    )?;
    let user = find_by_username(conn, username)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    Ok((user, inserted == 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MIGRATIONS;
    use db_migrate::open_in_memory;

    #[test]
    fn count_reflects_inserted_users() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        assert_eq!(count(&conn).unwrap(), 0);
        create_first_with_password(&conn, "alice", "hash").unwrap();
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn create_first_succeeds_only_once() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        assert!(create_first_with_password(&conn, "alice", "hash").unwrap());
        assert!(!create_first_with_password(&conn, "bob", "hash").unwrap());
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn find_by_username_returns_none_then_user() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        assert_eq!(find_by_username(&conn, "alice").unwrap(), None);
        create_first_with_password(&conn, "alice", "hash").unwrap();
        let user = find_by_username(&conn, "alice").unwrap().unwrap();
        assert_eq!(user.username, "alice");
        assert_eq!(user.password_hash.as_deref(), Some("hash"));
    }

    #[test]
    fn find_or_create_passwordless_creates_user_without_hash() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let (user, created) = find_or_create_passwordless(&conn, "alice").unwrap();
        assert!(created);
        assert_eq!(user.username, "alice");
        assert_eq!(user.password_hash, None);
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn find_or_create_passwordless_returns_existing_user_with_hash() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "hash").unwrap();
        let (user, created) = find_or_create_passwordless(&conn, "alice").unwrap();
        assert!(!created);
        assert_eq!(user.password_hash.as_deref(), Some("hash"));
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn find_or_create_passwordless_reports_creation_only_once() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let (first, first_created) = find_or_create_passwordless(&conn, "alice").unwrap();
        let (second, second_created) = find_or_create_passwordless(&conn, "alice").unwrap();
        assert!(first_created);
        assert!(!second_created);
        assert_eq!(first, second);
    }

    fn id_of(conn: &Connection, username: &str) -> i64 {
        find_by_username(conn, username).unwrap().unwrap().id
    }

    fn hash_of(conn: &Connection, username: &str) -> Option<String> {
        find_by_username(conn, username)
            .unwrap()
            .unwrap()
            .password_hash
    }

    #[test]
    fn replace_password_hash_replaces_the_verified_hash() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "old").unwrap();
        let id = id_of(&conn, "alice");
        assert!(replace_password_hash(&conn, id, "old", "new").unwrap());
        assert_eq!(hash_of(&conn, "alice").as_deref(), Some("new"));
    }

    #[test]
    fn replace_password_hash_refuses_a_stale_hash_and_changes_nothing() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "current").unwrap();
        let id = id_of(&conn, "alice");
        assert!(!replace_password_hash(&conn, id, "old", "new").unwrap());
        assert_eq!(hash_of(&conn, "alice").as_deref(), Some("current"));
    }

    #[test]
    fn replace_password_hash_lets_only_one_of_two_changes_win() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "old").unwrap();
        let id = id_of(&conn, "alice");
        assert!(replace_password_hash(&conn, id, "old", "first").unwrap());
        assert!(!replace_password_hash(&conn, id, "old", "second").unwrap());
        assert_eq!(hash_of(&conn, "alice").as_deref(), Some("first"));
    }

    #[test]
    fn replace_password_hash_refuses_a_passwordless_user() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let (user, _) = find_or_create_passwordless(&conn, "alice").unwrap();
        for verified_hash in ["", "old"] {
            assert!(!replace_password_hash(&conn, user.id, verified_hash, "new").unwrap());
        }
        assert_eq!(hash_of(&conn, "alice"), None);
    }

    #[test]
    fn replace_password_hash_refuses_an_unknown_user() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "old").unwrap();
        let unknown = id_of(&conn, "alice") + 100;
        assert!(!replace_password_hash(&conn, unknown, "old", "new").unwrap());
        assert_eq!(hash_of(&conn, "alice").as_deref(), Some("old"));
    }

    #[test]
    fn replace_password_hash_leaves_other_users_alone() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "same").unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash) VALUES ('bob', 'same')",
            [],
        )
        .unwrap();
        let alice = id_of(&conn, "alice");
        assert!(replace_password_hash(&conn, alice, "same", "new").unwrap());
        assert_eq!(hash_of(&conn, "bob").as_deref(), Some("same"));
    }
}
