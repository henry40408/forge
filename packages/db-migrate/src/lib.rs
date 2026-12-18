use rusqlite::Connection;

pub fn open(path: &str, migrations: &[&str]) -> Result<Connection, String> {
    let conn =
        Connection::open(path).map_err(|error| format!("cannot open database {path}: {error}"))?;
    configure_file_database(&conn, path)?;
    prepare(conn, migrations)
}

pub fn open_in_memory(migrations: &[&str]) -> Result<Connection, String> {
    let conn = Connection::open_in_memory().map_err(|error| error.to_string())?;
    prepare(conn, migrations)
}

fn configure_file_database(conn: &Connection, path: &str) -> Result<(), String> {
    enable_wal(conn, path)?;
    conn.execute_batch("PRAGMA synchronous = NORMAL;")
        .map_err(|error| error.to_string())
}

fn enable_wal(conn: &Connection, path: &str) -> Result<(), String> {
    let mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if mode.eq_ignore_ascii_case("wal") {
        return Ok(());
    }
    Err(format!(
        "cannot enable WAL journal mode for {path}, got {mode}"
    ))
}

fn prepare(mut conn: Connection, migrations: &[&str]) -> Result<Connection, String> {
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY;")
        .map_err(|error| error.to_string())?;
    migrate(&mut conn, migrations)?;
    Ok(conn)
}

pub fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), String> {
    let current = current_version(conn)?;
    let latest = migrations.len() as i64;
    if current > latest {
        return Err(format!(
            "database version {current} is newer than this build ({latest})"
        ));
    }
    for (version, sql) in (1..)
        .zip(migrations)
        .filter(|(version, _)| *version > current)
    {
        apply(conn, version, sql).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn current_version(conn: &Connection) -> Result<i64, String> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|error| error.to_string())
}

fn apply(conn: &mut Connection, version: i64, sql: &str) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    transaction.execute_batch(sql)?;
    transaction.pragma_update(None, "user_version", version)?;
    transaction.commit()
}

pub fn includes_in_order(all: &[&str], required: &[&str]) -> bool {
    let mut wanted = required.iter().copied().peekable();
    for item in all {
        if wanted.peek() == Some(item) {
            wanted.next();
        }
    }
    wanted.peek().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "CREATE TABLE a (id INTEGER PRIMARY KEY);";
    const SECOND: &str = "CREATE TABLE b (id INTEGER PRIMARY KEY);";

    fn user_version(conn: &Connection) -> i64 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut statement = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn user_version_equals_migration_count() {
        let conn = open_in_memory(&[FIRST, SECOND]).unwrap();
        assert_eq!(user_version(&conn), 2);
        assert_eq!(table_names(&conn), vec!["a", "b"]);
    }

    #[test]
    fn migrate_twice_is_harmless() {
        let mut conn = open_in_memory(&[FIRST]).unwrap();
        migrate(&mut conn, &[FIRST]).unwrap();
        assert_eq!(user_version(&conn), 1);
        assert_eq!(table_names(&conn), vec!["a"]);
    }

    #[test]
    fn later_migration_is_applied_on_same_connection() {
        let mut conn = open_in_memory(&[FIRST]).unwrap();
        migrate(&mut conn, &[FIRST, SECOND]).unwrap();
        assert_eq!(user_version(&conn), 2);
        assert_eq!(table_names(&conn), vec!["a", "b"]);
    }

    #[test]
    fn migrate_rejects_database_from_newer_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA user_version = 99;").unwrap();
        assert_eq!(
            migrate(&mut conn, &[FIRST]),
            Err("database version 99 is newer than this build (1)".to_owned())
        );
    }

    struct TempDatabase {
        path: std::path::PathBuf,
    }

    impl TempDatabase {
        fn new(name: &str) -> Self {
            let file = format!("db-migrate-{}-{name}.db", std::process::id());
            Self {
                path: std::env::temp_dir().join(file),
            }
        }

        fn open(&self) -> Connection {
            open(self.path.to_str().unwrap(), &[FIRST]).unwrap()
        }
    }

    impl Drop for TempDatabase {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
            }
        }
    }

    fn pragma_integer(conn: &Connection, name: &str) -> i64 {
        conn.pragma_query_value(None, name, |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn foreign_keys_are_enabled() {
        let conn = open_in_memory(&[FIRST]).unwrap();
        assert_eq!(pragma_integer(&conn, "foreign_keys"), 1);
    }

    #[test]
    fn in_memory_database_keeps_temporary_data_in_memory() {
        let conn = open_in_memory(&[FIRST]).unwrap();
        assert_eq!(pragma_integer(&conn, "temp_store"), 2);
    }

    #[test]
    fn file_database_uses_wal() {
        let database = TempDatabase::new("wal");
        let conn = database.open();
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn file_database_synchronous_is_normal() {
        let database = TempDatabase::new("synchronous");
        let conn = database.open();
        assert_eq!(pragma_integer(&conn, "synchronous"), 1);
    }

    #[test]
    fn file_database_keeps_temporary_data_in_memory() {
        let database = TempDatabase::new("temp-store");
        let conn = database.open();
        assert_eq!(pragma_integer(&conn, "temp_store"), 2);
    }

    #[test]
    fn file_database_enforces_foreign_keys() {
        let database = TempDatabase::new("foreign-keys");
        let conn = database.open();
        assert_eq!(pragma_integer(&conn, "foreign_keys"), 1);
    }

    fn journal_mode(conn: &Connection) -> String {
        conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn existing_rollback_journal_database_switches_to_wal_and_keeps_data() {
        let database = TempDatabase::new("upgrade");
        let legacy = Connection::open(&database.path).unwrap();
        legacy.execute_batch(FIRST).unwrap();
        legacy
            .execute_batch("PRAGMA user_version = 1; INSERT INTO a (id) VALUES (7);")
            .unwrap();
        assert_eq!(journal_mode(&legacy), "delete");
        drop(legacy);
        let conn = database.open();
        assert_eq!(journal_mode(&conn), "wal");
        let id: i64 = conn
            .query_row("SELECT id FROM a", [], |row| row.get(0))
            .unwrap();
        assert_eq!(id, 7);
        drop(conn);
        let reopened = Connection::open(&database.path).unwrap();
        assert_eq!(journal_mode(&reopened), "wal");
    }

    #[test]
    fn includes_in_order_accepts_exact_match() {
        assert!(includes_in_order(&["a", "b"], &["a", "b"]));
    }

    #[test]
    fn includes_in_order_accepts_subsequence() {
        assert!(includes_in_order(&["a", "x", "b", "y"], &["a", "b"]));
    }

    #[test]
    fn includes_in_order_rejects_missing_element() {
        assert!(!includes_in_order(&["a", "c"], &["a", "b"]));
    }

    #[test]
    fn includes_in_order_rejects_wrong_order() {
        assert!(!includes_in_order(&["b", "a"], &["a", "b"]));
    }

    #[test]
    fn includes_in_order_accepts_empty_required() {
        assert!(includes_in_order(&["a"], &[]));
    }
}
