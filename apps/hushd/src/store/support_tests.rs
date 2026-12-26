use super::devices::{self, Added, NewDevice};
use crate::dns::name::Name;
use crate::dns::resolve::Source;
use crate::logs::{Entry, Outcome, Reason};
use rusqlite::{Connection, ffi, params};
use std::cell::RefCell;
use std::ffi::{CStr, c_int, c_uint, c_void};
use std::path::PathBuf;

pub const NOW: i64 = 1_800_000_000;

pub fn open() -> Connection {
    db_migrate::open_in_memory(crate::MIGRATIONS).unwrap()
}

pub fn add_user(conn: &Connection, username: &str, is_admin: bool) -> i64 {
    conn.execute(
        "INSERT INTO users (username, is_admin) VALUES (?1, ?2)",
        params![username, is_admin],
    )
    .unwrap();
    conn.last_insert_rowid()
}

pub fn disable(conn: &Connection, user: i64, disabled_at: Option<i64>) {
    conn.execute(
        "UPDATE users SET disabled_at = ?2 WHERE id = ?1",
        params![user, disabled_at],
    )
    .unwrap();
}

pub fn try_add_device(conn: &mut Connection, user_id: i64, name: &str, token: &str) -> Added {
    let new = NewDevice {
        user_id,
        name,
        token,
        origin: "https://dns.example",
        now: NOW,
    };
    devices::add(conn, &new).unwrap()
}

pub fn add_device(conn: &mut Connection, user: i64, name: &str) -> i64 {
    let token = format!("token-{user}-{name}");
    match try_add_device(conn, user, name, &token) {
        Added::Device(id) => id,
        other => panic!("{other:?}"),
    }
}

pub fn name(text: &str) -> Name {
    Name::from_text(text).unwrap()
}

pub fn from_device(id: i64, domain: &str) -> Entry {
    entry(Source::Device(id), domain)
}

pub fn from_ip(ip: &str, domain: &str) -> Entry {
    entry(Source::Unregistered(ip.parse().unwrap()), domain)
}

fn entry(source: Source, domain: &str) -> Entry {
    Entry {
        at: NOW,
        source,
        name: name(domain),
        outcome: Outcome::Allowed,
        reason: None,
    }
}

pub fn blocked(mut entry: Entry) -> Entry {
    entry.outcome = Outcome::Blocked;
    entry.reason = Some(Reason::OwnDomain(entry.name.clone()));
    entry
}

pub fn failed(mut entry: Entry) -> Entry {
    entry.outcome = Outcome::Failed;
    entry.reason = Some(Reason::NoReply);
    entry
}

pub fn at(mut entry: Entry, at: i64) -> Entry {
    entry.at = at;
    entry
}

pub fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

pub struct TempDb(PathBuf);

impl TempDb {
    pub fn new(label: &str) -> TempDb {
        let file = format!("hushd-test-{}-{label}.sqlite3", std::process::id());
        let db = TempDb(std::env::temp_dir().join(file));
        db.remove();
        db
    }

    pub fn migrated(&self) -> Connection {
        db_migrate::open(self.0.to_str().unwrap(), crate::MIGRATIONS).unwrap()
    }

    pub fn cold(&self) -> Connection {
        Connection::open(&self.0).unwrap()
    }

    fn remove(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        self.remove();
    }
}

pub fn pages_read(conn: &Connection, run: impl FnOnce(&Connection)) -> i32 {
    cache_misses(conn, true);
    run(conn);
    cache_misses(conn, false)
}

fn cache_misses(conn: &Connection, reset: bool) -> i32 {
    let (mut current, mut high) = (0, 0);
    let code = unsafe {
        ffi::sqlite3_db_status(
            conn.handle(),
            ffi::SQLITE_DBSTATUS_CACHE_MISS,
            &mut current,
            &mut high,
            c_int::from(reset),
        )
    };
    assert_eq!(code, ffi::SQLITE_OK);
    current
}

unsafe extern "C" fn record(
    _event: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _sql: *mut c_void,
) -> c_int {
    unsafe {
        let expanded = ffi::sqlite3_expanded_sql(statement.cast());
        if !expanded.is_null() {
            let seen = &*(context as *const RefCell<Vec<String>>);
            let sql = CStr::from_ptr(expanded).to_string_lossy().into_owned();
            seen.borrow_mut().push(sql);
            ffi::sqlite3_free(expanded.cast());
        }
    }
    0
}

pub fn statements(conn: &Connection, run: impl FnOnce(&Connection)) -> Vec<String> {
    let seen: RefCell<Vec<String>> = RefCell::default();
    let context = std::ptr::from_ref(&seen).cast_mut().cast();
    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), ffi::SQLITE_TRACE_STMT, Some(record), context);
    }
    run(conn);
    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    seen.into_inner()
}
