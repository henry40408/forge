use super::support_tests::{add_device, add_user, count, open};
use super::{devices, lists, upstreams};

fn names(conn: &rusqlite::Connection, kind: &str) -> Vec<String> {
    conn.prepare(
        "SELECT name FROM sqlite_schema WHERE type = ?1 AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .unwrap()
    .query_map([kind], |row| row.get(0))
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn the_migrations_of_auth_run_in_their_order() {
    assert!(db_migrate::includes_in_order(
        crate::MIGRATIONS,
        auth::MIGRATIONS
    ));
    assert_eq!(&crate::MIGRATIONS[..3], auth::MIGRATIONS);
}

#[test]
fn the_database_version_is_the_number_of_migrations() {
    let conn = open();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 4);
}

#[test]
fn every_table_exists() {
    let tables = names(&open(), "table");
    for table in [
        "users",
        "sessions",
        "devices",
        "upstreams",
        "lists",
        "list_bodies",
        "domain_rules",
        "log_names",
        "log_reasons",
        "logs",
    ] {
        assert!(tables.iter().any(|name| name == table), "{table}");
    }
}

#[test]
fn logs_have_only_the_index_for_own_rows() {
    let conn = open();
    let columns: Vec<String> = conn
        .prepare(
            "SELECT group_concat(c.name, ',') FROM pragma_index_list('logs') i, pragma_index_info(i.name) c GROUP BY i.name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(columns, ["device_id,result,id,name_id"]);
}

#[test]
fn cloudflare_then_quad9_are_the_default_upstreams() {
    let rows = upstreams::all(&open()).unwrap();
    let addresses: Vec<String> = rows.iter().map(|row| row.address.to_string()).collect();
    assert_eq!(
        addresses,
        ["https://1.1.1.1/dns-query", "https://9.9.9.9/dns-query"]
    );
}

#[test]
fn a_new_database_has_no_lists_and_no_devices() {
    let mut conn = open();
    let user = add_user(&conn, "alice", true);
    assert_eq!(lists::all(&conn).unwrap(), []);
    assert_eq!(devices::list(&conn, user).unwrap(), []);
    assert_eq!(count(&conn, "domain_rules"), 0);
    add_device(&mut conn, user, "phone");
}

#[test]
fn deleting_a_user_deletes_their_devices() {
    let mut conn = open();
    let user = add_user(&conn, "alice", false);
    add_device(&mut conn, user, "phone");
    conn.execute("DELETE FROM users WHERE id = ?1", [user])
        .unwrap();
    assert_eq!(count(&conn, "devices"), 0);
}
