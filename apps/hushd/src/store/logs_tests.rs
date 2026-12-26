use super::devices;
use super::logs::{self, Filter, Overview, PAGE, Row, StoredReason, Viewable};
use super::support_tests::*;
use crate::logs::{Entry, Outcome, Reason};
use rusqlite::Connection;
use std::sync::Arc;

const DAY: i64 = 86_400;

struct Home {
    conn: Connection,
    admin: i64,
    bob: i64,
    desk: i64,
    tablet: i64,
    bob_phone: i64,
}

impl Home {
    fn new() -> Home {
        let mut conn = open();
        let admin = add_user(&conn, "admin", true);
        let bob = add_user(&conn, "bob", false);
        let desk = add_device(&mut conn, admin, "Study Desk");
        let tablet = add_device(&mut conn, admin, "Kitchen iPad");
        let bob_phone = add_device(&mut conn, bob, "Bob Phone");
        Home {
            conn,
            admin,
            bob,
            desk,
            tablet,
            bob_phone,
        }
    }

    fn write(&mut self, entries: &[Entry]) {
        logs::insert(&mut self.conn, entries, 1_000_000).unwrap();
    }

    fn admin_view(&self) -> Viewable {
        Viewable {
            user_id: self.admin,
            is_admin: true,
        }
    }

    fn bob_view(&self) -> Viewable {
        Viewable {
            user_id: self.bob,
            is_admin: false,
        }
    }

    fn one_of_each(&mut self) {
        let entries = [
            from_device(self.desk, "desk.example"),
            from_device(self.tablet, "tablet.example"),
            from_device(self.bob_phone, "bob.example"),
            from_ip("192.168.1.77", "guest.example"),
        ];
        self.write(&entries);
    }
}

fn rows(conn: &Connection, who: &Viewable, filter: &Filter) -> Vec<Row> {
    logs::page(conn, who, filter).unwrap().rows
}

fn domains(conn: &Connection, who: &Viewable, filter: &Filter) -> Vec<String> {
    rows(conn, who, filter)
        .into_iter()
        .map(|row| row.name)
        .collect()
}

fn text(text: &str) -> Filter {
    Filter {
        text: text.to_owned(),
        ..Filter::default()
    }
}

fn outcome(outcome: Outcome) -> Filter {
    Filter {
        outcome: Some(outcome),
        ..Filter::default()
    }
}

fn walk(conn: &Connection, who: &Viewable, mut filter: Filter) -> Vec<i64> {
    let mut seen = Vec::new();
    loop {
        let page = logs::page(conn, who, &filter).unwrap();
        assert!(page.rows.len() <= PAGE);
        seen.extend(page.rows.iter().map(|row| row.id));
        if !page.has_more {
            return seen;
        }
        assert_eq!(page.rows.len(), PAGE);
        filter.before = page.rows.last().map(|row| row.id);
    }
}

