use super::logs::{self, Filter, Overview, Viewable};
use super::support_tests::*;
use crate::logs::{Entry, Outcome};
use rusqlite::Connection;

const OLD_ROWS: i64 = 100_000;
const FEW_PAGES: i32 = 80;

struct Big {
    db: TempDb,
    user: i64,
    idle: i64,
    device: i64,
}

impl Big {
    fn new(label: &str) -> Big {
        let db = TempDb::new(label);
        let mut conn = db.migrated();
        let user = add_user(&conn, "admin", true);
        let idle = add_user(&conn, "idle", false);
        let devices = ["a", "b", "c"].map(|name| add_device(&mut conn, user, name));
        add_device(&mut conn, idle, "unused");
        let entries: Vec<Entry> = (0..OLD_ROWS)
            .map(|number| old_entry(number, devices))
            .collect();
        for batch in entries.chunks(5_000) {
            logs::insert(&mut conn, batch, 1_000_000).unwrap();
        }
        let recent = vec![from_device(devices[0], "recent.example"); 100];
        logs::insert(&mut conn, &recent, 1_000_000).unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        Big {
            db,
            user,
            idle,
            device: devices[0],
        }
    }

    fn admin(&self) -> Viewable {
        Viewable {
            user_id: self.user,
            is_admin: true,
        }
    }

    fn pages_for_page(&self, who: &Viewable, filter: &Filter) -> i32 {
        pages_read(&self.db.cold(), |conn| {
            logs::page(conn, who, filter).unwrap();
        })
    }
}

fn old_entry(number: i64, devices: [i64; 3]) -> Entry {
    let domain = format!("n{}.example", number % 200);
    let entry = match number % 4 {
        3 => from_ip("10.0.0.9", &domain),
        index => from_device(devices[index as usize], &domain),
    };
    let entry = at(entry, NOW - 3 * 86_400);
    if number % 3_001 == 0 {
        return failed(entry);
    }
    if number % 10 == 0 {
        return blocked(entry);
    }
    entry
}

