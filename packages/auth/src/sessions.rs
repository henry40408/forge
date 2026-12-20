use crate::users::User;
use rusqlite::{Connection, OptionalExtension, params};

pub const IDLE_SECONDS: i64 = 7 * 24 * 60 * 60;
pub const ABSOLUTE_SECONDS: i64 = 30 * 24 * 60 * 60;
const TOUCH_INTERVAL_SECONDS: i64 = 60 * 60;

struct Session {
    user: User,
    created_at: i64,
    last_seen_at: i64,
}

pub fn create(conn: &Connection, user_id: i64, now: i64) -> rusqlite::Result<String> {
    delete_expired(conn, now)?;
    let token = new_token();
    conn.execute(
        "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES (?1, ?2, ?3, ?3)",
        params![token, user_id, now],
    )?;
    Ok(token)
}

pub fn find_user(conn: &Connection, token: &str, now: i64) -> rusqlite::Result<Option<User>> {
    let Some(session) = find_session(conn, token)? else {
        return Ok(None);
    };
    if is_expired(session.created_at, session.last_seen_at, now) {
        delete(conn, token)?;
        return Ok(None);
    }
    if needs_touch(session.last_seen_at, now) {
        conn.execute(
            "UPDATE sessions SET last_seen_at = ?2 WHERE token = ?1",
            params![token, now],
        )?;
    }
    Ok(Some(session.user))
}

pub fn delete(conn: &Connection, token: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sessions WHERE token = ?1", [token])?;
    Ok(())
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("random source unavailable");
    to_hex(&bytes)
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn delete_expired(conn: &Connection, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE last_seen_at <= ?1 - ?2 OR created_at <= ?1 - ?3",
        params![now, IDLE_SECONDS, ABSOLUTE_SECONDS],
    )?;
    Ok(())
}

fn is_expired(created_at: i64, last_seen_at: i64, now: i64) -> bool {
    now - last_seen_at >= IDLE_SECONDS || now - created_at >= ABSOLUTE_SECONDS
}

fn needs_touch(last_seen_at: i64, now: i64) -> bool {
    !(0..TOUCH_INTERVAL_SECONDS).contains(&(now - last_seen_at))
}

fn find_session(conn: &Connection, token: &str) -> rusqlite::Result<Option<Session>> {
    conn.query_row(
        "SELECT users.id, users.username, users.password_hash, sessions.created_at, sessions.last_seen_at
         FROM sessions JOIN users ON users.id = sessions.user_id
         WHERE sessions.token = ?1",
        [token],
        |row| {
            Ok(Session {
                user: User::from_row(row)?,
                created_at: row.get(3)?,
                last_seen_at: row.get(4)?,
            })
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MIGRATIONS;
    use crate::users::find_or_create_passwordless;
    use db_migrate::open_in_memory;

    const DAY: i64 = 24 * 60 * 60;
    const START: i64 = 1_000_000;

    fn setup() -> (Connection, i64) {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        let user_id = find_or_create_passwordless(&conn, "alice").unwrap().0.id;
        (conn, user_id)
    }

    fn session_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn token_is_64_hex_chars_and_unique() {
        let (conn, user_id) = setup();
        let first = create(&conn, user_id, START).unwrap();
        let second = create(&conn, user_id, START).unwrap();
        assert_eq!(first.len(), 64);
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_ne!(first, second);
    }

    #[test]
    fn find_user_right_after_create_returns_user() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        let user = find_user(&conn, &token, START).unwrap().unwrap();
        assert_eq!(user.id, user_id);
        assert_eq!(user.username, "alice");
    }

    #[test]
    fn unknown_token_returns_none() {
        let (conn, _) = setup();
        assert_eq!(find_user(&conn, "missing", START).unwrap(), None);
    }

    #[test]
    fn idle_timeout_is_extended_by_activity() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        for step in 1..=4 {
            assert!(
                find_user(&conn, &token, START + step * 6 * DAY)
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn absolute_timeout_expires_even_when_recently_touched() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        for step in 1..=4 {
            assert!(
                find_user(&conn, &token, START + step * 6 * DAY)
                    .unwrap()
                    .is_some()
            );
        }
        assert!(
            find_user(&conn, &token, START + ABSOLUTE_SECONDS)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn idle_expiry_returns_none_and_deletes_row() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        assert!(
            find_user(&conn, &token, START + IDLE_SECONDS)
                .unwrap()
                .is_none()
        );
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn delete_removes_session() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        delete(&conn, &token).unwrap();
        assert_eq!(find_user(&conn, &token, START).unwrap(), None);
    }

    #[test]
    fn create_deletes_other_expired_sessions() {
        let (conn, user_id) = setup();
        create(&conn, user_id, START).unwrap();
        create(&conn, user_id, START + ABSOLUTE_SECONDS).unwrap();
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn deleting_user_cascades_to_sessions() {
        let (conn, user_id) = setup();
        create(&conn, user_id, START).unwrap();
        conn.execute("DELETE FROM users WHERE id = ?1", [user_id])
            .unwrap();
        assert_eq!(session_count(&conn), 0);
    }

    fn last_seen_at(conn: &Connection, token: &str) -> i64 {
        conn.query_row(
            "SELECT last_seen_at FROM sessions WHERE token = ?1",
            [token],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn lookup_within_touch_interval_keeps_last_seen_at() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        find_user(&conn, &token, START + TOUCH_INTERVAL_SECONDS - 1).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START);
    }

    #[test]
    fn lookup_at_touch_interval_updates_last_seen_at() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        find_user(&conn, &token, START + TOUCH_INTERVAL_SECONDS).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START + TOUCH_INTERVAL_SECONDS);
    }

    #[test]
    fn untouched_activity_never_extends_idle_beyond_idle_seconds() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        find_user(&conn, &token, START + TOUCH_INTERVAL_SECONDS - 1).unwrap();
        assert!(
            find_user(&conn, &token, START + IDLE_SECONDS)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn idle_expiry_boundary_is_last_seen_plus_idle() {
        let boundary = START + IDLE_SECONDS;
        assert!(!is_expired(START, START, boundary - 1));
        assert!(is_expired(START, START, boundary));
    }

    #[test]
    fn clock_moving_backwards_refreshes_last_seen_at() {
        let (conn, user_id) = setup();
        let token = create(&conn, user_id, START).unwrap();
        find_user(&conn, &token, START - 10).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START - 10);
    }

    #[test]
    fn delete_expired_uses_same_idle_boundary() {
        let (conn, user_id) = setup();
        create(&conn, user_id, START).unwrap();
        let boundary = START + IDLE_SECONDS;
        delete_expired(&conn, boundary - 1).unwrap();
        assert_eq!(session_count(&conn), 1);
        delete_expired(&conn, boundary).unwrap();
        assert_eq!(session_count(&conn), 0);
    }
}