fn ids(conn: &Connection, condition: &str) -> Vec<i64> {
    conn.prepare(&format!(
        "SELECT l.id FROM logs l JOIN log_names n ON n.id = l.name_id WHERE {condition} ORDER BY l.id DESC"
    ))
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn a_row_shows_time_device_domain_result_and_reason() {
    let mut home = Home::new();
    let mut listed = from_ip("fd00::7", "ads.example");
    listed.outcome = Outcome::Blocked;
    listed.reason = Some(Reason::Lists(Arc::from([
        Arc::from("First list"),
        Arc::from("Second, list"),
    ])));
    let mut busy = from_device(home.desk, "busy.example");
    busy.outcome = Outcome::Failed;
    busy.reason = Some(Reason::TooManyQuestions);
    let entries = [
        at(from_device(home.desk, "ok.example"), NOW - 4),
        at(blocked(from_device(home.tablet, "own.example")), NOW - 3),
        at(listed, NOW - 2),
        at(failed(from_device(home.desk, "lost.example")), NOW - 1),
        busy,
    ];
    home.write(&entries);
    let shown: Vec<_> = rows(&home.conn, &home.admin_view(), &Filter::default())
        .into_iter()
        .map(|row| (row.at, row.device, row.name, row.outcome, row.reason))
        .collect();
    let row = |at, device: &str, name: &str, outcome, reason| {
        (at, device.to_owned(), name.to_owned(), outcome, reason)
    };
    let lists = StoredReason::Lists(vec!["First list".to_owned(), "Second, list".to_owned()]);
    let own = StoredReason::OwnDomain("own.example".to_owned());
    assert_eq!(
        shown,
        [
            row(
                NOW,
                "Study Desk",
                "busy.example",
                Outcome::Failed,
                Some(StoredReason::TooManyQuestions)
            ),
            row(
                NOW - 1,
                "Study Desk",
                "lost.example",
                Outcome::Failed,
                Some(StoredReason::NoReply)
            ),
            row(
                NOW - 2,
                "fd00::7",
                "ads.example",
                Outcome::Blocked,
                Some(lists)
            ),
            row(
                NOW - 3,
                "Kitchen iPad",
                "own.example",
                Outcome::Blocked,
                Some(own)
            ),
            row(NOW - 4, "Study Desk", "ok.example", Outcome::Allowed, None),
        ]
    );
}

#[test]
fn a_reason_keeps_the_name_of_a_deleted_list() {
    let mut home = Home::new();
    let content = super::lists::Content {
        body: b"ads.example",
        etag: None,
        rules: 1,
        skipped: 0,
        now: NOW,
    };
    let list = super::lists::add(&mut home.conn, "Gone", "http://l.example/", &content).unwrap();
    let mut entry = from_device(home.desk, "ads.example");
    entry.outcome = Outcome::Blocked;
    entry.reason = Some(Reason::Lists(Arc::from([Arc::from("Gone")])));
    home.write(&[entry]);
    super::lists::delete(&home.conn, list).unwrap();
    let shown = rows(&home.conn, &home.admin_view(), &Filter::default());
    assert_eq!(
        shown[0].reason,
        Some(StoredReason::Lists(vec!["Gone".to_owned()]))
    );
}

#[test]
fn equal_names_and_reasons_are_stored_once() {
    let mut home = Home::new();
    let entry = blocked(from_device(home.desk, "a.example"));
    home.write(&[entry.clone(), entry.clone()]);
    home.write(&[entry]);
    assert_eq!(count(&home.conn, "logs"), 3);
    assert_eq!(count(&home.conn, "log_names"), 1);
    assert_eq!(count(&home.conn, "log_reasons"), 1);
}

#[test]
fn an_admin_sees_their_own_devices_and_unregistered_ones_only() {
    let mut home = Home::new();
    home.one_of_each();
    assert_eq!(
        domains(&home.conn, &home.admin_view(), &Filter::default()),
        ["guest.example", "tablet.example", "desk.example"]
    );
}

#[test]
fn a_user_sees_their_own_devices_only() {
    let mut home = Home::new();
    home.one_of_each();
    assert_eq!(
        domains(&home.conn, &home.bob_view(), &Filter::default()),
        ["bob.example"]
    );
}

#[test]
fn a_user_without_devices_sees_nothing() {
    let mut home = Home::new();
    home.one_of_each();
    let carol = Viewable {
        user_id: add_user(&home.conn, "carol", false),
        is_admin: false,
    };
    let page = logs::page(&home.conn, &carol, &Filter::default()).unwrap();
    assert!(page.rows.is_empty() && !page.has_more);
    assert_eq!(
        logs::overview(&home.conn, &carol, NOW).unwrap(),
        Overview::default()
    );
}

#[test]
fn a_search_never_reaches_the_rows_of_others() {
    let mut home = Home::new();
    home.one_of_each();
    let admin = home.admin_view();
    let bob = home.bob_view();
    for hidden in ["bob.example", "Bob Phone"] {
        assert!(
            domains(&home.conn, &admin, &text(hidden)).is_empty(),
            "{hidden}"
        );
    }
    for hidden in ["desk.example", "Study", "guest.example", "192.168.1.77"] {
        assert!(
            domains(&home.conn, &bob, &text(hidden)).is_empty(),
            "{hidden}"
        );
    }
}

#[test]
fn text_matches_part_of_a_domain_without_case() {
    let mut home = Home::new();
    home.one_of_each();
    let admin = home.admin_view();
    for typed in ["tablet.ex", "ABLET", "TaBlEt.ExAmPlE"] {
        assert_eq!(
            domains(&home.conn, &admin, &text(typed)),
            ["tablet.example"],
            "{typed}"
        );
    }
    assert!(domains(&home.conn, &admin, &text("nothing")).is_empty());
}

#[test]
fn text_is_taken_literally() {
    let mut home = Home::new();
    let entries = [
        from_device(home.desk, "a_b.example"),
        from_device(home.desk, "axb.example"),
    ];
    home.write(&entries);
    let admin = home.admin_view();
    assert_eq!(domains(&home.conn, &admin, &text("a_b")), ["a_b.example"]);
    assert!(domains(&home.conn, &admin, &text("%")).is_empty());
    assert!(domains(&home.conn, &admin, &text("'")).is_empty());
}

#[test]
fn text_matches_a_device_name_without_case() {
    let mut home = Home::new();
    home.one_of_each();
    let admin = home.admin_view();
    assert_eq!(
        domains(&home.conn, &admin, &text("kitchen ipad")),
        ["tablet.example"]
    );
    assert_eq!(
        domains(&home.conn, &home.bob_view(), &text("PHONE")),
        ["bob.example"]
    );
}

#[test]
fn text_matches_the_address_of_an_unregistered_device_for_an_admin() {
    let mut home = Home::new();
    home.one_of_each();
    home.write(&[from_ip("fd00::abcd", "six.example")]);
    let admin = home.admin_view();
    assert_eq!(
        domains(&home.conn, &admin, &text("1.77")),
        ["guest.example"]
    );
    assert_eq!(
        domains(&home.conn, &admin, &text("FD00::AB")),
        ["six.example"]
    );
}

#[test]
fn a_row_matching_domain_and_device_appears_once() {
    let mut home = Home::new();
    let entries = [
        from_device(home.desk, "plain.example"),
        from_device(home.desk, "desk.example"),
        from_device(home.tablet, "desk.example"),
        from_device(home.tablet, "other.example"),
    ];
    home.write(&entries);
    assert_eq!(
        domains(&home.conn, &home.admin_view(), &text("desk")),
        ["desk.example", "desk.example", "plain.example"]
    );
}

#[test]
fn the_result_filter_keeps_one_result_and_combines_with_text() {
    let mut home = Home::new();
    let entries = [
        from_device(home.desk, "a.example"),
        blocked(from_device(home.desk, "b.example")),
        failed(from_device(home.tablet, "c.example")),
        blocked(from_ip("10.0.0.9", "d.example")),
        blocked(from_device(home.bob_phone, "e.example")),
    ];
    home.write(&entries);
    let admin = home.admin_view();
    assert_eq!(
        domains(&home.conn, &admin, &outcome(Outcome::Allowed)),
        ["a.example"]
    );
    assert_eq!(
        domains(&home.conn, &admin, &outcome(Outcome::Blocked)),
        ["d.example", "b.example"]
    );
    assert_eq!(
        domains(&home.conn, &admin, &outcome(Outcome::Failed)),
        ["c.example"]
    );
    let both = Filter {
        text: "desk".to_owned(),
        ..outcome(Outcome::Blocked)
    };
    assert_eq!(domains(&home.conn, &admin, &both), ["b.example"]);
}

#[test]
fn a_page_has_50_rows_and_says_whether_there_are_more() {
    let mut home = Home::new();
    assert_eq!(PAGE, 50);
    let entries = vec![from_device(home.desk, "a.example"); 50];
    home.write(&entries);
    let page = logs::page(&home.conn, &home.admin_view(), &Filter::default()).unwrap();
    assert_eq!((page.rows.len(), page.has_more), (50, false));
    home.write(&entries[..1]);
    let page = logs::page(&home.conn, &home.admin_view(), &Filter::default()).unwrap();
    assert_eq!((page.rows.len(), page.has_more), (50, true));
}

fn mixed_traffic() -> Home {
    let mut home = Home::new();
    let devices = [home.desk, home.tablet, home.bob_phone];
    let entries: Vec<Entry> = (0..700)
        .map(|number| {
            let domain = format!("n{}.example", number % 13);
            let entry = match (number * 7 + number / 11) % 4 {
                3 => from_ip("10.0.0.9", &domain),
                index => from_device(devices[index], &domain),
            };
            match number % 9 {
                0 => blocked(entry),
                4 => failed(entry),
                _ => entry,
            }
        })
        .collect();
    home.write(&entries);
    home
}

#[test]
fn paging_has_no_gaps_or_repeats_across_devices_and_results() {
    let home = mixed_traffic();
    let visible = format!("l.device_id IN (0, {}, {})", home.desk, home.tablet);
    let admin = home.admin_view();
    let expected = ids(&home.conn, &visible);
    assert!(expected.len() > 3 * PAGE);
    assert_eq!(walk(&home.conn, &admin, Filter::default()), expected);
    for (result, number) in [
        (Outcome::Allowed, 0),
        (Outcome::Blocked, 1),
        (Outcome::Failed, 2),
    ] {
        let expected = ids(&home.conn, &format!("{visible} AND l.result = {number}"));
        assert_eq!(
            walk(&home.conn, &admin, outcome(result)),
            expected,
            "{number}"
        );
    }
    let own = format!("l.device_id = {}", home.bob_phone);
    assert_eq!(
        walk(&home.conn, &home.bob_view(), Filter::default()),
        ids(&home.conn, &own)
    );
}

#[test]
fn paging_a_search_has_no_gaps_or_repeats() {
    let mut home = mixed_traffic();
    let extra = vec![from_device(home.tablet, "study.example"); 60];
    home.write(&extra);
    let admin = home.admin_view();
    let by_device_or_domain = format!(
        "l.device_id IN (0, {desk}, {tablet}) AND (l.device_id = {desk} OR instr(n.name, 'study') > 0)",
        desk = home.desk,
        tablet = home.tablet
    );
    let expected = ids(&home.conn, &by_device_or_domain);
    assert!(expected.len() > 2 * PAGE);
    assert_eq!(walk(&home.conn, &admin, text("study")), expected);
    let by_domain = format!(
        "l.device_id IN (0, {}, {}) AND instr(n.name, 'n1') > 0",
        home.desk, home.tablet
    );
    assert_eq!(
        walk(&home.conn, &admin, text("n1")),
        ids(&home.conn, &by_domain)
    );
}

#[test]
fn the_rows_of_a_deleted_device_are_invisible_at_once() {
    let mut home = Home::new();
    home.one_of_each();
    devices::delete(&home.conn, home.admin, home.tablet).unwrap();
    let admin = home.admin_view();
    assert_eq!(
        domains(&home.conn, &admin, &Filter::default()),
        ["guest.example", "desk.example"]
    );
    assert!(domains(&home.conn, &admin, &text("tablet")).is_empty());
    assert_eq!(logs::overview(&home.conn, &admin, NOW).unwrap().queries, 2);
}

#[test]
fn the_oldest_rows_go_when_a_batch_passes_the_limit() {
    let mut home = Home::new();
    let numbered = |from: i64, to: i64, device| -> Vec<Entry> {
        (from..to)
            .map(|number| from_device(device, &format!("n{number}.example")))
            .collect()
    };
    let desk = home.desk;
    logs::insert(&mut home.conn, &numbered(0, 8, desk), 10).unwrap();
    assert_eq!(count(&home.conn, "logs"), 8);
    logs::insert(&mut home.conn, &numbered(8, 15, desk), 10).unwrap();
    let shown = domains(&home.conn, &home.admin_view(), &Filter::default());
    let newest: Vec<String> = (5..15).rev().map(|n| format!("n{n}.example")).collect();
    assert_eq!(shown, newest);
    logs::insert(&mut home.conn, &numbered(15, 40, desk), 10).unwrap();
    assert_eq!(count(&home.conn, "logs"), 10);
}

#[test]
fn old_rows_are_deleted_in_steps_up_to_the_first_newer_one() {
    let mut home = Home::new();
    let entry = from_device(home.desk, "a.example");
    let times = [1, 2, 3, 4, 5, 50, 6];
    home.write(&times.map(|time| at(entry.clone(), time)));
    assert!(logs::delete_older(&home.conn, 50, 2).unwrap());
    assert_eq!(count(&home.conn, "logs"), 5);
    assert!(logs::delete_older(&home.conn, 50, 2).unwrap());
    assert!(!logs::delete_older(&home.conn, 50, 2).unwrap());
    let left: Vec<i64> = rows(&home.conn, &home.admin_view(), &Filter::default())
        .iter()
        .map(|row| row.at)
        .collect();
    assert_eq!(left, [6, 50]);
    assert!(!logs::delete_older(&home.conn, 50, 2).unwrap());
    assert_eq!(count(&home.conn, "logs"), 2);
}

#[test]
fn the_rows_of_deleted_devices_are_removed_in_steps() {
    let mut home = Home::new();
    for _ in 0..4 {
        home.one_of_each();
    }
    devices::delete(&home.conn, home.admin, home.desk).unwrap();
    home.conn
        .execute("DELETE FROM users WHERE id = ?1", [home.bob])
        .unwrap();
    assert!(logs::delete_orphans(&home.conn, 3).unwrap());
    assert_eq!(count(&home.conn, "logs"), 13);
    let mut steps = 1;
    while logs::delete_orphans(&home.conn, 3).unwrap() {
        steps += 1;
        assert!(steps < 20);
    }
    assert_eq!(count(&home.conn, "logs"), 8);
    let left = ids(&home.conn, &format!("l.device_id IN (0, {})", home.tablet));
    assert_eq!(left.len(), 8);
}

#[test]
fn unused_names_and_reasons_are_removed() {
    let mut home = Home::new();
    let entries = [
        at(failed(from_device(home.desk, "old.example")), 1),
        from_device(home.desk, "kept.example"),
        blocked(from_device(home.desk, "blocked.example")),
    ];
    home.write(&entries);
    logs::delete_older(&home.conn, 10, 100).unwrap();
    logs::delete_unused_texts(&home.conn).unwrap();
    assert_eq!(count(&home.conn, "log_names"), 2);
    assert_eq!(count(&home.conn, "log_reasons"), 1);
    assert_eq!(
        domains(&home.conn, &home.admin_view(), &Filter::default()),
        ["blocked.example", "kept.example"]
    );
}

#[test]
fn the_last_query_of_a_device_is_the_time_of_its_newest_row() {
    let mut home = Home::new();
    assert_eq!(logs::last_query(&home.conn, home.desk).unwrap(), None);
    let entries = [
        at(from_device(home.desk, "a.example"), 10),
        at(failed(from_device(home.desk, "b.example")), 20),
        at(from_device(home.tablet, "c.example"), 30),
    ];
    home.write(&entries);
    assert_eq!(logs::last_query(&home.conn, home.desk).unwrap(), Some(20));
}

fn counted(pairs: &[(&str, i64)]) -> Vec<(String, i64)> {
    pairs
        .iter()
        .map(|(name, count)| ((*name).to_owned(), *count))
        .collect()
}

#[test]
fn the_overview_counts_the_last_24_hours_of_the_visible_devices() {
    let mut home = Home::new();
    let desk = from_device(home.desk, "a.example");
    let guest = from_ip("10.0.0.9", "g.example");
    let bob = from_device(home.bob_phone, "b.example");
    let entries = [
        at(blocked(desk.clone()), NOW - DAY - 100),
        at(blocked(bob.clone()), NOW - DAY - 90),
        at(blocked(desk.clone()), NOW - DAY + 100),
        at(desk.clone(), NOW - 50),
        at(failed(desk), NOW - 40),
        at(blocked(guest), NOW - 30),
        at(blocked(bob), NOW - 20),
    ];
    home.write(&entries);
    let admin = logs::overview(&home.conn, &home.admin_view(), NOW).unwrap();
    assert_eq!(
        admin,
        Overview {
            queries: 4,
            blocked: 2,
            from_cache: 0,
            from_upstream: 0,
            blocked_names: counted(&[("a.example", 1), ("g.example", 1)]),
            devices: counted(&[("Study Desk", 3), ("10.0.0.9", 1)]),
        }
    );
    let bob = logs::overview(&home.conn, &home.bob_view(), NOW).unwrap();
    assert_eq!(
        bob,
        Overview {
            queries: 1,
            blocked: 1,
            from_cache: 0,
            from_upstream: 0,
            blocked_names: counted(&[("b.example", 1)]),
            devices: counted(&[("Bob Phone", 1)]),
        }
    );
}

#[test]
fn the_overview_lists_8_names_and_devices_most_first_then_by_name() {
    let mut home = Home::new();
    let mut entries = Vec::new();
    for number in (0..10).rev() {
        let entry = blocked(from_ip(
            &format!("10.0.0.{number}"),
            &format!("n{number}.example"),
        ));
        entries.push(entry.clone());
        if number == 7 {
            entries.push(entry);
        }
    }
    home.write(&entries);
    let overview = logs::overview(&home.conn, &home.admin_view(), NOW).unwrap();
    let names: Vec<&str> = overview
        .blocked_names
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    let devices: Vec<&str> = overview.devices.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(
        names,
        [7, 0, 1, 2, 3, 4, 5, 6].map(|n| format!("n{n}.example"))
    );
    assert_eq!(
        devices,
        [7, 0, 1, 2, 3, 4, 5, 6].map(|n| format!("10.0.0.{n}"))
    );
    assert_eq!((overview.queries, overview.blocked), (11, 11));
}

#[test]
fn a_search_of_a_user_pages_over_names_and_device_names() {
    let mut home = Home::new();
    let second = add_device(&mut home.conn, home.bob, "Tracker Tablet");
    let entries: Vec<Entry> = (0..200)
        .map(|number| match number % 4 {
            0 => from_device(home.bob_phone, "tracker.example"),
            1 => blocked(from_device(home.bob_phone, "other.example")),
            2 => failed(from_device(second, "plain.example")),
            _ => from_device(home.desk, "tracker.example"),
        })
        .collect();
    home.write(&entries);
    let wanted = ids(
        &home.conn,
        &format!(
            "device_id = {second} OR (device_id = {} AND l.id % 4 = 1)",
            home.bob_phone
        ),
    );
    assert_eq!(walk(&home.conn, &home.bob_view(), text("TRACKER")), wanted);
}

#[test]
fn an_admin_search_takes_only_an_address_like_text_as_an_address() {
    let mut home = Home::new();
    home.write(&[from_ip("fd00::cafe", "guest.example")]);
    assert!(rows(&home.conn, &home.admin_view(), &text("cafe")).is_empty());
    for wanted in ["::cafe", "fd00:"] {
        let found = domains(&home.conn, &home.admin_view(), &text(wanted));
        assert_eq!(found, ["guest.example"], "{wanted}");
    }
}

#[test]
fn the_result_filter_applies_to_a_domain_search() {
    let mut home = Home::new();
    let entries = [
        from_ip("192.168.1.77", "same.example"),
        blocked(from_ip("192.168.1.77", "same.example")),
    ];
    home.write(&entries);
    let both = Filter {
        text: "same".to_owned(),
        ..outcome(Outcome::Blocked)
    };
    let found = rows(&home.conn, &home.admin_view(), &both);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].outcome, Outcome::Blocked);
}

