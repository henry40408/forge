use crate::{APP_NAME, MIGRATIONS};

#[test]
fn the_migrations_include_those_of_auth_in_order() {
    let mut rest = MIGRATIONS.iter();
    for wanted in auth::MIGRATIONS {
        assert!(rest.any(|found| found == wanted));
    }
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
fn the_app_is_named_hushd() {
    assert_eq!(APP_NAME, "hushd");
}
