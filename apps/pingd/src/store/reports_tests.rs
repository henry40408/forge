use super::checks::Signal;
use super::reports::{self, LogState, PAGE};
use super::support_tests::*;
use super::{checks, projects};
use crate::checks::events::ReportKind;

#[test]
fn reports_come_newest_first_in_pages_of_20() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "backup");
    for number in 0..45 {
        done(&mut home.conn, check, NOW + number);
    }
    assert_eq!(PAGE, 20);
    let first = reports::page(&home.conn, check, None).unwrap();
    let second = reports::page(&home.conn, check, first.older).unwrap();
    let third = reports::page(&home.conn, check, second.older).unwrap();
    assert!(first.older.is_some() && second.older.is_some());
    assert_eq!(third.older, None);
    let seen: Vec<i64> = [first, second, third]
        .into_iter()
        .flat_map(|page| page.reports)
        .map(|report| report.at - NOW)
        .collect();
    assert_eq!(seen, (0..45).rev().collect::<Vec<i64>>());
}

#[test]
fn a_full_last_page_has_no_older_one() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "backup");
    for number in 0..20 {
        done(&mut home.conn, check, NOW + number);
    }
    let page = reports::page(&home.conn, check, None).unwrap();
    assert_eq!((page.reports.len(), page.older), (20, None));
}

#[test]
fn a_report_whose_body_is_still_to_come_is_stored_as_cut_off() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "backup");
    let signal = Signal {
        kind: ReportKind::Done,
        exit_code: None,
        body_follows: true,
    };
    checks::report(&mut home.conn, check, signal, NOW).unwrap();
    let page = reports::page(&home.conn, check, None).unwrap();
    assert_eq!(page.reports[0].log_state, LogState::CutOff);
    assert!(page.reports[0].log.is_empty());
}

#[test]
fn a_log_is_added_to_its_report() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "backup");
    let first = done(&mut home.conn, check, NOW);
    let second = done(&mut home.conn, check, NOW + 1);
    let third = done(&mut home.conn, check, NOW + 2);
    reports::add_log(&home.conn, first, b"all \xff good", LogState::CutOff).unwrap();
    reports::add_log(&home.conn, second, b"", LogState::TooLarge).unwrap();
    let page = reports::page(&home.conn, check, None).unwrap();
    let logs: Vec<(i64, &[u8], LogState)> = page
        .reports
        .iter()
        .map(|report| (report.id, report.log.as_slice(), report.log_state))
        .collect();
    let wanted: [(i64, &[u8], LogState); 3] = [
        (third, b"", LogState::Complete),
        (second, b"", LogState::TooLarge),
        (first, b"all \xff good", LogState::CutOff),
    ];
    assert_eq!(logs, wanted);
}

#[test]
fn reports_of_deleted_checks_are_removed_in_steps() {
    let mut home = home();
    let second = add_project(&mut home.conn, home.user, "Work");
    let kept = add_check(&mut home.conn, second, "kept");
    let first = add_check(&mut home.conn, home.project, "first");
    let other = add_check(&mut home.conn, home.project, "other");
    for number in 0..70 {
        insert_report(&home.conn, first, number);
        insert_report(&home.conn, other, number);
    }
    insert_report(&home.conn, kept, 0);
    projects::delete(&home.conn, home.project).unwrap();
    assert_eq!(count(&home.conn, "reports"), 141);
    let mut left = 141;
    for _ in 0..20 {
        reports::delete_orphans(&home.conn, 50).unwrap();
        let now = count(&home.conn, "reports");
        assert!(left - now <= 50, "{left} -> {now}");
        left = now;
    }
    assert_eq!(left, 1);
    let page = reports::page(&home.conn, kept, None).unwrap();
    assert_eq!(page.reports.len(), 1);
}

#[test]
fn every_way_of_deleting_a_check_is_recorded() {
    let mut home = home();
    let second = add_project(&mut home.conn, home.user, "Work");
    let direct = add_check(&mut home.conn, second, "direct");
    let by_project = add_check(&mut home.conn, second, "by project");
    let by_user = add_check(&mut home.conn, home.project, "by user");
    let recorded = |conn: &rusqlite::Connection| -> Vec<i64> {
        conn.prepare("SELECT id FROM deleted_checks ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    checks::delete(&home.conn, direct).unwrap();
    assert_eq!(recorded(&home.conn), [direct]);
    projects::delete(&home.conn, second).unwrap();
    assert_eq!(recorded(&home.conn), [direct, by_project]);
    home.conn
        .execute("DELETE FROM users WHERE id = ?1", [home.user])
        .unwrap();
    assert_eq!(recorded(&home.conn), [direct, by_project, by_user]);
    while reports::delete_orphans(&home.conn, 50).unwrap() {}
    assert_eq!(count(&home.conn, "deleted_checks"), 0);
}

#[test]
fn only_reports_of_recorded_deletions_are_looked_for() {
    let home = home();
    insert_report(&home.conn, 999, 0);
    assert!(!reports::delete_orphans(&home.conn, 50).unwrap());
    assert_eq!(count(&home.conn, "reports"), 1);
}

#[test]
fn there_is_nothing_to_remove_without_deleted_checks() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "backup");
    done(&mut home.conn, check, NOW);
    assert!(!reports::delete_orphans(&home.conn, 50).unwrap());
    assert_eq!(count(&home.conn, "reports"), 1);
    checks::delete(&home.conn, check).unwrap();
    while reports::delete_orphans(&home.conn, 50).unwrap() {}
    assert_eq!(count(&home.conn, "reports"), 0);
}
