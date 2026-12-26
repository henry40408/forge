use super::support_tests::*;
use super::{checks, deliveries, projects, reports};
use crate::checks::Event;
use crate::checks::events::ReportKind;
use rusqlite::{Connection, ffi};
use std::cell::RefCell;
use std::ffi::{CStr, c_int, c_uint, c_void};

const BIG_TABLES: [&str; 4] = ["projects", "checks", "reports", "deliveries"];
const DEADLINE_INDEX: &str = "checks_by_deadline";

unsafe extern "C" fn record(
    _event: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _sql: *mut c_void,
) -> c_int {
    unsafe {
        let expanded = ffi::sqlite3_expanded_sql(statement.cast());
        if !expanded.is_null() {
            let seen = &*(context as *const RefCell<Vec<String>>);
            let sql = CStr::from_ptr(expanded).to_string_lossy().into_owned();
            seen.borrow_mut().push(sql);
            ffi::sqlite3_free(expanded.cast());
        }
    }
    0
}

fn statements(conn: &mut Connection, run: impl FnOnce(&mut Connection)) -> Vec<String> {
    let seen: RefCell<Vec<String>> = RefCell::default();
    let context = std::ptr::from_ref(&seen).cast_mut().cast();
    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), ffi::SQLITE_TRACE_STMT, Some(record), context);
    }
    run(conn);
    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    seen.into_inner()
}

fn is_query(sql: &str) -> bool {
    let first = sql.split_whitespace().next().unwrap_or_default();
    ["SELECT", "INSERT", "UPDATE", "DELETE", "WITH"]
        .iter()
        .any(|word| first.eq_ignore_ascii_case(word))
}

fn explain(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn names_of(sql: &str, table: &str) -> Vec<String> {
    let words: Vec<&str> = sql
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .collect();
    let mut names = vec![table.to_owned()];
    for (index, word) in words.iter().enumerate() {
        if !word.eq_ignore_ascii_case(table) {
            continue;
        }
        let rest = &words[index + 1..];
        let skip = usize::from(rest.first().is_some_and(|w| w.eq_ignore_ascii_case("as")));
        names.extend(rest.get(skip).map(|alias| (*alias).to_owned()));
    }
    names
}

fn assert_no_scan(sql: &str, line: &str) {
    let scans = BIG_TABLES
        .iter()
        .flat_map(|table| names_of(sql, table))
        .any(|name| line.split(' ').take(2).eq(["SCAN", name.as_str()]));
    assert!(!scans || line.contains(DEADLINE_INDEX), "{line}\n{sql}");
}

fn plans(conn: &mut Connection, run: impl FnOnce(&mut Connection)) -> Vec<String> {
    let seen = statements(conn, run);
    assert!(!seen.is_empty());
    let mut lines = Vec::new();
    for sql in seen.iter().filter(|sql| is_query(sql)) {
        for line in explain(conn, sql) {
            assert_no_scan(sql, &line);
            lines.push(line);
        }
    }
    lines
}

fn seeded() -> (Home, i64) {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    done(&mut home.conn, check, NOW);
    (home, check)
}

fn assert_uses_deadline_index(lines: &[String]) {
    assert!(
        lines.iter().any(|line| line.contains(DEADLINE_INDEX)),
        "{lines:#?}"
    );
}

#[test]
fn the_watch_task_finds_overdue_checks_by_their_index() {
    let (mut home, _) = seeded();
    let next = plans(&mut home.conn, |conn| {
        checks::next_deadline(conn).unwrap();
    });
    assert_uses_deadline_index(&next);
    let tick = plans(&mut home.conn, |conn| {
        checks::tick(conn, DEADLINE, 100).unwrap();
    });
    assert_uses_deadline_index(&tick);
}

#[test]
fn a_report_and_a_pause_read_by_index() {
    let (mut home, check) = seeded();
    let uuid = checks::find(&home.conn, home.user, check)
        .unwrap()
        .unwrap()
        .uuid;
    plans(&mut home.conn, |conn| {
        checks::id_of(conn, uuid).unwrap();
        checks::report(conn, check, (ReportKind::Fail, false), NOW + 1).unwrap();
        checks::pause(conn, check, NOW + 2).unwrap();
    });
}

#[test]
fn the_pages_read_by_index() {
    let (mut home, check) = seeded();
    let (user, project) = (home.user, home.project);
    plans(&mut home.conn, |conn| {
        projects::overviews(conn, user, NOW).unwrap();
        projects::find(conn, user, project).unwrap();
        checks::list(conn, project, NOW).unwrap();
        checks::find(conn, user, check).unwrap();
        reports::page(conn, check, None).unwrap();
        reports::page(conn, check, Some(1_000)).unwrap();
    });
}

#[test]
fn queueing_and_cleaning_up_read_by_index() {
    let (mut home, check) = seeded();
    plans(&mut home.conn, |conn| {
        deliveries::queue(conn, check, &[Event::Late, Event::Recovered], NOW).unwrap();
        deliveries::queue(conn, check, &[Event::Failed], NOW).unwrap();
        reports::delete_orphans(conn, 50).unwrap();
    });
}
