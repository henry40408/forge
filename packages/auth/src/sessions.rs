use crate::users::{USER_COLUMNS, User};
use rusqlite::{Connection, OptionalExtension, params};

pub const IDLE_SECONDS: i64 = 7 * 24 * 60 * 60;
pub const ABSOLUTE_SECONDS: i64 = 30 * 24 * 60 * 60;
const TOUCH_INTERVAL_SECONDS: i64 = 60 * 60;

struct Session {
    user: User,
    created_at: i64,
    last_seen_at: i64,
}

pub struct NewSession<'a> {
    pub user_id: i64,
    pub verified_hash: &'a str,
    pub device: &'a str,
    pub now: i64,
}

pub struct Keep<'a> {
    pub user_id: i64,
    pub token: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSession {
    pub public_id: String,
    pub device: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub current: bool,
}

pub fn create(conn: &Connection, new: &NewSession) -> rusqlite::Result<Option<String>> {
    delete_expired(conn, new.now)?;
    let token = new_token();
    let inserted = conn.execute(
        "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at, device)
         SELECT ?1, ?2, id, ?3, ?3, ?4 FROM users WHERE id = ?5 AND password_hash = ?6 AND disabled_at IS NULL",
        params![
            token,
            new_public_id(),
            new.now,
            new.device,
            new.user_id,
            new.verified_hash
        ],
    )?;
    Ok((inserted == 1).then_some(token))
}

