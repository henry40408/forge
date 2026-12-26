use crate::{APP_NAME, MIGRATIONS};

#[test]
fn the_migrations_include_those_of_auth_in_order() {
    assert!(db_migrate::includes_in_order(MIGRATIONS, auth::MIGRATIONS));
}

#[test]
fn the_migrations_apply_to_an_empty_database() {
    let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
}

#[test]
fn the_app_is_named_pingd() {
    assert_eq!(APP_NAME, "pingd");
}
