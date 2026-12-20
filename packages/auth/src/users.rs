use crate::sessions;
use rusqlite::{Connection, OptionalExtension, Row, params};

pub(crate) const USER_COLUMNS: &str = "users.id, users.username, users.password_hash, users.is_admin, users.must_change_password, users.temp_password_expires_at, users.disabled_at";

const ACTOR_IS_ADMIN: &str = "EXISTS (SELECT 1 FROM users AS actor WHERE actor.id = ?1 AND actor.is_admin = 1 AND (?3 = 1 OR actor.must_change_password = 0))";

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub password_hash: Option<String>,
    pub is_admin: bool,
    pub must_change_password: bool,
    pub temp_password_expires_at: Option<i64>,
    pub disabled_at: Option<i64>,
}

impl User {
    pub(crate) fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            username: row.get(1)?,
            password_hash: row.get(2)?,
            is_admin: row.get(3)?,
            must_change_password: row.get(4)?,
            temp_password_expires_at: row.get(5)?,
            disabled_at: row.get(6)?,
        })
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled_at.is_some()
    }

    pub fn has_password(&self) -> bool {
        self.password_hash.is_some()
    }
}

pub struct AdminWrite {
    pub actor: i64,
    pub target: i64,
    pub forward_auth: bool,
}

pub struct TempPassword {
    pub hash: String,
    pub expires_at: i64,
}

pub struct NewTempUser<'a> {
    pub actor: i64,
    pub username: &'a str,
    pub temp: TempPassword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherAdmins {
    pub total: i64,
    pub with_password: i64,
}

fn name_is_free(parameter: u8) -> String {
    format!("NOT EXISTS (SELECT 1 FROM users WHERE username = ?{parameter} COLLATE NOCASE)")
}

pub fn count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
}

pub fn find_by_username(conn: &Connection, username: &str) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users WHERE username = ?1"),
        [username],
        User::from_row,
    )
    .optional()
}

pub fn find_by_id(conn: &Connection, id: i64) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1"),
        [id],
        User::from_row,
    )
    .optional()
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<User>> {
    conn.prepare(&format!(
        "SELECT {USER_COLUMNS} FROM users ORDER BY username"
    ))?
    .query_map([], User::from_row)?
    .collect()
}

pub fn name_has_case_variant(conn: &Connection, username: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM users WHERE username = ?1 COLLATE NOCASE AND username <> ?1)",
        [username],
        |row| row.get(0),
    )
}

pub fn create_first_with_password(
    conn: &Connection,
    username: &str,
    password_hash: &str,
) -> rusqlite::Result<bool> {
    let inserted = conn.execute(
        "INSERT INTO users (username, password_hash, is_admin) SELECT ?1, ?2, 1 WHERE NOT EXISTS (SELECT 1 FROM users)",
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
        "UPDATE users SET password_hash = ?3, must_change_password = 0, temp_password_expires_at = NULL WHERE id = ?1 AND password_hash = ?2",
        params![user_id, verified_hash, new_hash],
    )?;
    Ok(updated == 1)
}

pub fn find_or_create_passwordless(
    conn: &Connection,
    username: &str,
) -> rusqlite::Result<Option<(User, bool)>> {
    let inserted = conn.execute(
        &format!(
            "INSERT INTO users (username, is_admin) SELECT ?1, NOT EXISTS (SELECT 1 FROM users) WHERE {} ON CONFLICT (username) DO NOTHING",
            name_is_free(1)
        ),
        [username],
    )?;
    let user = find_by_username(conn, username)?;
    Ok(user.map(|user| (user, inserted == 1)))
}

pub fn create_with_temp_password(conn: &Connection, new: &NewTempUser) -> rusqlite::Result<bool> {
    let inserted = conn.execute(
        &format!(
            "INSERT INTO users (username, password_hash, must_change_password, temp_password_expires_at) SELECT ?2, ?4, 1, ?5 WHERE {} AND {ACTOR_IS_ADMIN} ON CONFLICT (username) DO NOTHING",
            name_is_free(2)
        ),
        params![
            new.actor,
            new.username,
            false,
            new.temp.hash,
            new.temp.expires_at
        ],
    )?;
    Ok(inserted == 1)
}

pub fn issue_temp_password(
    conn: &Connection,
    write: &AdminWrite,
    temp: &TempPassword,
) -> rusqlite::Result<Option<usize>> {
    let transaction = conn.unchecked_transaction()?;
    let updated = transaction.execute(
        &format!(
            "UPDATE users SET password_hash = ?4, must_change_password = 1, temp_password_expires_at = ?5 WHERE id = ?2 AND id <> ?1 AND {ACTOR_IS_ADMIN}"
        ),
        params![
            write.actor,
            write.target,
            write.forward_auth,
            temp.hash,
            temp.expires_at
        ],
    )?;
    if updated != 1 {
        return Ok(None);
    }
    let ended = sessions::end_all(&transaction, write.target)?;
    transaction.commit()?;
    Ok(Some(ended))
}

