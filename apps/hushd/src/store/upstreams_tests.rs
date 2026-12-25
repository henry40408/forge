use super::support_tests::open;
use super::upstreams::{self, Added, Direction, MAX_UPSTREAMS};
use crate::dns::upstream::address::Address;
use rusqlite::Connection;

fn plain(number: u8) -> Address {
    Address::Plain(format!("192.0.2.{number}:53").parse().unwrap())
}

fn empty() -> Connection {
    let conn = open();
    conn.execute("DELETE FROM upstreams", []).unwrap();
    conn
}

fn add(conn: &mut Connection, number: u8) -> i64 {
    match upstreams::add(conn, &plain(number)).unwrap() {
        Added::Upstream(id) => id,
        other => panic!("{other:?}"),
    }
}

fn order(conn: &Connection) -> Vec<i64> {
    upstreams::all(conn)
        .unwrap()
        .iter()
        .map(|row| row.id)
        .collect()
}

#[test]
fn a_new_upstream_goes_last_and_keeps_its_address() {
    let mut conn = empty();
    let dot = Address::Dot {
        host: "dns.quad9.net".to_owned(),
        port: 853,
    };
    let first = add(&mut conn, 1);
    let Added::Upstream(second) = upstreams::add(&mut conn, &dot).unwrap() else {
        panic!("not added");
    };
    let rows = upstreams::all(&conn).unwrap();
    assert_eq!(order(&conn), [first, second]);
    assert_eq!(rows[0].address, plain(1));
    assert_eq!(rows[1].address, dot);
}

#[test]
fn the_same_address_is_refused() {
    let mut conn = empty();
    add(&mut conn, 1);
    assert_eq!(
        upstreams::add(&mut conn, &plain(1)).unwrap(),
        Added::AlreadyAdded
    );
    assert_eq!(order(&conn).len(), 1);
}

#[test]
fn there_can_be_10_upstreams() {
    let mut conn = empty();
    assert_eq!(MAX_UPSTREAMS, 10);
    for number in 1..=10 {
        add(&mut conn, number);
    }
    assert_eq!(
        upstreams::add(&mut conn, &plain(11)).unwrap(),
        Added::TooMany
    );
    assert_eq!(order(&conn).len(), 10);
}

#[test]
fn moving_swaps_two_neighbours() {
    let mut conn = empty();
    let [a, b, c] = [1, 2, 3].map(|number| add(&mut conn, number));
    assert!(upstreams::move_one(&mut conn, c, Direction::Up).unwrap());
    assert_eq!(order(&conn), [a, c, b]);
    assert!(upstreams::move_one(&mut conn, a, Direction::Down).unwrap());
    assert_eq!(order(&conn), [c, a, b]);
}

#[test]
fn a_move_past_an_end_or_of_an_unknown_id_changes_nothing() {
    let mut conn = empty();
    let [a, b] = [1, 2].map(|number| add(&mut conn, number));
    assert!(!upstreams::move_one(&mut conn, a, Direction::Up).unwrap());
    assert!(!upstreams::move_one(&mut conn, b, Direction::Down).unwrap());
    assert!(!upstreams::move_one(&mut conn, b + 100, Direction::Up).unwrap());
    assert_eq!(order(&conn), [a, b]);
}

#[test]
fn order_and_moves_survive_a_deleted_upstream() {
    let mut conn = empty();
    let [a, b, c] = [1, 2, 3].map(|number| add(&mut conn, number));
    assert!(upstreams::delete(&conn, b).unwrap());
    assert!(!upstreams::delete(&conn, b).unwrap());
    assert!(upstreams::move_one(&mut conn, c, Direction::Up).unwrap());
    assert_eq!(order(&conn), [c, a]);
    let d = add(&mut conn, 4);
    assert_eq!(order(&conn), [c, a, d]);
}
