use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_init.sql")];

pub fn open(path: &str) -> Result<Connection, String> {
    let conn =
        Connection::open(path).map_err(|error| format!("cannot open database {path}: {error}"))?;
    prepare(conn)
}

#[cfg(test)]
pub fn open_in_memory() -> Result<Connection, String> {
    prepare(Connection::open_in_memory().map_err(|error| error.to_string())?)
}

fn prepare(mut conn: Connection) -> Result<Connection, String> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|error| error.to_string())?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<(), String> {
    let current: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if current > MIGRATIONS.len() as i64 {
        return Err(format!(
            "database version {current} is newer than this build ({})",
            MIGRATIONS.len()
        ));
    }
    for (version, sql) in (1..).zip(MIGRATIONS.iter()) {
        if version > current {
            apply(conn, version, sql).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn apply(conn: &mut Connection, version: i64, sql: &str) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    transaction.execute_batch(sql)?;
    transaction.pragma_update(None, "user_version", version)?;
    transaction.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn migrations_set_version_and_create_tables() {
        let conn = open_in_memory().unwrap();
        assert_eq!(user_version(&conn), 1);
        assert_eq!(table_names(&conn), vec!["sessions", "users"]);
    }

    #[test]
    fn migrate_twice_is_harmless() {
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(user_version(&conn), 1);
        assert_eq!(table_names(&conn), vec!["sessions", "users"]);
    }

    #[test]
    fn migrate_rejects_database_from_newer_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA user_version = 99;").unwrap();
        assert_eq!(
            migrate(&mut conn),
            Err("database version 99 is newer than this build (1)".to_owned())
        );
    }

    #[test]
    fn foreign_keys_are_enabled() {
        let conn = open_in_memory().unwrap();
        let enabled: i64 = conn
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        assert_eq!(enabled, 1);
    }
}