fn answered(entry: Entry, reason: Reason) -> Entry {
    Entry {
        reason: Some(reason),
        ..entry
    }
}

fn answers(conn: &Connection, who: &Viewable) -> (i64, i64) {
    let overview = logs::overview(conn, who, NOW).unwrap();
    (overview.from_cache, overview.from_upstream)
}

#[test]
fn a_row_keeps_whether_the_cache_or_an_upstream_answered() {
    let mut home = Home::new();
    let entry = from_device(home.desk, "a.example");
    home.write(&[
        answered(entry.clone(), Reason::Cache),
        answered(entry.clone(), Reason::Upstream),
        answered(entry.clone(), Reason::Cache),
        entry,
    ]);
    let reasons: Vec<Option<StoredReason>> =
        rows(&home.conn, &home.admin_view(), &Filter::default())
            .into_iter()
            .map(|row| row.reason)
            .collect();
    assert_eq!(
        reasons,
        [
            None,
            Some(StoredReason::Cache),
            Some(StoredReason::Upstream),
            Some(StoredReason::Cache),
        ]
    );
    assert_eq!(count(&home.conn, "log_reasons"), 2);
}

#[test]
fn the_overview_counts_who_answered_the_visible_rows_of_the_last_24_hours() {
    let mut home = Home::new();
    let desk = from_device(home.desk, "a.example");
    let guest = from_ip("10.0.0.9", "g.example");
    let bob = from_device(home.bob_phone, "b.example");
    let mut entries = vec![
        at(answered(desk.clone(), Reason::Cache), NOW - DAY - 100),
        at(answered(desk.clone(), Reason::Upstream), NOW - DAY - 90),
        desk.clone(),
        blocked(desk.clone()),
        failed(desk.clone()),
        answered(guest, Reason::Cache),
        answered(desk.clone(), Reason::Cache),
        answered(bob.clone(), Reason::Upstream),
    ];
    entries.extend(vec![answered(desk, Reason::Upstream); 3]);
    entries.extend(vec![answered(bob, Reason::Cache); 4]);
    home.write(&entries);
    assert_eq!(answers(&home.conn, &home.admin_view()), (2, 3));
    assert_eq!(answers(&home.conn, &home.bob_view()), (4, 1));
}

#[test]
fn answers_are_counted_again_after_their_unused_reasons_are_deleted() {
    let mut home = Home::new();
    let entry = from_device(home.desk, "a.example");
    let cached = answered(entry.clone(), Reason::Cache);
    let asked = answered(entry.clone(), Reason::Upstream);
    home.write(&[at(cached.clone(), 1), at(asked.clone(), 1), blocked(entry)]);
    logs::delete_older(&home.conn, 10, 100).unwrap();
    logs::delete_unused_texts(&home.conn).unwrap();
    assert_eq!(count(&home.conn, "log_reasons"), 1);
    assert_eq!(answers(&home.conn, &home.admin_view()), (0, 0));
    home.write(&[cached.clone(), cached, asked]);
    assert_eq!(answers(&home.conn, &home.admin_view()), (2, 1));
}
