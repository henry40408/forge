use super::domains::{self, MAX_DOMAINS};
use super::support_tests::{count, name, open};
use crate::lists::parse::Action;

fn stored(conn: &rusqlite::Connection) -> Vec<(String, Action)> {
    let mut rules: Vec<(String, Action)> = domains::all(conn)
        .unwrap()
        .into_iter()
        .map(|(domain, action)| (domain.to_string(), action))
        .collect();
    rules.sort_by(|a, b| a.0.cmp(&b.0));
    rules
}

fn fill(conn: &rusqlite::Connection, amount: i64) {
    conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) INSERT INTO domain_rules SELECT 'd' || i || '.example', 'block' FROM n",
        [amount],
    )
    .unwrap();
}

#[test]
fn a_domain_keeps_one_action() {
    let mut conn = open();
    assert!(domains::set(&mut conn, &name("a.example"), Action::Block).unwrap());
    assert!(domains::set(&mut conn, &name("b_c.example"), Action::Allow).unwrap());
    assert!(domains::set(&mut conn, &name("a.example"), Action::Allow).unwrap());
    assert_eq!(
        stored(&conn),
        [
            ("a.example".to_owned(), Action::Allow),
            ("b_c.example".to_owned(), Action::Allow)
        ]
    );
}

#[test]
fn deleting_tells_whether_the_domain_was_there() {
    let mut conn = open();
    domains::set(&mut conn, &name("a.example"), Action::Block).unwrap();
    assert!(domains::delete(&conn, &name("a.example")).unwrap());
    assert!(!domains::delete(&conn, &name("a.example")).unwrap());
    assert_eq!(stored(&conn), []);
}

#[test]
fn a_new_domain_is_refused_at_10000_but_a_known_one_still_changes() {
    let mut conn = open();
    assert_eq!(MAX_DOMAINS, 10_000);
    fill(&conn, 9_999);
    assert!(domains::set(&mut conn, &name("last.example"), Action::Block).unwrap());
    assert!(!domains::set(&mut conn, &name("over.example"), Action::Block).unwrap());
    assert_eq!(count(&conn, "domain_rules"), 10_000);
    assert!(domains::set(&mut conn, &name("d1.example"), Action::Allow).unwrap());
    let changed = domains::all(&conn)
        .unwrap()
        .contains(&(name("d1.example"), Action::Allow));
    assert!(changed);
}
