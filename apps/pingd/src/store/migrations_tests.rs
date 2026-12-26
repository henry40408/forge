use super::reports::{self, LogState, Report};
use super::settings::{self, NtfyLogin};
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
    assert_eq!(version, 6);
}

fn upgraded_from_v0_5_0() -> Connection {
    let conn = db_migrate::open_in_memory(&crate::MIGRATIONS[..4]).unwrap();
    conn.execute_batch(
        "UPDATE settings SET ntfy_url = 'https://ntfy.example', ntfy_token = 'tk_old'",
    )
    .unwrap();
    conn.execute_batch(crate::MIGRATIONS[4]).unwrap();
    conn
}

#[test]
fn an_upgrade_keeps_the_ntfy_address_and_token() {
    let saved = settings::load(&upgraded_from_v0_5_0()).unwrap();
    assert_eq!(saved.ntfy_url.as_deref(), Some("https://ntfy.example"));
    assert_eq!(saved.ntfy_login, NtfyLogin::Token("tk_old".to_owned()));
}

#[test]
fn half_a_sign_in_or_two_sign_ins_cannot_be_stored() {
    let conn = upgraded_from_v0_5_0();
    for columns in [
        "ntfy_token = NULL, ntfy_user = 'u'",
        "ntfy_token = NULL, ntfy_password = 'p'",
        "ntfy_user = 'u', ntfy_password = 'p'",
    ] {
        let sql = format!("UPDATE settings SET {columns}");
        assert!(conn.execute_batch(&sql).is_err(), "{columns}");
    }
}

#[test]
fn an_upgrade_keeps_old_reports_without_an_exit_code() {
    for version in [4, 5] {
        let mut conn = db_migrate::open_in_memory(&crate::MIGRATIONS[..version]).unwrap();
        conn.execute_batch(
            "INSERT INTO reports (check_id, at, failed, took, log, log_state)
             VALUES (1, 100, 1, 30, X'6c6f67', 2)",
        )
        .unwrap();
        db_migrate::migrate(&mut conn, crate::MIGRATIONS).unwrap();
        let kept = Report {
            id: 1,
            at: 100,
            failed: true,
            exit_code: None,
            took: Some(30),
            log: b"log".to_vec(),
            log_state: LogState::CutOff,
        };
        let page = reports::page(&conn, 1, None).unwrap();
        assert_eq!(page.reports, [kept], "{version}");
    }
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
