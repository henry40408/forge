use super::devices::{self, Added, MAX_PER_USER, Renamed};
use super::support_tests::{add_device, add_user, disable, open, try_add_device};

#[test]
fn an_added_device_is_listed_and_found_with_all_its_fields() {
    let mut conn = open();
    let user = add_user(&conn, "alice", false);
    let id = add_device(&mut conn, user, "phone");
    let device = devices::find(&conn, user, id).unwrap().unwrap();
    assert_eq!(device.id, id);
    assert_eq!(device.name, "phone");
    assert_eq!(device.token, format!("token-{user}-phone"));
    assert_eq!(device.origin, "https://dns.example");
    assert_eq!(devices::list(&conn, user).unwrap(), [device]);
}

#[test]
fn a_user_never_sees_the_devices_of_another() {
    let mut conn = open();
    let admin = add_user(&conn, "admin", true);
    let bob = add_user(&conn, "bob", false);
    let phone = add_device(&mut conn, bob, "phone");
    assert_eq!(devices::list(&conn, admin).unwrap(), []);
    assert_eq!(devices::find(&conn, admin, phone).unwrap(), None);
    assert!(!devices::delete(&conn, admin, phone).unwrap());
    assert!(devices::find(&conn, bob, phone).unwrap().is_some());
}

#[test]
fn a_name_is_unique_per_user_and_compared_exactly() {
    let mut conn = open();
    let alice = add_user(&conn, "alice", false);
    let bob = add_user(&conn, "bob", false);
    add_device(&mut conn, alice, "phone");
    assert_eq!(
        try_add_device(&mut conn, alice, "phone", "other"),
        Added::NameTaken
    );
    add_device(&mut conn, alice, "Phone");
    add_device(&mut conn, bob, "phone");
    assert_eq!(devices::list(&conn, alice).unwrap().len(), 2);
}

#[test]
fn a_user_can_have_50_devices() {
    let mut conn = open();
    let alice = add_user(&conn, "alice", false);
    let bob = add_user(&conn, "bob", false);
    assert_eq!(MAX_PER_USER, 50);
    let ids: Vec<i64> = (0..50)
        .map(|number| add_device(&mut conn, alice, &format!("d{number}")))
        .collect();
    assert_eq!(
        try_add_device(&mut conn, alice, "one more", "t"),
        Added::TooMany
    );
    assert_eq!(devices::list(&conn, alice).unwrap().len(), 50);
    add_device(&mut conn, bob, "phone");
    assert!(devices::delete(&conn, alice, ids[0]).unwrap());
    add_device(&mut conn, alice, "one more");
}

#[test]
fn a_deleted_device_is_gone_and_its_id_is_never_used_again() {
    let mut conn = open();
    let user = add_user(&conn, "alice", false);
    let first = add_device(&mut conn, user, "phone");
    assert!(devices::delete(&conn, user, first).unwrap());
    assert!(!devices::delete(&conn, user, first).unwrap());
    assert_eq!(devices::find(&conn, user, first).unwrap(), None);
    assert_eq!(devices::active_tokens(&conn).unwrap(), []);
    let second = add_device(&mut conn, user, "phone");
    assert!(second > first);
}

#[test]
fn a_disabled_user_has_no_active_token_until_enabled() {
    let mut conn = open();
    let alice = add_user(&conn, "alice", false);
    let bob = add_user(&conn, "bob", false);
    let phone = add_device(&mut conn, alice, "phone");
    let laptop = add_device(&mut conn, bob, "laptop");
    let both = [
        (format!("token-{alice}-phone"), phone),
        (format!("token-{bob}-laptop"), laptop),
    ];
    let active = |conn: &rusqlite::Connection| {
        let mut tokens = devices::active_tokens(conn).unwrap();
        tokens.sort_by_key(|(_, id)| *id);
        tokens
    };
    assert_eq!(active(&conn), both);
    disable(&conn, bob, Some(1));
    assert_eq!(active(&conn), both[..1]);
    assert_eq!(devices::list(&conn, bob).unwrap().len(), 1);
    disable(&conn, bob, None);
    assert_eq!(active(&conn), both);
}

#[test]
fn a_rename_follows_the_rules_for_new_names_and_changes_nothing_else() {
    let mut conn = open();
    let alice = add_user(&conn, "alice", false);
    let bob = add_user(&conn, "bob", false);
    let phone = add_device(&mut conn, alice, "phone");
    add_device(&mut conn, alice, "tablet");
    add_device(&mut conn, bob, "laptop");
    let before = devices::find(&conn, alice, phone).unwrap().unwrap();
    let mut rename = |user, name| devices::rename(&mut conn, user, phone, name).unwrap();
    assert_eq!(rename(alice, "tablet"), Renamed::NameTaken);
    assert_eq!(rename(bob, "stolen"), Renamed::Missing);
    assert_eq!(rename(alice, "phone"), Renamed::Done);
    assert_eq!(rename(alice, "laptop"), Renamed::Done);
    let after = devices::find(&conn, alice, phone).unwrap().unwrap();
    assert_eq!(after.name, "laptop");
    assert_eq!((after.token, after.origin), (before.token, before.origin));
}