pub fn list(
    conn: &Connection,
    user_id: i64,
    current_token: &str,
    now: i64,
) -> rusqlite::Result<Vec<DeviceSession>> {
    let mut statement = conn.prepare(
        "SELECT public_id, device, created_at, last_seen_at, token = ?2
         FROM sessions WHERE user_id = ?1
         ORDER BY token = ?2 DESC, last_seen_at DESC, created_at DESC, public_id",
    )?;
    let sessions = statement
        .query_map(params![user_id, current_token], |row| {
            Ok(DeviceSession {
                public_id: row.get(0)?,
                device: row.get(1)?,
                created_at: row.get(2)?,
                last_seen_at: row.get(3)?,
                current: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(sessions
        .into_iter()
        .filter(|session| !is_expired(session.created_at, session.last_seen_at, now))
        .collect())
}

pub fn end_one(
    conn: &Connection,
    keep: &Keep,
    public_id: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    delete_expired(conn, now)?;
    let deleted = conn.execute(
        "DELETE FROM sessions WHERE public_id = ?1 AND user_id = ?2 AND token <> ?3",
        params![public_id, keep.user_id, keep.token],
    )?;
    Ok(deleted == 1)
}

pub fn end_others(conn: &Connection, keep: &Keep, now: i64) -> rusqlite::Result<usize> {
    delete_expired(conn, now)?;
    conn.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token <> ?2",
        params![keep.user_id, keep.token],
    )
}

pub fn rotate(conn: &Connection, old_token: &str) -> rusqlite::Result<Option<String>> {
    let token = new_token();
    let updated = conn.execute(
        "UPDATE sessions SET token = ?1 WHERE token = ?2",
        params![token, old_token],
    )?;
    Ok((updated == 1).then_some(token))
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

pub fn end_all(conn: &Connection, user_id: i64) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM sessions WHERE user_id = ?1", [user_id])
}

pub fn delete(conn: &Connection, token: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sessions WHERE token = ?1", [token])?;
    Ok(())
}

fn new_token() -> String {
    random_hex::<32>()
}

fn new_public_id() -> String {
    random_hex::<16>()
}

fn random_hex<const BYTES: usize>() -> String {
    let mut bytes = [0u8; BYTES];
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
        &format!(
            "SELECT {USER_COLUMNS}, sessions.created_at, sessions.last_seen_at
             FROM sessions JOIN users ON users.id = sessions.user_id
             WHERE sessions.token = ?1 AND users.disabled_at IS NULL"
        ),
        [token],
        |row| {
            Ok(Session {
                user: User::from_row(row)?,
                created_at: row.get(7)?,
                last_seen_at: row.get(8)?,
            })
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MIGRATIONS;
    use crate::users::{create_first_with_password, find_by_username, find_or_create_passwordless};
    use db_migrate::open_in_memory;

    const DAY: i64 = 24 * 60 * 60;
    const START: i64 = 1_000_000;
    const HASH: &str = "hash";

    fn setup() -> (Connection, i64) {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", HASH).unwrap();
        let user_id = find_by_username(&conn, "alice").unwrap().unwrap().id;
        (conn, user_id)
    }

    fn add_user(conn: &Connection, username: &str) -> i64 {
        conn.execute(
            "INSERT INTO users (username, password_hash) VALUES (?1, ?2)",
            params![username, format!("hash-of-{username}")],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn session_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap()
    }

    fn start_on(conn: &Connection, user_id: i64, device: &str, now: i64) -> String {
        let stored_hash: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                [user_id],
                |row| row.get(0),
            )
            .unwrap();
        let new = NewSession {
            user_id,
            verified_hash: &stored_hash,
            device,
            now,
        };
        create(conn, &new).unwrap().expect("session was refused")
    }

    fn start(conn: &Connection, user_id: i64, now: i64) -> String {
        start_on(conn, user_id, "", now)
    }

    fn start_for(conn: &Connection, username: &str, now: i64) -> (i64, String) {
        let user_id = add_user(conn, username);
        (user_id, start(conn, user_id, now))
    }

    fn public_id_of(conn: &Connection, token: &str) -> String {
        conn.query_row(
            "SELECT public_id FROM sessions WHERE token = ?1",
            [token],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn set_times(conn: &Connection, token: &str, created_at: i64, last_seen_at: i64) {
        conn.execute(
            "UPDATE sessions SET created_at = ?2, last_seen_at = ?3 WHERE token = ?1",
            params![token, created_at, last_seen_at],
        )
        .unwrap();
    }

    fn is_lower_hex(text: &str, length: usize) -> bool {
        text.len() == length
            && text
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }

    fn devices(conn: &Connection, user_id: i64, current: &str, now: i64) -> Vec<DeviceSession> {
        list(conn, user_id, current, now).unwrap()
    }

    fn public_ids(devices: &[DeviceSession]) -> Vec<&str> {
        devices
            .iter()
            .map(|device| device.public_id.as_str())
            .collect()
    }

    fn ends_one(conn: &Connection, keep: &Keep, public_id: &str, now: i64) -> bool {
        end_one(conn, keep, public_id, now).unwrap()
    }

    #[test]
    fn token_is_64_hex_chars_and_unique() {
        let (conn, user_id) = setup();
        let first = start(&conn, user_id, START);
        let second = start(&conn, user_id, START);
        assert!(is_lower_hex(&first, 64));
        assert_ne!(first, second);
    }

    #[test]
    fn create_stores_the_user_the_device_and_the_times() {
        let (conn, user_id) = setup();
        let token = start_on(&conn, user_id, "Chrome · macOS", START);
        let row: (i64, String, i64, i64) = conn
            .query_row(
                "SELECT user_id, device, created_at, last_seen_at FROM sessions WHERE token = ?1",
                [&token],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, (user_id, "Chrome · macOS".to_owned(), START, START));
    }

    #[test]
    fn public_id_is_32_lowercase_hex_chars_and_distinct_from_every_other_value() {
        let (conn, user_id) = setup();
        let tokens: Vec<String> = (0..20).map(|_| start(&conn, user_id, START)).collect();
        let mut public_ids: Vec<String> = tokens
            .iter()
            .map(|token| public_id_of(&conn, token))
            .collect();
        for (public_id, token) in public_ids.iter().zip(&tokens) {
            assert!(is_lower_hex(public_id, 32), "{public_id}");
            assert_ne!(public_id, token);
            assert!(!token.contains(public_id.as_str()));
        }
        public_ids.sort();
        public_ids.dedup();
        assert_eq!(public_ids.len(), tokens.len());
    }

    #[test]
    fn create_refuses_a_hash_that_is_not_the_stored_one() {
        let (conn, user_id) = setup();
        let new = NewSession {
            user_id,
            verified_hash: "stale-hash",
            device: "Chrome · macOS",
            now: START,
        };
        assert_eq!(create(&conn, &new).unwrap(), None);
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn create_refuses_the_hash_of_another_user() {
        let (conn, user_id) = setup();
        add_user(&conn, "bob");
        let new = NewSession {
            user_id,
            verified_hash: "hash-of-bob",
            device: "",
            now: START,
        };
        assert_eq!(create(&conn, &new).unwrap(), None);
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn create_refuses_a_passwordless_user() {
        let (conn, _) = setup();
        let (bob, _) = find_or_create_passwordless(&conn, "bob").unwrap().unwrap();
        for verified_hash in [HASH, ""] {
            let new = NewSession {
                user_id: bob.id,
                verified_hash,
                device: "",
                now: START,
            };
            assert_eq!(create(&conn, &new).unwrap(), None, "{verified_hash:?}");
        }
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn create_refuses_an_unknown_user() {
        let (conn, user_id) = setup();
        let new = NewSession {
            user_id: user_id + 100,
            verified_hash: HASH,
            device: "",
            now: START,
        };
        assert_eq!(create(&conn, &new).unwrap(), None);
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn find_user_right_after_create_returns_user() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
        delete(&conn, &token).unwrap();
        assert_eq!(find_user(&conn, &token, START).unwrap(), None);
    }

    #[test]
    fn create_deletes_other_expired_sessions() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
        start(&conn, user_id, START + ABSOLUTE_SECONDS);
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn deleting_user_cascades_to_sessions() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
        find_user(&conn, &token, START + TOUCH_INTERVAL_SECONDS - 1).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START);
    }

    #[test]
    fn lookup_at_touch_interval_updates_last_seen_at() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
        find_user(&conn, &token, START + TOUCH_INTERVAL_SECONDS).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START + TOUCH_INTERVAL_SECONDS);
    }

    #[test]
    fn untouched_activity_never_extends_idle_beyond_idle_seconds() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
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
        let token = start(&conn, user_id, START);
        find_user(&conn, &token, START - 10).unwrap();
        assert_eq!(last_seen_at(&conn, &token), START - 10);
    }

    #[test]
    fn delete_expired_uses_same_idle_boundary() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
        let boundary = START + IDLE_SECONDS;
        delete_expired(&conn, boundary - 1).unwrap();
        assert_eq!(session_count(&conn), 1);
        delete_expired(&conn, boundary).unwrap();
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn list_returns_the_sessions_of_the_user_with_their_fields() {
        let (conn, user_id) = setup();
        let token = start_on(&conn, user_id, "Chrome · macOS", START);
        let listed = devices(&conn, user_id, &token, START + 10);
        let expected = DeviceSession {
            public_id: public_id_of(&conn, &token),
            device: "Chrome · macOS".to_owned(),
            created_at: START,
            last_seen_at: START,
            current: true,
        };
        assert_eq!(listed, vec![expected]);
    }

    #[test]
    fn list_marks_only_the_session_of_the_current_token() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
        let second = start(&conn, user_id, START + 10);
        start(&conn, user_id, START + 20);
        let listed = devices(&conn, user_id, &second, START + 30);
        let current: Vec<&str> = listed
            .iter()
            .filter(|device| device.current)
            .map(|device| device.public_id.as_str())
            .collect();
        assert_eq!(listed.len(), 3);
        assert_eq!(current, vec![public_id_of(&conn, &second)]);
    }

    #[test]
    fn list_marks_nothing_for_a_token_that_is_not_a_session() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
        let listed = devices(&conn, user_id, "missing", START);
        assert_eq!(listed.len(), 1);
        assert!(listed.iter().all(|device| !device.current));
    }

    #[test]
    fn list_is_empty_without_sessions() {
        let (conn, user_id) = setup();
        assert!(devices(&conn, user_id, "missing", START).is_empty());
    }

    #[test]
    fn list_puts_the_current_session_first_then_the_most_recently_used() {
        let (conn, user_id) = setup();
        let oldest = start(&conn, user_id, START);
        let middle = start(&conn, user_id, START + 10);
        let newest = start(&conn, user_id, START + 20);
        let listed = devices(&conn, user_id, &oldest, START + 30);
        let expected: Vec<String> = [&oldest, &newest, &middle]
            .iter()
            .map(|token| public_id_of(&conn, token))
            .collect();
        assert_eq!(public_ids(&listed), expected);
    }

    #[test]
    fn list_orders_equal_use_by_login_time_then_public_id() {
        let (conn, user_id) = setup();
        let earlier = start(&conn, user_id, START);
        let later = start(&conn, user_id, START + 5);
        let first_tie = start(&conn, user_id, START);
        let second_tie = start(&conn, user_id, START);
        for (token, created_at) in [
            (&earlier, START),
            (&later, START + 5),
            (&first_tie, START),
            (&second_tie, START),
        ] {
            set_times(&conn, token, created_at, START + 100);
        }
        let listed = devices(&conn, user_id, "missing", START + 200);
        let mut ties = vec![
            public_id_of(&conn, &first_tie),
            public_id_of(&conn, &second_tie),
            public_id_of(&conn, &earlier),
        ];
        ties.sort();
        let mut expected = vec![public_id_of(&conn, &later)];
        expected.extend(ties);
        assert_eq!(public_ids(&listed), expected);
    }

    #[test]
    fn list_drops_a_session_exactly_at_the_idle_boundary() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
        let boundary = START + IDLE_SECONDS;
        assert_eq!(devices(&conn, user_id, &token, boundary - 1).len(), 1);
        assert!(devices(&conn, user_id, &token, boundary).is_empty());
    }

    #[test]
    fn list_drops_a_session_exactly_at_the_absolute_boundary() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
        let boundary = START + ABSOLUTE_SECONDS;
        set_times(&conn, &token, START, boundary - 10);
        assert_eq!(devices(&conn, user_id, &token, boundary - 1).len(), 1);
        assert!(devices(&conn, user_id, &token, boundary).is_empty());
    }

    #[test]
    fn list_keeps_a_current_session_that_is_used_but_hides_an_expired_one() {
        let (conn, user_id) = setup();
        start(&conn, user_id, START);
        let current = start(&conn, user_id, START + 3 * DAY);
        let listed = devices(&conn, user_id, &current, START + IDLE_SECONDS);
        assert_eq!(public_ids(&listed), vec![public_id_of(&conn, &current)]);
    }

    #[test]
    fn list_never_returns_the_sessions_of_another_user() {
        let (conn, user_id) = setup();
        let mine = start(&conn, user_id, START);
        let (bob, bobs) = start_for(&conn, "bob", START);
        start_on(&conn, bob, "Firefox · Linux", START + 5);
        let listed = devices(&conn, user_id, &mine, START + 10);
        assert_eq!(public_ids(&listed), vec![public_id_of(&conn, &mine)]);
        let with_bobs_token = devices(&conn, user_id, &bobs, START + 10);
        assert_eq!(with_bobs_token.len(), 1);
        assert!(!with_bobs_token[0].current);
        assert_eq!(devices(&conn, bob, &bobs, START + 10).len(), 2);
    }

    #[test]
    fn end_one_removes_another_session_of_the_user_once() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let other = start(&conn, user_id, START + 1);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let target = public_id_of(&conn, &other);
        assert!(ends_one(&conn, &keep, &target, START + 2));
        assert_eq!(find_user(&conn, &other, START + 2).unwrap(), None);
        assert!(find_user(&conn, &current, START + 2).unwrap().is_some());
        assert!(!ends_one(&conn, &keep, &target, START + 2));
    }

    #[test]
    fn end_one_refuses_a_session_of_another_user() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let (_, bobs) = start_for(&conn, "bob", START);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let target = public_id_of(&conn, &bobs);
        assert!(!ends_one(&conn, &keep, &target, START + 1));
        assert_eq!(session_count(&conn), 2);
        assert!(find_user(&conn, &bobs, START + 1).unwrap().is_some());
    }

    #[test]
    fn end_one_refuses_the_current_session() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let target = public_id_of(&conn, &current);
        assert!(!ends_one(&conn, &keep, &target, START + 1));
        assert!(find_user(&conn, &current, START + 1).unwrap().is_some());
    }

    #[test]
    fn end_one_refuses_ids_that_match_no_session() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let missing = "0".repeat(32);
        for target in [missing.as_str(), "", "abc", "%", "' OR '1'='1"] {
            assert!(!ends_one(&conn, &keep, target, START + 1), "{target:?}");
        }
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn end_one_refuses_an_expired_session_of_the_user_and_removes_it() {
        let (conn, user_id) = setup();
        let stale = start(&conn, user_id, START);
        let current = start(&conn, user_id, START + 2 * DAY);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let target = public_id_of(&conn, &stale);
        assert!(!ends_one(&conn, &keep, &target, START + IDLE_SECONDS));
        assert_eq!(session_count(&conn), 1);
        assert!(
            find_user(&conn, &current, START + IDLE_SECONDS)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn end_one_still_ends_a_session_one_second_before_it_expires() {
        let (conn, user_id) = setup();
        let stale = start(&conn, user_id, START);
        let current = start(&conn, user_id, START + 2 * DAY);
        let keep = Keep {
            user_id,
            token: &current,
        };
        let target = public_id_of(&conn, &stale);
        assert!(ends_one(&conn, &keep, &target, START + IDLE_SECONDS - 1));
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn end_others_keeps_only_the_current_session_of_the_user() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let first = start(&conn, user_id, START + 1);
        let second = start(&conn, user_id, START + 2);
        let (_, bobs) = start_for(&conn, "bob", START);
        let keep = Keep {
            user_id,
            token: &current,
        };
        assert_eq!(end_others(&conn, &keep, START + 3).unwrap(), 2);
        assert_eq!(find_user(&conn, &first, START + 3).unwrap(), None);
        assert_eq!(find_user(&conn, &second, START + 3).unwrap(), None);
        assert!(find_user(&conn, &current, START + 3).unwrap().is_some());
        assert!(find_user(&conn, &bobs, START + 3).unwrap().is_some());
    }

    #[test]
    fn end_others_returns_zero_when_the_current_session_is_alone() {
        let (conn, user_id) = setup();
        let current = start(&conn, user_id, START);
        let keep = Keep {
            user_id,
            token: &current,
        };
        assert_eq!(end_others(&conn, &keep, START + 1).unwrap(), 0);
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn end_others_counts_only_live_sessions_and_removes_the_expired_ones() {
        let (conn, user_id) = setup();
        let stale = start(&conn, user_id, START);
        let live = start(&conn, user_id, START + 2 * DAY);
        let current = start(&conn, user_id, START + 3 * DAY);
        let keep = Keep {
            user_id,
            token: &current,
        };
        assert_eq!(end_others(&conn, &keep, START + IDLE_SECONDS).unwrap(), 1);
        assert_eq!(session_count(&conn), 1);
        assert_eq!(find_user(&conn, &stale, START).unwrap(), None);
        assert_eq!(find_user(&conn, &live, START).unwrap(), None);
    }

    #[test]
    fn rotate_replaces_only_the_token() {
        let (conn, user_id) = setup();
        let old = start_on(&conn, user_id, "Chrome · macOS", START);
        set_times(&conn, &old, START, START + 500);
        let before = devices(&conn, user_id, &old, START + 600);
        let new = rotate(&conn, &old).unwrap().expect("session was missing");
        assert!(is_lower_hex(&new, 64));
        assert_ne!(new, old);
        let after = devices(&conn, user_id, &new, START + 600);
        assert_eq!(after, before);
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn rotate_makes_the_old_token_useless_and_the_new_one_work() {
        let (conn, user_id) = setup();
        let old = start(&conn, user_id, START);
        let new = rotate(&conn, &old).unwrap().unwrap();
        assert_eq!(find_user(&conn, &old, START).unwrap(), None);
        let user = find_user(&conn, &new, START).unwrap().unwrap();
        assert_eq!(user.id, user_id);
    }

    #[test]
    fn rotate_gives_a_different_token_each_time() {
        let (conn, user_id) = setup();
        let first = rotate(&conn, &start(&conn, user_id, START))
            .unwrap()
            .unwrap();
        let second = rotate(&conn, &first).unwrap().unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn rotate_of_a_missing_token_returns_none_and_changes_nothing() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
        assert_eq!(rotate(&conn, "missing").unwrap(), None);
        assert!(find_user(&conn, &token, START).unwrap().is_some());
        assert_eq!(session_count(&conn), 1);
    }

    fn disable(conn: &Connection, user_id: i64) {
        conn.execute(
            "UPDATE users SET disabled_at = ?2 WHERE id = ?1",
            params![user_id, START],
        )
        .unwrap();
    }

    #[test]
    fn create_refuses_a_disabled_user_even_with_the_stored_hash() {
        let (conn, _) = setup();
        let bob = add_user(&conn, "bob");
        disable(&conn, bob);
        let new = NewSession {
            user_id: bob,
            verified_hash: "hash-of-bob",
            device: "",
            now: START,
        };
        assert_eq!(create(&conn, &new).unwrap(), None);
        assert_eq!(session_count(&conn), 0);
    }

    #[test]
    fn find_user_treats_the_leftover_session_of_a_disabled_user_as_signed_out() {
        let (conn, _) = setup();
        let (bob, token) = start_for(&conn, "bob", START);
        assert!(find_user(&conn, &token, START).unwrap().is_some());
        disable(&conn, bob);
        assert_eq!(find_user(&conn, &token, START).unwrap(), None);
    }

    #[test]
    fn find_user_returns_the_role_and_the_forced_change_of_the_user() {
        let (conn, user_id) = setup();
        let token = start(&conn, user_id, START);
        conn.execute(
            "UPDATE users SET must_change_password = 1, temp_password_expires_at = 99 WHERE id = ?1",
            [user_id],
        )
        .unwrap();
        let user = find_user(&conn, &token, START).unwrap().unwrap();
        assert!(user.is_admin);
        assert!(user.must_change_password);
        assert_eq!(user.temp_password_expires_at, Some(99));
        assert_eq!(user.disabled_at, None);
    }

    #[test]
    fn find_user_returns_a_plain_user_as_not_an_admin() {
        let (conn, _) = setup();
        let (_, token) = start_for(&conn, "bob", START);
        let user = find_user(&conn, &token, START).unwrap().unwrap();
        assert!(!user.is_admin);
        assert!(!user.must_change_password);
        assert_eq!(user.temp_password_expires_at, None);
    }

    #[test]
    fn end_all_ends_every_session_of_the_user_and_only_those() {
        let (conn, alice) = setup();
        let alices: Vec<String> = (0..3).map(|_| start(&conn, alice, START)).collect();
        let (_, bobs) = start_for(&conn, "bob", START);
        let (_, carols) = start_for(&conn, "carol", START);
        assert_eq!(end_all(&conn, alice).unwrap(), 3);
        for token in &alices {
            assert_eq!(find_user(&conn, token, START).unwrap(), None);
        }
        assert!(find_user(&conn, &bobs, START).unwrap().is_some());
        assert!(find_user(&conn, &carols, START).unwrap().is_some());
        assert_eq!(session_count(&conn), 2);
    }

    #[test]
    fn end_all_of_a_user_without_sessions_ends_none() {
        let (conn, alice) = setup();
        let (_, bobs) = start_for(&conn, "bob", START);
        assert_eq!(end_all(&conn, alice).unwrap(), 0);
        assert!(find_user(&conn, &bobs, START).unwrap().is_some());
    }

    #[test]
    fn end_all_of_an_unknown_user_ends_none() {
        let (conn, alice) = setup();
        let token = start(&conn, alice, START);
        assert_eq!(end_all(&conn, alice + 100).unwrap(), 0);
        assert!(find_user(&conn, &token, START).unwrap().is_some());
    }
}