fn plan(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn names_of_logs(sql: &str) -> Vec<String> {
    let words: Vec<&str> = sql
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .collect();
    let mut names = vec!["logs".to_owned()];
    for (index, word) in words.iter().enumerate() {
        if !word.eq_ignore_ascii_case("logs") {
            continue;
        }
        let rest = &words[index + 1..];
        let skip = usize::from(rest.first().is_some_and(|w| w.eq_ignore_ascii_case("as")));
        names.extend(rest.get(skip).map(|alias| (*alias).to_owned()));
    }
    names
}

fn log_plans(conn: &Connection, filter: &Filter, who: &Viewable) -> Vec<String> {
    let seen = statements(conn, |conn| {
        logs::page(conn, who, filter).unwrap();
    });
    let mut lines = Vec::new();
    for sql in seen {
        let aliases = names_of_logs(&sql);
        for line in plan(conn, &sql) {
            let scans_logs = aliases
                .iter()
                .any(|alias| line.split(' ').take(2).eq(["SCAN", alias.as_str()]));
            assert!(!scans_logs, "{line}\n{sql}");
            lines.push(line);
        }
    }
    lines
}

#[test]
fn a_log_page_searches_by_device_and_result() {
    let big = Big::new("plan");
    let conn = big.db.cold();
    let searched = "logs_by_device_result (device_id=? AND result=?";
    for outcome in [None, Some(Outcome::Failed)] {
        for before in [None, Some(50_000)] {
            let filter = Filter {
                outcome,
                before,
                ..Filter::default()
            };
            let lines = log_plans(&conn, &filter, &big.admin());
            let wanted = if before.is_some() {
                format!("{searched} AND id<?)")
            } else {
                searched.to_owned()
            };
            assert!(
                lines.iter().any(|line| line.contains(&wanted)),
                "{lines:#?}"
            );
        }
    }
}

#[test]
fn a_search_of_own_logs_matches_names_from_the_index_alone() {
    let big = Big::new("own-search");
    let filter = Filter {
        text: "nobody-asked-this".to_owned(),
        ..Filter::default()
    };
    let who = Viewable {
        is_admin: false,
        ..big.admin()
    };
    let lines = log_plans(&big.db.cold(), &filter, &who);
    let from_index = "USING COVERING INDEX logs_by_device_result (device_id=? AND result=?";
    assert!(
        lines.iter().any(|line| line.contains(from_index)),
        "{lines:#?}"
    );
}

#[test]
fn log_pages_read_few_pages_from_a_cold_cache() {
    let big = Big::new("pages");
    let all = pages_read(&big.db.cold(), |conn| {
        conn.query_row("SELECT sum(length(ip)) FROM logs NOT INDEXED", [], |_| {
            Ok(())
        })
        .unwrap();
    });
    assert!(all > 4 * FEW_PAGES, "{all}");
    for outcome in [None, Some(Outcome::Blocked), Some(Outcome::Failed)] {
        for before in [None, Some(50_000)] {
            let filter = Filter {
                outcome,
                before,
                ..Filter::default()
            };
            let read = big.pages_for_page(&big.admin(), &filter);
            assert!(read < FEW_PAGES, "{outcome:?} {before:?}: {read}");
        }
    }
}

#[test]
fn a_search_without_a_match_does_not_read_the_log() {
    let big = Big::new("nomatch");
    let filter = Filter {
        text: "no-such-thing".to_owned(),
        ..Filter::default()
    };
    let read = big.pages_for_page(&big.admin(), &filter);
    assert!(read < 40, "{read}");
}

#[test]
fn the_overview_reads_only_the_last_24_hours() {
    let big = Big::new("overview");
    let mut queries = 0;
    let read = pages_read(&big.db.cold(), |conn| {
        queries = logs::overview(conn, &big.admin(), NOW).unwrap().queries;
    });
    assert_eq!(queries, 100);
    assert!(read < FEW_PAGES, "{read}");
}

#[test]
fn the_overview_of_a_user_without_rows_reads_next_to_nothing() {
    let big = Big::new("idle");
    let who = Viewable {
        user_id: big.idle,
        is_admin: false,
    };
    let read = pages_read(&big.db.cold(), |conn| {
        assert_eq!(
            logs::overview(conn, &who, NOW).unwrap(),
            Overview::default()
        );
    });
    assert!(read < 40, "{read}");
}

#[test]
fn the_last_query_of_a_device_reads_next_to_nothing() {
    let big = Big::new("last");
    let read = pages_read(&big.db.cold(), |conn| {
        assert_eq!(logs::last_query(conn, big.device).unwrap(), Some(NOW));
    });
    assert!(read < 40, "{read}");
}

#[test]
fn a_user_cannot_tell_from_a_search_what_others_asked() {
    for own_rows in [0, 1_000, 300_000] {
        let db = TempDb::new(&format!("secret-{own_rows}"));
        let who = home_of_fifty_devices(&mut db.migrated(), own_rows);
        let [nobody, others] = ["nobody.example", "others-only.example"].map(|wanted| {
            let filter = Filter {
                text: wanted.to_owned(),
                ..Filter::default()
            };
            pages_read(&db.cold(), |conn| {
                assert!(logs::page(conn, &who, &filter).unwrap().rows.is_empty());
            })
        });
        println!("own rows {own_rows}: nobody {nobody} pages, others only {others} pages");
        assert_eq!(nobody, others, "{own_rows}");
    }
}

fn home_of_fifty_devices(conn: &mut Connection, own_rows: i64) -> Viewable {
    let admin = add_user(conn, "admin", true);
    let user = add_user(conn, "bob", false);
    let own: Vec<i64> = (0..5)
        .map(|n| add_device(conn, user, &format!("own{n}")))
        .collect();
    let others: Vec<i64> = (0..45)
        .map(|n| add_device(conn, admin, &format!("other{n}")))
        .collect();
    let every = 1_000_000 / own_rows.max(1);
    let entries: Vec<Entry> = (0..1_000_000)
        .map(|number| {
            if number % every == 0 && number / every < own_rows {
                let device = own[(number / every) as usize % own.len()];
                return from_device(device, &format!("n{}.example", number % 500));
            }
            let device = others[number as usize % others.len()];
            match number % 1_000 {
                1 => from_device(device, "others-only.example"),
                rest => from_device(device, &format!("o{rest}.example")),
            }
        })
        .collect();
    for batch in entries.chunks(5_000) {
        logs::insert(conn, batch, 1_000_000).unwrap();
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    Viewable {
        user_id: user,
        is_admin: false,
    }
}