pub fn consume_temp_password(
    conn: &Connection,
    user_id: i64,
    verified_hash: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        "UPDATE users SET temp_password_expires_at = NULL WHERE id = ?1 AND password_hash = ?2 AND must_change_password = 1 AND temp_password_expires_at > ?3",
        params![user_id, verified_hash, now],
    )?;
    Ok(updated == 1)
}

pub fn grant_admin(conn: &Connection, write: &AdminWrite) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        &format!(
            "UPDATE users SET is_admin = 1 WHERE id = ?2 AND is_admin = 0 AND disabled_at IS NULL AND {ACTOR_IS_ADMIN}"
        ),
        params![write.actor, write.target, write.forward_auth],
    )?;
    Ok(updated == 1)
}

pub fn revoke_admin(conn: &Connection, write: &AdminWrite) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        &format!(
            "UPDATE users SET is_admin = 0 WHERE id = ?2 AND is_admin = 1 AND {ACTOR_IS_ADMIN} AND EXISTS (SELECT 1 FROM users AS other WHERE other.id <> ?2 AND other.is_admin = 1 AND other.disabled_at IS NULL AND (?3 = 1 OR other.password_hash IS NOT NULL))"
        ),
        params![write.actor, write.target, write.forward_auth],
    )?;
    Ok(updated == 1)
}

pub fn disable(conn: &Connection, write: &AdminWrite, now: i64) -> rusqlite::Result<Option<usize>> {
    let transaction = conn.unchecked_transaction()?;
    let updated = transaction.execute(
        &format!(
            "UPDATE users SET disabled_at = ?4 WHERE id = ?2 AND id <> ?1 AND is_admin = 0 AND disabled_at IS NULL AND {ACTOR_IS_ADMIN}"
        ),
        params![write.actor, write.target, write.forward_auth, now],
    )?;
    if updated != 1 {
        return Ok(None);
    }
    let ended = sessions::end_all(&transaction, write.target)?;
    transaction.commit()?;
    Ok(Some(ended))
}

pub fn enable(conn: &Connection, write: &AdminWrite) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        &format!(
            "UPDATE users SET disabled_at = NULL WHERE id = ?2 AND disabled_at IS NOT NULL AND {ACTOR_IS_ADMIN}"
        ),
        params![write.actor, write.target, write.forward_auth],
    )?;
    Ok(updated == 1)
}

