use super::support_tests::*;
use rusqlite::Connection;

fn names(conn: &Connection, kind: &str) -> Vec<String> {
    conn.prepare("SELECT name FROM sqlite_schema WHERE type = ?1 ORDER BY name")
        .unwrap()
        .query_map([kind], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn the_database_version_is_the_number_of_migrations() {
    let version: i64 = open()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 4);
}

#[test]
fn every_table_and_index_exists() {
    let conn = open();
    let tables = names(&conn, "table");
    for table in [
        "users",
        "sessions",
        "settings",
        "projects",
        "channels",
        "checks",
        "check_channels",
        "reports",
        "deliveries",
        "deleted_checks",
    ] {
        assert!(tables.iter().any(|name| name == table), "{table}");
    }
    let indexes = names(&conn, "index");
    for index in [
        "checks_by_deadline",
        "check_channels_by_channel",
        "reports_by_check",
        "deliveries_by_channel",
        "deliveries_by_check",
    ] {
        assert!(indexes.iter().any(|name| name == index), "{index}");
    }
}

#[test]
fn deleting_a_user_deletes_their_projects_checks_and_channels() {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    add_check(&mut home.conn, home.project, "backup");
    home.conn
        .execute("DELETE FROM users WHERE id = ?1", [home.user])
        .unwrap();
    for table in ["projects", "checks", "channels", "check_channels"] {
        assert_eq!(count(&home.conn, table), 0, "{table}");
    }
}
