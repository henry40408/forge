use super::lists::{self, Content, List};
use super::support_tests::{count, open};

const URL: &str = "https://lists.example/a.txt";

fn content(body: &'static [u8], etag: Option<&'static str>, now: i64) -> Content<'static> {
    Content {
        body,
        etag,
        rules: 2,
        skipped: 1,
        now,
    }
}

fn only(conn: &rusqlite::Connection) -> List {
    let mut all = lists::all(conn).unwrap();
    assert_eq!(all.len(), 1);
    all.remove(0)
}

#[test]
fn an_added_list_keeps_its_body_and_counts() {
    let mut conn = open();
    let id = lists::add(
        &mut conn,
        "Ads",
        URL,
        &content(b"a.example", Some("v1"), 100),
    )
    .unwrap();
    let expected = List {
        id,
        name: "Ads".to_owned(),
        url: URL.to_owned(),
        etag: Some("v1".to_owned()),
        fetched_at: 100,
        attempted_at: 100,
        failed: false,
        rules: 2,
        skipped: 1,
    };
    assert_eq!(only(&conn), expected);
    assert_eq!(lists::body(&conn, id).unwrap().unwrap(), b"a.example");
    assert_eq!(lists::body(&conn, id + 1).unwrap(), None);
}

#[test]
fn a_url_can_be_added_once() {
    let mut conn = open();
    lists::add(&mut conn, "Ads", URL, &content(b"a", None, 1)).unwrap();
    assert!(lists::add(&mut conn, "Other", URL, &content(b"b", None, 2)).is_err());
    assert_eq!(count(&conn, "list_bodies"), 1);
}

#[test]
fn a_failure_keeps_the_body_and_the_time_of_the_last_success() {
    let mut conn = open();
    let id = lists::add(&mut conn, "Ads", URL, &content(b"old", Some("v1"), 100)).unwrap();
    lists::mark_failed(&conn, id, 200).unwrap();
    let list = only(&conn);
    assert!(list.failed);
    assert_eq!((list.fetched_at, list.attempted_at), (100, 200));
    assert_eq!(list.etag.as_deref(), Some("v1"));
    assert_eq!(lists::body(&conn, id).unwrap().unwrap(), b"old");
}

#[test]
fn an_unchanged_list_counts_as_a_success() {
    let mut conn = open();
    let id = lists::add(&mut conn, "Ads", URL, &content(b"old", Some("v1"), 100)).unwrap();
    lists::mark_failed(&conn, id, 200).unwrap();
    lists::mark_unchanged(&conn, id, 300).unwrap();
    let list = only(&conn);
    assert!(!list.failed);
    assert_eq!((list.fetched_at, list.attempted_at), (300, 300));
    assert_eq!(list.etag.as_deref(), Some("v1"));
    assert_eq!(lists::body(&conn, id).unwrap().unwrap(), b"old");
}

#[test]
fn new_content_replaces_the_old_and_clears_the_failure() {
    let mut conn = open();
    let id = lists::add(&mut conn, "Ads", URL, &content(b"old", Some("v1"), 100)).unwrap();
    lists::mark_failed(&conn, id, 200).unwrap();
    assert!(lists::store_content(&mut conn, id, &content(b"new", None, 300)).unwrap());
    let list = only(&conn);
    assert!(!list.failed);
    assert_eq!((list.fetched_at, list.attempted_at), (300, 300));
    assert_eq!(list.etag, None);
    assert_eq!(lists::body(&conn, id).unwrap().unwrap(), b"new");
}

#[test]
fn a_deleted_list_is_gone_with_its_body_and_cannot_get_content() {
    let mut conn = open();
    let id = lists::add(&mut conn, "Ads", URL, &content(b"old", None, 1)).unwrap();
    assert_eq!(lists::delete(&conn, id).unwrap().as_deref(), Some("Ads"));
    assert_eq!(lists::delete(&conn, id).unwrap(), None);
    assert!(!lists::store_content(&mut conn, id, &content(b"new", None, 2)).unwrap());
    assert_eq!(count(&conn, "lists"), 0);
    assert_eq!(count(&conn, "list_bodies"), 0);
    let next = lists::add(&mut conn, "Ads", URL, &content(b"old", None, 3)).unwrap();
    assert!(next > id);
}

#[test]
fn a_delete_that_cannot_commit_is_an_error() {
    let mut conn = open();
    let id = lists::add(&mut conn, "Ads", URL, &content(b"old", None, 1)).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE holds (list_id INTEGER REFERENCES lists(id) DEFERRABLE INITIALLY DEFERRED);
         INSERT INTO holds VALUES ({id});"
    ))
    .unwrap();
    assert!(lists::delete(&conn, id).is_err());
    assert_eq!(count(&conn, "lists"), 1);
}
