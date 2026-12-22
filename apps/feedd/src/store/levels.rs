use crate::level::Level;
use rusqlite::{Connection, params};

const SECONDS_PER_DAY: i64 = 86_400;
const WINDOW_DAYS: i64 = 30;

const WEEK_START_SQL: &str =
    "SELECT unixepoch(?1, 'unixepoch', 'localtime', '-6 days', 'weekday 1', 'start of day', 'utc')";

const REFRESH_AUTO_SQL: &str = "WITH counts AS MATERIALIZED (SELECT f.id AS id, count(a.id) AS total, count(r.article_id) AS opened FROM feeds f LEFT JOIN articles a ON a.feed_id = f.id AND a.published_at >= ?2 AND a.published_at < ?1 AND a.fetched_at > f.counting_since LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.level_is_manual = 0 AND (f.level_week IS NULL OR f.level_week < ?1) GROUP BY f.id) UPDATE feeds SET level = CASE WHEN counts.total = 0 THEN feeds.level WHEN 2 * counts.opened >= counts.total THEN 'now' ELSE 'weekly' END, level_week = ?1 FROM counts WHERE feeds.id = counts.id";

const OWNS_FEED_SQL: &str = "SELECT EXISTS (SELECT 1 FROM feeds WHERE id = ?2 AND user_id = ?1)";

const SET_MANUAL_SQL: &str = "UPDATE feeds SET level = ?3, level_is_manual = 1 WHERE id = ?2 AND user_id = ?1 AND (level, level_is_manual) IS NOT (?3, 1)";

const RESET_TO_AUTO_SQL: &str = "UPDATE feeds SET level_is_manual = 0, level = CASE level WHEN 'saved' THEN 'now' ELSE level END, level_week = ?3 WHERE id = ?2 AND user_id = ?1 AND level_is_manual = 1";

pub fn week_start(conn: &Connection, now: i64) -> rusqlite::Result<i64> {
    conn.query_row(WEEK_START_SQL, [now], |row| row.get(0))
}

pub fn refresh_auto(conn: &Connection, week_start: i64) -> rusqlite::Result<usize> {
    let window_start = week_start - WINDOW_DAYS * SECONDS_PER_DAY;
    conn.execute(REFRESH_AUTO_SQL, params![week_start, window_start])
}

pub fn owns_feed(conn: &Connection, user_id: i64, feed_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(OWNS_FEED_SQL, params![user_id, feed_id], |row| row.get(0))
}

pub fn set_manual(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
    level: Level,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(SET_MANUAL_SQL, params![user_id, feed_id, level])?;
    Ok(changed > 0)
}