pub fn other_admins(conn: &Connection, target_id: i64) -> rusqlite::Result<OtherAdmins> {
    conn.query_row(
        "SELECT COUNT(*), COUNT(password_hash) FROM users WHERE is_admin = 1 AND disabled_at IS NULL AND id <> ?1",
        [target_id],
        |row| {
            Ok(OtherAdmins {
                total: row.get(0)?,
                with_password: row.get(1)?,
            })
        },
    )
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
        let (user, created) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
        assert!(created);
        assert_eq!(user.username, "alice");
        assert_eq!(user.password_hash, None);
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn find_or_create_passwordless_returns_existing_user_with_hash() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "hash").unwrap();
        let (user, created) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
        assert!(!created);
        assert_eq!(user.password_hash.as_deref(), Some("hash"));
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn find_or_create_passwordless_reports_creation_only_once() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let (first, first_created) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
        let (second, second_created) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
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
        let (user, _) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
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

    const NOW: i64 = 1_000_000;
    const DAY: i64 = 24 * 60 * 60;

    struct Scene {
        conn: Connection,
        alice: i64,
        bob: i64,
        carol: i64,
    }

    fn scene() -> Scene {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "hash-alice").unwrap();
        let alice = id_of(&conn, "alice");
        let bob = insert_user(&conn, "bob", Some("hash-bob"));
        let carol = insert_user(&conn, "carol", Some("hash-carol"));
        Scene {
            conn,
            alice,
            bob,
            carol,
        }
    }

    fn insert_user(conn: &Connection, username: &str, password_hash: Option<&str>) -> i64 {
        conn.execute(
            "INSERT INTO users (username, password_hash) VALUES (?1, ?2)",
            params![username, password_hash],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn update(conn: &Connection, id: i64, assignment: &str) {
        conn.execute(
            &format!("UPDATE users SET {assignment} WHERE id = ?1"),
            [id],
        )
        .unwrap();
    }

    fn make_admin(conn: &Connection, id: i64) {
        update(conn, id, "is_admin = 1");
    }

    fn force_change(conn: &Connection, id: i64) {
        update(conn, id, "must_change_password = 1");
    }

    fn disable_user(conn: &Connection, id: i64) {
        update(conn, id, &format!("disabled_at = {NOW}"));
    }

    fn clear_password(conn: &Connection, id: i64) {
        update(conn, id, "password_hash = NULL");
    }

    fn give_temp_password(conn: &Connection, id: i64, expires_at: Option<i64>) {
        conn.execute(
            "UPDATE users SET password_hash = 'temp-hash', must_change_password = 1, temp_password_expires_at = ?2 WHERE id = ?1",
            params![id, expires_at],
        )
        .unwrap();
    }

    fn add_session(conn: &Connection, token: &str, user_id: i64) {
        conn.execute(
            "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES (?1, ?1, ?2, 0, 0)",
            params![token, user_id],
        )
        .unwrap();
    }

    fn sessions_of(conn: &Connection, user_id: i64) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE user_id = ?1",
            [user_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn fetch(conn: &Connection, id: i64) -> User {
        find_by_id(conn, id).unwrap().unwrap()
    }

    fn write(actor: i64, target: i64, forward_auth: bool) -> AdminWrite {
        AdminWrite {
            actor,
            target,
            forward_auth,
        }
    }

    fn temp(hash: &str) -> TempPassword {
        TempPassword {
            hash: hash.to_owned(),
            expires_at: NOW + DAY,
        }
    }

    fn issue(scene: &Scene, actor: i64, target: i64) -> Option<usize> {
        let write = write(actor, target, false);
        issue_temp_password(&scene.conn, &write, &temp("temp-hash")).unwrap()
    }

    fn create_named(scene: &Scene, actor: i64, username: &str) -> bool {
        let new = NewTempUser {
            actor,
            username,
            temp: temp("temp-hash"),
        };
        create_with_temp_password(&scene.conn, &new).unwrap()
    }

    fn user_count(conn: &Connection) -> i64 {
        count(conn).unwrap()
    }

    #[test]
    fn user_reports_whether_it_is_disabled_and_whether_it_has_a_password() {
        let scene = scene();
        let bob = fetch(&scene.conn, scene.bob);
        assert!(!bob.is_disabled());
        assert!(bob.has_password());
        disable_user(&scene.conn, scene.bob);
        clear_password(&scene.conn, scene.bob);
        let disabled = fetch(&scene.conn, scene.bob);
        assert!(disabled.is_disabled());
        assert!(!disabled.has_password());
    }

    #[test]
    fn a_new_user_row_is_a_plain_user() {
        let scene = scene();
        let bob = fetch(&scene.conn, scene.bob);
        assert!(!bob.is_admin);
        assert!(!bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, None);
        assert_eq!(bob.disabled_at, None);
    }

    #[test]
    fn create_first_makes_the_first_user_an_admin_with_no_other_flag() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", "hash").unwrap();
        let alice = find_by_username(&conn, "alice").unwrap().unwrap();
        assert!(alice.is_admin);
        assert!(!alice.must_change_password);
        assert_eq!(alice.temp_password_expires_at, None);
        assert_eq!(alice.disabled_at, None);
    }

    #[test]
    fn find_or_create_passwordless_makes_only_the_first_user_an_admin() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let (first, _) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
        let (second, _) = find_or_create_passwordless(&conn, "bob").unwrap().unwrap();
        assert!(first.is_admin);
        assert!(!second.is_admin);
        let (again, created) = find_or_create_passwordless(&conn, "bob").unwrap().unwrap();
        assert!(!created);
        assert!(!again.is_admin);
        assert!(id_of(&conn, "alice") < id_of(&conn, "bob"));
    }

    #[test]
    fn find_or_create_passwordless_returns_a_disabled_user_unchanged() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        let before = fetch(&scene.conn, scene.bob);
        let (found, created) = find_or_create_passwordless(&scene.conn, "bob")
            .unwrap()
            .unwrap();
        assert!(!created);
        assert_eq!(found, before);
        assert_eq!(found.disabled_at, Some(NOW));
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn find_or_create_passwordless_refuses_a_name_that_differs_only_in_ascii_case() {
        let scene = scene();
        for variant in ["Bob", "BOB", "bOb"] {
            let found = find_or_create_passwordless(&scene.conn, variant).unwrap();
            assert_eq!(found, None, "{variant}");
        }
        assert_eq!(user_count(&scene.conn), 3);
        assert_eq!(find_by_username(&scene.conn, "Bob").unwrap(), None);
    }

    #[test]
    fn find_or_create_passwordless_refuses_a_case_variant_of_a_disabled_user() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        assert_eq!(
            find_or_create_passwordless(&scene.conn, "Bob").unwrap(),
            None
        );
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn find_or_create_passwordless_returns_each_of_two_rows_that_differ_only_in_case() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let lower = insert_user(&conn, "alice", None);
        let upper = insert_user(&conn, "Alice", None);
        let (found_lower, created_lower) = find_or_create_passwordless(&conn, "alice")
            .unwrap()
            .unwrap();
        let (found_upper, created_upper) = find_or_create_passwordless(&conn, "Alice")
            .unwrap()
            .unwrap();
        assert!(!created_lower && !created_upper);
        assert_eq!(found_lower.id, lower);
        assert_eq!(found_upper.id, upper);
        assert_eq!(user_count(&conn), 2);
    }

    #[test]
    fn find_or_create_passwordless_does_not_fold_non_ascii_case() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        insert_user(&conn, "émile", None);
        let (user, created) = find_or_create_passwordless(&conn, "Émile")
            .unwrap()
            .unwrap();
        assert!(created);
        assert_eq!(user.username, "Émile");
        assert_eq!(user_count(&conn), 2);
    }

    #[test]
    fn name_has_case_variant_is_true_only_for_a_different_letter_case() {
        let scene = scene();
        assert!(!name_has_case_variant(&scene.conn, "bob").unwrap());
        assert!(!name_has_case_variant(&scene.conn, "dave").unwrap());
        for variant in ["Bob", "BOB"] {
            assert!(
                name_has_case_variant(&scene.conn, variant).unwrap(),
                "{variant}"
            );
        }
    }

    #[test]
    fn name_has_case_variant_sees_a_disabled_user() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        assert!(name_has_case_variant(&scene.conn, "Bob").unwrap());
    }

    #[test]
    fn name_has_case_variant_does_not_fold_non_ascii_case() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        insert_user(&conn, "émile", None);
        assert!(!name_has_case_variant(&conn, "Émile").unwrap());
    }

    #[test]
    fn create_with_temp_password_adds_a_user_who_must_set_a_new_password() {
        let scene = scene();
        assert!(create_named(&scene, scene.alice, "dave"));
        let dave = find_by_username(&scene.conn, "dave").unwrap().unwrap();
        assert_eq!(dave.password_hash.as_deref(), Some("temp-hash"));
        assert!(dave.must_change_password);
        assert_eq!(dave.temp_password_expires_at, Some(NOW + DAY));
        assert!(!dave.is_admin);
        assert_eq!(dave.disabled_at, None);
        assert_eq!(user_count(&scene.conn), 4);
    }

    #[test]
    fn create_with_temp_password_refuses_a_name_that_is_taken() {
        let scene = scene();
        assert!(!create_named(&scene, scene.alice, "bob"));
        assert_eq!(user_count(&scene.conn), 3);
        assert_eq!(
            fetch(&scene.conn, scene.bob).password_hash.as_deref(),
            Some("hash-bob")
        );
    }

    #[test]
    fn create_with_temp_password_refuses_a_name_that_differs_only_in_ascii_case() {
        let scene = scene();
        for variant in ["Bob", "BOB"] {
            assert!(!create_named(&scene, scene.alice, variant), "{variant}");
        }
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn create_with_temp_password_keeps_the_name_of_a_disabled_user_taken() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        for name in ["bob", "Bob"] {
            assert!(!create_named(&scene, scene.alice, name), "{name}");
        }
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn create_with_temp_password_does_not_fold_non_ascii_case() {
        let scene = scene();
        insert_user(&scene.conn, "émile", None);
        assert!(create_named(&scene, scene.alice, "Émile"));
    }

    #[test]
    fn create_with_temp_password_refuses_an_actor_that_is_not_an_admin() {
        let scene = scene();
        assert!(!create_named(&scene, scene.bob, "dave"));
        assert!(!create_named(&scene, scene.bob + 100, "dave"));
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn create_with_temp_password_refuses_an_admin_with_a_pending_forced_change() {
        let scene = scene();
        force_change(&scene.conn, scene.alice);
        assert!(!create_named(&scene, scene.alice, "dave"));
        assert_eq!(user_count(&scene.conn), 3);
    }

    fn assert_pending_change_blocks_only_password_mode(
        prepare: fn(&Scene),
        act: fn(&Scene, bool) -> bool,
    ) {
        let clean = scene();
        prepare(&clean);
        assert!(act(&clean, false), "without a pending change");
        for forward_auth in [false, true] {
            let scene = scene();
            prepare(&scene);
            force_change(&scene.conn, scene.alice);
            assert_eq!(
                act(&scene, forward_auth),
                forward_auth,
                "forward_auth = {forward_auth}"
            );
        }
    }

    #[test]
    fn issue_temp_password_needs_no_pending_forced_change_in_password_mode_only() {
        assert_pending_change_blocks_only_password_mode(
            |_| {},
            |scene, forward_auth| {
                let write = write(scene.alice, scene.bob, forward_auth);
                let issued = issue_temp_password(&scene.conn, &write, &temp("t")).unwrap();
                issued.is_some()
            },
        );
    }

    #[test]
    fn grant_admin_needs_no_pending_forced_change_in_password_mode_only() {
        assert_pending_change_blocks_only_password_mode(
            |_| {},
            |scene, forward_auth| {
                grant_admin(&scene.conn, &write(scene.alice, scene.bob, forward_auth)).unwrap()
            },
        );
    }

    #[test]
    fn revoke_admin_needs_no_pending_forced_change_in_password_mode_only() {
        assert_pending_change_blocks_only_password_mode(
            |scene| make_admin(&scene.conn, scene.carol),
            |scene, forward_auth| {
                revoke_admin(&scene.conn, &write(scene.alice, scene.carol, forward_auth)).unwrap()
            },
        );
    }

    #[test]
    fn disable_needs_no_pending_forced_change_in_password_mode_only() {
        assert_pending_change_blocks_only_password_mode(
            |_| {},
            |scene, forward_auth| {
                let write = write(scene.alice, scene.bob, forward_auth);
                disable(&scene.conn, &write, NOW).unwrap().is_some()
            },
        );
    }

    #[test]
    fn enable_needs_no_pending_forced_change_in_password_mode_only() {
        assert_pending_change_blocks_only_password_mode(
            |scene| disable_user(&scene.conn, scene.bob),
            |scene, forward_auth| {
                enable(&scene.conn, &write(scene.alice, scene.bob, forward_auth)).unwrap()
            },
        );
    }

    #[test]
    fn issue_temp_password_replaces_the_hash_and_demands_a_new_password() {
        let scene = scene();
        assert_eq!(issue(&scene, scene.alice, scene.bob), Some(0));
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.password_hash.as_deref(), Some("temp-hash"));
        assert!(bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, Some(NOW + DAY));
    }

    #[test]
    fn issue_temp_password_ends_every_session_of_the_target_and_only_those() {
        let scene = scene();
        add_session(&scene.conn, "bob-1", scene.bob);
        add_session(&scene.conn, "bob-2", scene.bob);
        add_session(&scene.conn, "carol-1", scene.carol);
        add_session(&scene.conn, "alice-1", scene.alice);
        assert_eq!(issue(&scene, scene.alice, scene.bob), Some(2));
        assert_eq!(sessions_of(&scene.conn, scene.bob), 0);
        assert_eq!(sessions_of(&scene.conn, scene.carol), 1);
        assert_eq!(sessions_of(&scene.conn, scene.alice), 1);
    }

    #[test]
    fn issue_temp_password_refuses_the_actor_itself() {
        let scene = scene();
        add_session(&scene.conn, "alice-1", scene.alice);
        assert_eq!(issue(&scene, scene.alice, scene.alice), None);
        let alice = fetch(&scene.conn, scene.alice);
        assert_eq!(alice.password_hash.as_deref(), Some("hash-alice"));
        assert!(!alice.must_change_password);
        assert_eq!(sessions_of(&scene.conn, scene.alice), 1);
    }

    #[test]
    fn issue_temp_password_refuses_an_actor_that_is_not_an_admin() {
        let scene = scene();
        add_session(&scene.conn, "carol-1", scene.carol);
        assert_eq!(issue(&scene, scene.bob, scene.carol), None);
        let carol = fetch(&scene.conn, scene.carol);
        assert_eq!(carol.password_hash.as_deref(), Some("hash-carol"));
        assert!(!carol.must_change_password);
        assert_eq!(sessions_of(&scene.conn, scene.carol), 1);
    }

    #[test]
    fn issue_temp_password_refuses_an_unknown_target() {
        let scene = scene();
        assert_eq!(issue(&scene, scene.alice, scene.carol + 100), None);
    }

    #[test]
    fn issue_temp_password_keeps_a_disabled_user_disabled() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        assert_eq!(issue(&scene, scene.alice, scene.bob), Some(0));
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.disabled_at, Some(NOW));
        assert!(bob.must_change_password);
        assert_eq!(bob.password_hash.as_deref(), Some("temp-hash"));
    }

    #[test]
    fn issue_temp_password_gives_a_user_without_a_password_one() {
        let scene = scene();
        clear_password(&scene.conn, scene.bob);
        assert_eq!(issue(&scene, scene.alice, scene.bob), Some(0));
        let bob = fetch(&scene.conn, scene.bob);
        assert!(bob.has_password());
        assert!(bob.must_change_password);
    }

    #[test]
    fn issue_temp_password_works_on_another_admin() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        assert_eq!(issue(&scene, scene.alice, scene.carol), Some(0));
        assert!(fetch(&scene.conn, scene.carol).is_admin);
    }

    #[test]
    fn issue_temp_password_replaces_an_earlier_temp_password() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW - 1));
        let write = write(scene.alice, scene.bob, false);
        let fresh = TempPassword {
            hash: "fresh-hash".to_owned(),
            expires_at: NOW + 2 * DAY,
        };
        issue_temp_password(&scene.conn, &write, &fresh).unwrap();
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.password_hash.as_deref(), Some("fresh-hash"));
        assert_eq!(bob.temp_password_expires_at, Some(NOW + 2 * DAY));
    }

    #[test]
    fn consume_temp_password_succeeds_once_and_marks_the_temp_used() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        assert!(consume_temp_password(&scene.conn, scene.bob, "temp-hash", NOW).unwrap());
        assert!(!consume_temp_password(&scene.conn, scene.bob, "temp-hash", NOW).unwrap());
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.temp_password_expires_at, None);
        assert!(bob.must_change_password);
        assert_eq!(bob.password_hash.as_deref(), Some("temp-hash"));
    }

    #[test]
    fn consume_temp_password_fails_from_the_expiry_second_on() {
        for (now, expected) in [
            (NOW, true),
            (NOW + DAY - 1, true),
            (NOW + DAY, false),
            (NOW + DAY + 1, false),
        ] {
            let scene = scene();
            give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
            let consumed = consume_temp_password(&scene.conn, scene.bob, "temp-hash", now);
            assert_eq!(consumed.unwrap(), expected, "now = {now}");
            let kept = fetch(&scene.conn, scene.bob).temp_password_expires_at;
            assert_eq!(kept.is_some(), !expected, "now = {now}");
        }
    }

    #[test]
    fn consume_temp_password_refuses_a_stale_hash() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        assert!(!consume_temp_password(&scene.conn, scene.bob, "older-hash", NOW).unwrap());
        assert_eq!(
            fetch(&scene.conn, scene.bob).temp_password_expires_at,
            Some(NOW + DAY)
        );
    }

    #[test]
    fn consume_temp_password_refuses_a_user_without_the_forced_change() {
        let scene = scene();
        assert!(!consume_temp_password(&scene.conn, scene.bob, "hash-bob", NOW).unwrap());
        assert!(!consume_temp_password(&scene.conn, scene.bob + 100, "hash-bob", NOW).unwrap());
    }

    #[test]
    fn consume_temp_password_refuses_a_temp_that_was_already_used() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, None);
        assert!(!consume_temp_password(&scene.conn, scene.bob, "temp-hash", NOW).unwrap());
    }

    #[test]
    fn consume_temp_password_leaves_other_users_alone() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        give_temp_password(&scene.conn, scene.carol, Some(NOW + DAY));
        assert!(consume_temp_password(&scene.conn, scene.bob, "temp-hash", NOW).unwrap());
        assert_eq!(
            fetch(&scene.conn, scene.carol).temp_password_expires_at,
            Some(NOW + DAY)
        );
    }

    #[test]
    fn replace_password_hash_clears_the_forced_change_of_an_unused_temp() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        assert!(replace_password_hash(&scene.conn, scene.bob, "temp-hash", "new").unwrap());
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.password_hash.as_deref(), Some("new"));
        assert!(!bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, None);
    }

    #[test]
    fn replace_password_hash_clears_the_forced_change_of_a_used_temp() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, None);
        assert!(replace_password_hash(&scene.conn, scene.bob, "temp-hash", "new").unwrap());
        assert!(!fetch(&scene.conn, scene.bob).must_change_password);
    }

    #[test]
    fn replace_password_hash_keeps_the_forced_change_when_the_hash_is_stale() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        assert!(!replace_password_hash(&scene.conn, scene.bob, "older-hash", "new").unwrap());
        let bob = fetch(&scene.conn, scene.bob);
        assert!(bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, Some(NOW + DAY));
        assert_eq!(bob.password_hash.as_deref(), Some("temp-hash"));
    }

    #[test]
    fn grant_admin_works_once() {
        let scene = scene();
        let write = write(scene.alice, scene.bob, false);
        assert!(grant_admin(&scene.conn, &write).unwrap());
        assert!(!grant_admin(&scene.conn, &write).unwrap());
        assert!(fetch(&scene.conn, scene.bob).is_admin);
        assert!(!fetch(&scene.conn, scene.carol).is_admin);
    }

    #[test]
    fn grant_admin_refuses_a_disabled_target() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        assert!(!grant_admin(&scene.conn, &write(scene.alice, scene.bob, false)).unwrap());
        let bob = fetch(&scene.conn, scene.bob);
        assert!(!bob.is_admin);
        assert_eq!(bob.disabled_at, Some(NOW));
    }

    #[test]
    fn grant_admin_refuses_an_actor_that_is_not_an_admin() {
        let scene = scene();
        assert!(!grant_admin(&scene.conn, &write(scene.bob, scene.carol, false)).unwrap());
        assert!(!fetch(&scene.conn, scene.carol).is_admin);
    }

    #[test]
    fn grant_admin_refuses_an_unknown_target() {
        let scene = scene();
        assert!(!grant_admin(&scene.conn, &write(scene.alice, scene.carol + 100, false)).unwrap());
    }

    #[test]
    fn revoke_admin_refuses_the_last_admin_even_for_the_admin_itself() {
        for forward_auth in [false, true] {
            let scene = scene();
            let write = write(scene.alice, scene.alice, forward_auth);
            assert!(!revoke_admin(&scene.conn, &write).unwrap());
            assert!(fetch(&scene.conn, scene.alice).is_admin);
        }
    }

    #[test]
    fn revoke_admin_lets_an_admin_step_down_while_another_admin_remains() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        assert!(revoke_admin(&scene.conn, &write(scene.alice, scene.alice, false)).unwrap());
        assert!(!fetch(&scene.conn, scene.alice).is_admin);
        assert!(fetch(&scene.conn, scene.carol).is_admin);
    }

    #[test]
    fn revoke_admin_demotes_another_admin_but_never_the_last_one() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        assert!(revoke_admin(&scene.conn, &write(scene.alice, scene.carol, false)).unwrap());
        assert!(!revoke_admin(&scene.conn, &write(scene.alice, scene.alice, false)).unwrap());
        assert!(fetch(&scene.conn, scene.alice).is_admin);
        assert!(!fetch(&scene.conn, scene.carol).is_admin);
    }

    #[test]
    fn revoke_admin_refuses_an_actor_that_was_demoted_meanwhile() {
        let scene = scene();
        make_admin(&scene.conn, scene.bob);
        make_admin(&scene.conn, scene.carol);
        assert!(revoke_admin(&scene.conn, &write(scene.carol, scene.alice, false)).unwrap());
        assert!(!revoke_admin(&scene.conn, &write(scene.alice, scene.bob, false)).unwrap());
        assert!(fetch(&scene.conn, scene.bob).is_admin);
    }

    #[test]
    fn revoke_admin_refuses_a_user_who_is_not_an_admin() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        assert!(!revoke_admin(&scene.conn, &write(scene.alice, scene.bob, false)).unwrap());
        assert!(!revoke_admin(&scene.conn, &write(scene.alice, scene.bob + 100, false)).unwrap());
    }

    #[test]
    fn revoke_admin_ignores_other_admins_without_a_password_in_password_mode() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        clear_password(&scene.conn, scene.carol);
        let write = write(scene.alice, scene.alice, false);
        assert!(!revoke_admin(&scene.conn, &write).unwrap());
        assert!(fetch(&scene.conn, scene.alice).is_admin);
    }

    #[test]
    fn revoke_admin_counts_other_admins_without_a_password_under_forward_auth() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        clear_password(&scene.conn, scene.carol);
        assert!(revoke_admin(&scene.conn, &write(scene.alice, scene.alice, true)).unwrap());
        assert!(!fetch(&scene.conn, scene.alice).is_admin);
    }

    #[test]
    fn revoke_admin_counts_another_admin_who_holds_a_temp_password() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        give_temp_password(&scene.conn, scene.carol, Some(NOW + DAY));
        assert!(revoke_admin(&scene.conn, &write(scene.alice, scene.alice, false)).unwrap());
    }

    fn prepare_admins(scene: &Scene, other_admins: &[(i64, bool)]) {
        for (id, has_password) in other_admins {
            make_admin(&scene.conn, *id);
            if !has_password {
                clear_password(&scene.conn, *id);
            }
        }
    }

    #[test]
    fn other_admins_counts_the_other_admins_and_those_who_can_sign_in_with_a_password() {
        let scene = scene();
        prepare_admins(&scene, &[(scene.carol, true), (scene.bob, false)]);
        let others = other_admins(&scene.conn, scene.alice).unwrap();
        assert_eq!((others.total, others.with_password), (2, 1));
    }

    #[test]
    fn other_admins_leaves_out_the_target_and_counts_every_admin_for_a_plain_user() {
        let scene = scene();
        prepare_admins(&scene, &[(scene.carol, true)]);
        let for_alice = other_admins(&scene.conn, scene.alice).unwrap();
        assert_eq!((for_alice.total, for_alice.with_password), (1, 1));
        let for_bob = other_admins(&scene.conn, scene.bob).unwrap();
        assert_eq!((for_bob.total, for_bob.with_password), (2, 2));
    }

    #[test]
    fn other_admins_is_zero_for_the_only_admin() {
        let scene = scene();
        let others = other_admins(&scene.conn, scene.alice).unwrap();
        assert_eq!((others.total, others.with_password), (0, 0));
    }

    #[test]
    fn other_admins_agrees_with_revoke_admin_in_every_case() {
        let cases: [&[(i64, bool)]; 5] = [
            &[],
            &[(2, false)],
            &[(2, true)],
            &[(2, false), (3, true)],
            &[(2, false), (3, false)],
        ];
        for other_admins_to_add in cases {
            let counted = {
                let scene = scene();
                prepare_admins(&scene, other_admins_to_add);
                other_admins(&scene.conn, scene.alice).unwrap()
            };
            for (forward_auth, expected) in [
                (false, counted.with_password > 0),
                (true, counted.total > 0),
            ] {
                let scene = scene();
                prepare_admins(&scene, other_admins_to_add);
                let write = write(scene.alice, scene.alice, forward_auth);
                let revoked = revoke_admin(&scene.conn, &write).unwrap();
                assert_eq!(
                    revoked, expected,
                    "{other_admins_to_add:?} forward_auth = {forward_auth}"
                );
            }
        }
    }

    #[test]
    fn disable_marks_the_time_and_ends_every_session_of_the_target() {
        let scene = scene();
        add_session(&scene.conn, "bob-1", scene.bob);
        add_session(&scene.conn, "bob-2", scene.bob);
        add_session(&scene.conn, "carol-1", scene.carol);
        let write = write(scene.alice, scene.bob, false);
        assert_eq!(disable(&scene.conn, &write, NOW).unwrap(), Some(2));
        assert_eq!(fetch(&scene.conn, scene.bob).disabled_at, Some(NOW));
        assert_eq!(sessions_of(&scene.conn, scene.bob), 0);
        assert_eq!(sessions_of(&scene.conn, scene.carol), 1);
        assert_eq!(fetch(&scene.conn, scene.carol).disabled_at, None);
    }

    #[test]
    fn disable_keeps_the_user_row_and_its_password() {
        let scene = scene();
        disable(&scene.conn, &write(scene.alice, scene.bob, false), NOW).unwrap();
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.password_hash.as_deref(), Some("hash-bob"));
        assert_eq!(user_count(&scene.conn), 3);
    }

    #[test]
    fn disable_refuses_an_admin_and_keeps_its_sessions() {
        let scene = scene();
        make_admin(&scene.conn, scene.carol);
        add_session(&scene.conn, "carol-1", scene.carol);
        let write = write(scene.alice, scene.carol, false);
        assert_eq!(disable(&scene.conn, &write, NOW).unwrap(), None);
        assert_eq!(fetch(&scene.conn, scene.carol).disabled_at, None);
        assert_eq!(sessions_of(&scene.conn, scene.carol), 1);
    }

    #[test]
    fn disable_refuses_the_actor_itself() {
        let scene = scene();
        add_session(&scene.conn, "alice-1", scene.alice);
        let write = write(scene.alice, scene.alice, false);
        assert_eq!(disable(&scene.conn, &write, NOW).unwrap(), None);
        assert_eq!(fetch(&scene.conn, scene.alice).disabled_at, None);
        assert_eq!(sessions_of(&scene.conn, scene.alice), 1);
    }

    #[test]
    fn disable_refuses_a_user_who_is_already_disabled_and_keeps_the_first_time() {
        let scene = scene();
        let write = write(scene.alice, scene.bob, false);
        assert!(disable(&scene.conn, &write, NOW).unwrap().is_some());
        assert_eq!(disable(&scene.conn, &write, NOW + 5).unwrap(), None);
        assert_eq!(fetch(&scene.conn, scene.bob).disabled_at, Some(NOW));
    }

    #[test]
    fn disable_refuses_an_actor_that_is_not_an_admin() {
        let scene = scene();
        add_session(&scene.conn, "carol-1", scene.carol);
        let write = write(scene.bob, scene.carol, false);
        assert_eq!(disable(&scene.conn, &write, NOW).unwrap(), None);
        assert_eq!(fetch(&scene.conn, scene.carol).disabled_at, None);
        assert_eq!(sessions_of(&scene.conn, scene.carol), 1);
    }

    #[test]
    fn disable_refuses_an_unknown_target() {
        let scene = scene();
        let write = write(scene.alice, scene.carol + 100, false);
        assert_eq!(disable(&scene.conn, &write, NOW).unwrap(), None);
    }

    #[test]
    fn enable_clears_the_disabled_time_once() {
        let scene = scene();
        disable_user(&scene.conn, scene.bob);
        let write = write(scene.alice, scene.bob, false);
        assert!(enable(&scene.conn, &write).unwrap());
        assert!(!enable(&scene.conn, &write).unwrap());
        let bob = fetch(&scene.conn, scene.bob);
        assert_eq!(bob.disabled_at, None);
        assert_eq!(bob.password_hash.as_deref(), Some("hash-bob"));
    }

    #[test]
    fn enable_refuses_a_user_who_is_not_disabled() {
        let scene = scene();
        assert!(!enable(&scene.conn, &write(scene.alice, scene.bob, false)).unwrap());
    }

    #[test]
    fn enable_refuses_an_actor_that_is_not_an_admin() {
        let scene = scene();
        disable_user(&scene.conn, scene.carol);
        assert!(!enable(&scene.conn, &write(scene.bob, scene.carol, false)).unwrap());
        assert_eq!(fetch(&scene.conn, scene.carol).disabled_at, Some(NOW));
    }

    #[test]
    fn list_returns_every_user_ordered_by_username_disabled_ones_included() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        insert_user(&conn, "carol", None);
        insert_user(&conn, "alice", Some("hash"));
        let bob = insert_user(&conn, "bob", Some("hash"));
        disable_user(&conn, bob);
        let listed = list(&conn).unwrap();
        let names: Vec<&str> = listed.iter().map(|user| user.username.as_str()).collect();
        assert_eq!(names, ["alice", "bob", "carol"]);
        assert_eq!(listed[1].disabled_at, Some(NOW));
    }

    #[test]
    fn list_is_empty_without_users() {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        assert!(list(&conn).unwrap().is_empty());
    }

    #[test]
    fn find_by_id_returns_every_field_or_none() {
        let scene = scene();
        give_temp_password(&scene.conn, scene.bob, Some(NOW + DAY));
        let bob = find_by_id(&scene.conn, scene.bob).unwrap().unwrap();
        assert_eq!(bob.username, "bob");
        assert_eq!(bob.password_hash.as_deref(), Some("temp-hash"));
        assert!(bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, Some(NOW + DAY));
        assert_eq!(bob, find_by_username(&scene.conn, "bob").unwrap().unwrap());
        assert_eq!(find_by_id(&scene.conn, scene.carol + 100).unwrap(), None);
    }
}