pub fn reset_to_auto(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
    week_start: i64,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(RESET_TO_AUTO_SQL, params![user_id, feed_id, week_start])?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::test_support::{add_feed, add_user, open};

    const DAY: i64 = SECONDS_PER_DAY;
    const WEEK: i64 = 1_797_552_000;
    const WINDOW_START: i64 = WEEK - 30 * DAY;
    const COUNTING_SINCE: i64 = WINDOW_START - DAY;
    const INSIDE_WINDOW: i64 = WEEK - 10 * DAY;
    const ADDED_WEEK: i64 = 0;
    const SWEEP_START: i64 = 1_796_000_000;
    const SWEEP_STEP: i64 = 37_001;
    const SWEEP_LENGTH: i64 = 200;

    fn due_feed(conn: &Connection, user: i64, url: &str) -> i64 {
        let feed = add_feed(conn, user, url);
        conn.execute(
            "UPDATE feeds SET counting_since = ?2 WHERE id = ?1",
            params![feed, COUNTING_SINCE],
        )
        .unwrap();
        feed
    }

    fn add_article(conn: &Connection, feed: i64, key: &str, times: (i64, i64)) -> i64 {
        let article = NewArticle {
            dedup_key: key,
            title: key,
            url: None,
            published_at: times.0,
            fetched_at: times.1,
            content: "",
        };
        insert_new(conn, feed, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn add_counted_article(conn: &Connection, feed: i64, key: &str) -> i64 {
        add_article(conn, feed, key, (INSIDE_WINDOW, INSIDE_WINDOW))
    }

    fn open_article(conn: &Connection, article: i64) {
        conn.execute(
            "INSERT INTO read_articles (article_id, read_at) VALUES (?1, 1)",
            [article],
        )
        .unwrap();
    }

    fn feed_with_counts(conn: &Connection, user: i64, url: &str, counts: (i64, i64)) -> i64 {
        let (total, opened) = counts;
        let feed = due_feed(conn, user, url);
        for number in 0..total {
            let article = add_counted_article(conn, feed, &format!("a{number}"));
            if number < opened {
                open_article(conn, article);
            }
        }
        feed
    }

    fn set_level(conn: &Connection, feed: i64, level: &str, is_manual: i64) {
        conn.execute(
            "UPDATE feeds SET level = ?2, level_is_manual = ?3 WHERE id = ?1",
            params![feed, level, is_manual],
        )
        .unwrap();
    }

    fn level_of(conn: &Connection, feed: i64) -> String {
        conn.query_row("SELECT level FROM feeds WHERE id = ?1", [feed], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn state_of(conn: &Connection, feed: i64) -> (String, i64, Option<i64>) {
        conn.query_row(
            "SELECT level, level_is_manual, level_week FROM feeds WHERE id = ?1",
            [feed],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    fn local_clock(conn: &Connection, time: i64) -> String {
        conn.query_row(
            "SELECT strftime('%w %H:%M:%S', ?1, 'unixepoch', 'localtime')",
            [time],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn one_local_week_later(conn: &Connection, time: i64) -> i64 {
        conn.query_row(
            "SELECT unixepoch(?1, 'unixepoch', 'localtime', '+7 days', 'utc')",
            [time],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn week_start_is_the_latest_local_monday_midnight_not_after_now() {
        let conn = open();
        for step in 0..SWEEP_LENGTH {
            let now = SWEEP_START + step * SWEEP_STEP;
            let start = week_start(&conn, now).unwrap();
            assert!(start <= now, "{now}");
            assert_eq!(local_clock(&conn, start), "1 00:00:00", "{now}");
            assert!(one_local_week_later(&conn, start) > now, "{now}");
        }
    }

    #[test]
    fn week_start_changes_exactly_at_monday_midnight() {
        let conn = open();
        let monday = week_start(&conn, SWEEP_START).unwrap();
        let next_monday = one_local_week_later(&conn, monday);
        assert_eq!(week_start(&conn, monday).unwrap(), monday);
        assert_eq!(week_start(&conn, monday + 1).unwrap(), monday);
        assert_eq!(week_start(&conn, next_monday - 1).unwrap(), monday);
        assert_eq!(week_start(&conn, next_monday).unwrap(), next_monday);
    }

    #[test]
    fn auto_level_follows_the_half_threshold() {
        let cases = [
            ((1, 2), "weekly", "now"),
            ((2, 4), "weekly", "now"),
            ((3, 4), "weekly", "now"),
            ((1, 1), "weekly", "now"),
            ((1, 3), "now", "weekly"),
            ((0, 1), "now", "weekly"),
            ((1, 4), "now", "weekly"),
            ((0, 2), "now", "weekly"),
        ];
        for ((opened, total), before, after) in cases {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = feed_with_counts(&conn, user, "https://a.example/feed", (total, opened));
            set_level(&conn, feed, before, 0);
            refresh_auto(&conn, WEEK).unwrap();
            assert_eq!(level_of(&conn, feed), after, "{opened}/{total}");
        }
    }

    #[test]
    fn each_feed_is_decided_from_its_own_articles_and_marks() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let read = feed_with_counts(&conn, user, "https://read.example/feed", (2, 2));
        let ignored = feed_with_counts(&conn, user, "https://ignored.example/feed", (2, 0));
        set_level(&conn, read, "weekly", 0);
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 2);
        assert_eq!(level_of(&conn, read), "now");
        assert_eq!(level_of(&conn, ignored), "weekly");
    }

    #[test]
    fn the_window_includes_its_start_and_excludes_its_end() {
        let cases = [
            (WINDOW_START, "weekly"),
            (WINDOW_START - 1, "now"),
            (WEEK - 1, "weekly"),
            (WEEK, "now"),
        ];
        for (published_at, expected) in cases {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = due_feed(&conn, user, "https://a.example/feed");
            add_article(&conn, feed, "edge", (published_at, WEEK - 1));
            refresh_auto(&conn, WEEK).unwrap();
            assert_eq!(level_of(&conn, feed), expected, "{published_at}");
        }
    }

    #[test]
    fn only_articles_fetched_after_counting_started_are_counted() {
        let cases = [
            (COUNTING_SINCE - 1, "now"),
            (COUNTING_SINCE, "now"),
            (COUNTING_SINCE + 1, "weekly"),
        ];
        for (fetched_at, expected) in cases {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = due_feed(&conn, user, "https://a.example/feed");
            add_article(&conn, feed, "a", (INSIDE_WINDOW, fetched_at));
            refresh_auto(&conn, WEEK).unwrap();
            assert_eq!(level_of(&conn, feed), expected, "{fetched_at}");
        }
    }

    #[test]
    fn a_feed_that_is_not_counting_yet_keeps_its_level() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (3, 0));
        conn.execute(
            "UPDATE feeds SET counting_since = NULL WHERE id = ?1",
            [feed],
        )
        .unwrap();
        refresh_auto(&conn, WEEK).unwrap();
        assert_eq!(state_of(&conn, feed), ("now".to_owned(), 0, Some(WEEK)));
    }

    #[test]
    fn a_feed_without_counted_articles_keeps_its_level() {
        for level in ["now", "weekly"] {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = due_feed(&conn, user, "https://a.example/feed");
            set_level(&conn, feed, level, 0);
            refresh_auto(&conn, WEEK).unwrap();
            assert_eq!(level_of(&conn, feed), level);
        }
    }

    #[test]
    fn manual_feeds_are_never_decided() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (3, 0));
        set_level(&conn, feed, "now", 1);
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 0);
        assert_eq!(
            state_of(&conn, feed),
            ("now".to_owned(), 1, Some(ADDED_WEEK))
        );
    }

    #[test]
    fn a_feed_without_a_decision_week_is_decided_too() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (2, 0));
        conn.execute("UPDATE feeds SET level_week = NULL WHERE id = ?1", [feed])
            .unwrap();
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 1);
        assert_eq!(state_of(&conn, feed), ("weekly".to_owned(), 0, Some(WEEK)));
    }

    #[test]
    fn the_decision_week_is_stored_even_when_the_level_stays() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = due_feed(&conn, user, "https://a.example/feed");
        refresh_auto(&conn, WEEK).unwrap();
        assert_eq!(state_of(&conn, feed), ("now".to_owned(), 0, Some(WEEK)));
    }

    #[test]
    fn a_second_pass_in_the_same_week_writes_nothing() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (2, 0));
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 1);
        add_counted_article(&conn, feed, "late");
        let settled = conn.total_changes();
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 0);
        assert_eq!(conn.total_changes(), settled);
        assert_eq!(level_of(&conn, feed), "weekly");
    }

    #[test]
    fn the_next_week_decides_again() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (2, 0));
        refresh_auto(&conn, WEEK).unwrap();
        assert_eq!(level_of(&conn, feed), "weekly");
        let articles = conn
            .prepare("SELECT id FROM articles WHERE feed_id = ?1")
            .unwrap()
            .query_map([feed], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<i64>>();
        for article in articles {
            open_article(&conn, article);
        }
        let next_week = WEEK + 7 * DAY;
        assert_eq!(refresh_auto(&conn, next_week).unwrap(), 1);
        assert_eq!(
            state_of(&conn, feed),
            ("now".to_owned(), 0, Some(next_week))
        );
    }

    #[test]
    fn the_decision_scan_uses_the_feed_index() {
        let conn = open();
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {REFRESH_AUTO_SQL}"))
            .unwrap();
        let details: Vec<String> = statement
            .query_map(params![WEEK, WINDOW_START], |row| row.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let plan = details.join("\n");
        assert!(plan.contains("articles_by_feed_published"), "{plan}");
    }

    #[test]
    fn only_the_subscriber_owns_a_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, alice, "https://a.example/feed");
        assert!(owns_feed(&conn, alice, feed).unwrap());
        assert!(!owns_feed(&conn, bob, feed).unwrap());
        assert!(!owns_feed(&conn, alice, feed + 1).unwrap());
        assert!(!owns_feed(&conn, alice, -1).unwrap());
    }

    #[test]
    fn choosing_a_level_makes_the_feed_manual_and_pins_the_level() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://a.example/feed");
        for level in [Level::Weekly, Level::Saved, Level::Now] {
            assert!(set_manual(&conn, user, feed, level).unwrap());
            let expected = (level.as_str().to_owned(), 1, Some(ADDED_WEEK));
            assert_eq!(state_of(&conn, feed), expected);
        }
    }

    #[test]
    fn pressing_the_pressed_level_writes_nothing() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://a.example/feed");
        assert!(set_manual(&conn, user, feed, Level::Weekly).unwrap());
        let settled = conn.total_changes();
        assert!(!set_manual(&conn, user, feed, Level::Weekly).unwrap());
        assert_eq!(conn.total_changes(), settled);
    }

    #[test]
    fn a_manual_choice_is_not_decided_by_the_weekly_pass() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (3, 0));
        set_manual(&conn, user, feed, Level::Now).unwrap();
        refresh_auto(&conn, WEEK).unwrap();
        assert_eq!(level_of(&conn, feed), "now");
    }

    #[test]
    fn choosing_a_level_only_changes_the_users_own_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let bobs = add_feed(&conn, bob, "https://a.example/feed");
        let before = conn.total_changes();
        assert!(!set_manual(&conn, alice, bobs, Level::Saved).unwrap());
        assert!(!set_manual(&conn, alice, bobs + 100, Level::Saved).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(
            state_of(&conn, bobs),
            ("now".to_owned(), 0, Some(ADDED_WEEK))
        );
    }

    #[test]
    fn returning_to_auto_turns_saved_into_now_and_keeps_the_other_levels() {
        let cases = [("saved", "now"), ("now", "now"), ("weekly", "weekly")];
        for (before, after) in cases {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = add_feed(&conn, user, "https://a.example/feed");
            set_level(&conn, feed, before, 1);
            assert!(reset_to_auto(&conn, user, feed, WEEK).unwrap());
            assert_eq!(
                state_of(&conn, feed),
                (after.to_owned(), 0, Some(WEEK)),
                "{before}"
            );
        }
    }

    #[test]
    fn returning_to_auto_does_not_recompute_until_the_next_week() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_counts(&conn, user, "https://a.example/feed", (3, 0));
        set_level(&conn, feed, "saved", 1);
        reset_to_auto(&conn, user, feed, WEEK).unwrap();
        assert_eq!(refresh_auto(&conn, WEEK).unwrap(), 0);
        assert_eq!(level_of(&conn, feed), "now");
        assert_eq!(refresh_auto(&conn, WEEK + 7 * DAY).unwrap(), 1);
    }

    #[test]
    fn returning_to_auto_on_an_automatic_feed_changes_nothing() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, "https://a.example/feed");
        let before = conn.total_changes();
        assert!(!reset_to_auto(&conn, user, feed, WEEK).unwrap());
        assert_eq!(conn.total_changes(), before);
        assert_eq!(
            state_of(&conn, feed),
            ("now".to_owned(), 0, Some(ADDED_WEEK))
        );
    }

    #[test]
    fn returning_to_auto_only_changes_the_users_own_feed() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let bobs = add_feed(&conn, bob, "https://a.example/feed");
        set_level(&conn, bobs, "saved", 1);
        assert!(!reset_to_auto(&conn, alice, bobs, WEEK).unwrap());
        assert_eq!(
            state_of(&conn, bobs),
            ("saved".to_owned(), 1, Some(ADDED_WEEK))
        );
    }
}
