use crate::rotation::{Candidate, Kept};
use rusqlite::{Connection, Row, named_params, params};

macro_rules! is_less {
    () => {
        "(f.level = 'less' OR (f.level = 'auto' AND coalesce(f.counting_since, :start) <= :start - 28 * 86400 AND NOT EXISTS (SELECT 1 FROM articles o JOIN read_articles r ON r.article_id = o.id WHERE o.feed_id = f.id AND o.published_at >= :start - 28 * 86400 AND r.opened_at < :start)))"
    };
}

pub(crate) use is_less;

const CANDIDATES_SQL: &str = concat!(
    "WITH sites AS MATERIALIZED (SELECT f.id, row_number() OVER (ORDER BY f.id) - 1 AS rank, f.counting_since, f.level = 'now' AS is_now, ",
    is_less!(),
    " AS is_less FROM feeds f WHERE f.user_id = :user AND f.level <> 'saved') SELECT id, feed_id, rank, is_now, is_less FROM (SELECT a.id, a.feed_id, s.rank, s.is_now, s.is_less, a.published_at, row_number() OVER (PARTITION BY a.feed_id ORDER BY a.published_at DESC, a.id DESC) AS place FROM sites s CROSS JOIN articles a ON a.feed_id = s.id LEFT JOIN read_articles r ON r.article_id = a.id WHERE a.published_at >= :start - 14 * 86400 AND (a.fetched_at < :start OR a.fetched_at <= s.counting_since) AND (r.article_id IS NULL OR r.opened_at >= :start) AND NOT EXISTS (SELECT 1 FROM filtered_articles x WHERE x.article_id = a.id)) WHERE place <= 30 ORDER BY feed_id, published_at DESC, id DESC"
);

const KEPT_SQL: &str = "SELECT a.id, a.feed_id FROM read_articles r JOIN articles a ON a.id = r.article_id JOIN feeds f ON f.id = a.feed_id WHERE f.user_id = :user AND f.level <> 'saved' AND r.opened_at >= :start - 600 AND r.opened_at < :start AND a.published_at >= :start - 14 * 86400 AND NOT EXISTS (SELECT 1 FROM filtered_articles x WHERE x.article_id = r.article_id) ORDER BY a.published_at DESC, a.id DESC LIMIT 30";

const CARDS_SQL: &str = "SELECT a.id, a.feed_id, f.title, f.url, v.version, a.title, a.published_at, substr(a.content, 1, 65536), r.article_id IS NOT NULL FROM articles a CROSS JOIN feeds f ON f.id = a.feed_id LEFT JOIN favicons v ON v.feed_id = f.id LEFT JOIN read_articles r ON r.article_id = a.id WHERE f.user_id = ?1 AND a.id IN (SELECT value FROM json_each(?2)) ORDER BY f.level = 'now' DESC, a.published_at DESC, a.id DESC";

const HAS_SHOWN_SITES_SQL: &str =
    "SELECT EXISTS (SELECT 1 FROM feeds WHERE user_id = ?1 AND level <> 'saved')";

pub struct Card {
    pub article_id: i64,
    pub feed_id: i64,
    pub feed_title: String,
    pub feed_url: String,
    pub icon_version: Option<i64>,
    pub title: String,
    pub published_at: i64,
    pub content: String,
    pub is_read: bool,
}

pub fn candidates(conn: &Connection, user_id: i64, start: i64) -> rusqlite::Result<Vec<Candidate>> {
    let mut statement = conn.prepare(CANDIDATES_SQL)?;
    let params = named_params! { ":user": user_id, ":start": start };
    let rows = statement.query_map(params, |row| {
        Ok(Candidate {
            article_id: row.get(0)?,
            feed_id: row.get(1)?,
            rank: row.get(2)?,
            is_now: row.get(3)?,
            is_less: row.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn kept(conn: &Connection, user_id: i64, start: i64) -> rusqlite::Result<Vec<Kept>> {
    let mut statement = conn.prepare(KEPT_SQL)?;
    let params = named_params! { ":user": user_id, ":start": start };
    let rows = statement.query_map(params, |row| {
        Ok(Kept {
            article_id: row.get(0)?,
            feed_id: row.get(1)?,
        })
    })?;
    rows.collect()
}

pub fn cards(conn: &Connection, user_id: i64, ids: &[i64]) -> rusqlite::Result<Vec<Card>> {
    let mut statement = conn.prepare(CARDS_SQL)?;
    let rows = statement.query_map(params![user_id, json_array(ids)], card_from_row)?;
    rows.collect()
}

pub fn has_shown_sites(conn: &Connection, user_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(HAS_SHOWN_SITES_SQL, [user_id], |row| row.get(0))
}

pub(super) fn json_array(ids: &[i64]) -> String {
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    format!("[{}]", ids.join(","))
}

fn card_from_row(row: &Row) -> rusqlite::Result<Card> {
    Ok(Card {
        article_id: row.get(0)?,
        feed_id: row.get(1)?,
        feed_title: row.get(2)?,
        feed_url: row.get(3)?,
        icon_version: row.get(4)?,
        title: row.get(5)?,
        published_at: row.get(6)?,
        content: row.get(7)?,
        is_read: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::favicons::{self, Icon};
    use crate::store::filters;
    use crate::store::read_marks;
    use crate::store::test_support::{add_feed, add_user, open};

    const START: i64 = 1_700_000_400;
    const URL: &str = "https://example.com/feed.xml";
    const OTHER_URL: &str = "https://other.example/feed.xml";

    fn add_article(conn: &Connection, feed: i64, key: &str) -> i64 {
        let article = NewArticle {
            dedup_key: key,
            title: key,
            url: None,
            published_at: START - 100,
            fetched_at: START - 100,
            content: "",
        };
        insert_new(conn, feed, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn candidate_ids(conn: &Connection, user: i64) -> Vec<i64> {
        candidates(conn, user, START)
            .unwrap()
            .iter()
            .map(|candidate| candidate.article_id)
            .collect()
    }

    #[test]
    fn candidates_and_cards_are_only_the_users_own() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = add_article(&conn, add_feed(&conn, alice, URL), "public");
        let bobs = add_article(&conn, add_feed(&conn, bob, URL), "secret");
        assert_eq!(candidate_ids(&conn, alice), [alices]);
        assert_eq!(candidate_ids(&conn, bob), [bobs]);
        let shown = cards(&conn, alice, &[alices, bobs]).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].article_id, alices);
    }

    #[test]
    fn candidates_of_a_site_are_newest_first_with_ties_by_id() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let ids: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|key| add_article(&conn, feed, key))
            .collect();
        assert_eq!(candidate_ids(&conn, user), [ids[2], ids[1], ids[0]]);
    }

    #[test]
    fn saved_feeds_give_no_candidates() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let shown = add_article(&conn, add_feed(&conn, user, URL), "shown");
        let saved = add_feed(&conn, user, OTHER_URL);
        add_article(&conn, saved, "saved");
        conn.execute("UPDATE feeds SET level = 'saved' WHERE id = ?1", [saved])
            .unwrap();
        assert_eq!(candidate_ids(&conn, user), [shown]);
    }

    fn ranks(conn: &Connection, user: i64) -> Vec<(i64, i64)> {
        candidates(conn, user, START)
            .unwrap()
            .iter()
            .map(|candidate| (candidate.feed_id, candidate.rank))
            .collect()
    }

    #[test]
    fn a_rank_counts_the_users_own_sites_that_are_not_saved() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let bobs = add_feed(&conn, bob, URL);
        add_article(&conn, bobs, "a");
        let saved = add_feed(&conn, alice, URL);
        set_level(&conn, saved, "saved");
        add_feed(&conn, alice, OTHER_URL);
        let shown = add_feed(&conn, alice, "https://third.example/feed.xml");
        add_article(&conn, shown, "a");
        assert_eq!(ranks(&conn, alice), [(shown, 1)]);
        assert_eq!(ranks(&conn, bob), [(bobs, 0)]);
    }

    #[test]
    fn cards_carry_the_favicon_version_and_the_users_read_mark() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices_feed = add_feed(&conn, alice, URL);
        let alices = add_article(&conn, alices_feed, "a");
        let bobs = add_article(&conn, add_feed(&conn, bob, URL), "a");
        let icon = Icon {
            content_type: "image/png",
            body: &[1],
        };
        favicons::store(&conn, alices_feed, icon, 9).unwrap();
        read_marks::open(&conn, alice, alices, 1).unwrap();
        let card = &cards(&conn, alice, &[alices]).unwrap()[0];
        assert_eq!(card.icon_version, Some(9));
        assert!(card.is_read);
        assert!(!cards(&conn, bob, &[bobs]).unwrap()[0].is_read);
    }

    #[test]
    fn cards_of_now_sites_come_first_and_each_part_is_newest_first() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let normal = add_feed(&conn, user, URL);
        let first_now = add_feed(&conn, user, OTHER_URL);
        let second_now = add_feed(&conn, user, "https://third.example/feed.xml");
        let less = add_feed(&conn, user, "https://fourth.example/feed.xml");
        set_level(&conn, first_now, "now");
        set_level(&conn, second_now, "now");
        set_level(&conn, less, "less");
        let post = |feed, age| add_dated(&conn, feed, START - age, START);
        let newest = post(normal, 1);
        let from_less = post(less, 2);
        let old = post(normal, 5);
        let now_new = post(first_now, 3);
        let now_read = post(second_now, 4);
        let now_old = post(first_now, 6);
        let now_tie = post(second_now, 6);
        read_marks::open(&conn, user, now_read, START).unwrap();
        let ids = [newest, from_less, old, now_new, now_read, now_old, now_tie];
        let shown: Vec<i64> = cards(&conn, user, &ids)
            .unwrap()
            .iter()
            .map(|card| card.article_id)
            .collect();
        assert_eq!(
            shown,
            [now_new, now_read, now_tie, now_old, newest, from_less, old]
        );
    }

    #[test]
    fn candidates_never_read_the_article_rows() {
        let conn = open();
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {CANDIDATES_SQL}"))
            .unwrap();
        let details: Vec<String> = statement
            .query_map(named_params! { ":user": 1, ":start": START }, |row| {
                row.get(3)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let plan = details.join("\n");
        let searched = "SEARCH a USING COVERING INDEX articles_by_feed_published (feed_id=? AND published_at>?)";
        assert!(plan.contains(searched), "{plan}");
        assert_eq!(plan.matches("SEARCH a ").count(), 1, "{plan}");
        assert!(!plan.contains("SCAN a"), "{plan}");
        assert!(plan.contains(MATCH_PROBE), "{plan}");
    }

    const MATCH_PROBE: &str = "USING PRIMARY KEY (article_id=?)";

    #[test]
    fn kept_articles_probe_the_matches_by_article() {
        let conn = open();
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {KEPT_SQL}"))
            .unwrap();
        let details: Vec<String> = statement
            .query_map(named_params! { ":user": 1, ":start": START }, |row| {
                row.get(3)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let plan = details.join("\n");
        assert!(plan.contains(MATCH_PROBE), "{plan}");
    }

    fn filter(conn: &mut Connection, user: i64, raw: &str) {
        let added = filters::add(conn, user, raw).unwrap();
        assert_eq!(added, filters::AddOutcome::Added);
    }

    #[test]
    fn a_filtered_article_is_not_a_candidate_until_its_rule_is_deleted() {
        let mut conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let shown = add_article(&conn, feed, "stable");
        let hidden = add_article(&conn, feed, "beta");
        filter(&mut conn, user, "title:beta");
        assert_eq!(candidate_ids(&conn, user), [shown]);
        let rule = filters::find(&conn, user, "title:beta").unwrap().unwrap();
        filters::delete(&mut conn, user, rule.id).unwrap();
        assert_eq!(candidate_ids(&conn, user), [hidden, shown]);
    }

    #[test]
    fn an_article_matched_by_two_rules_is_not_a_candidate() {
        let mut conn = open();
        let user = add_user(&conn, "alice");
        add_article(&conn, add_feed(&conn, user, URL), "beta");
        filter(&mut conn, user, "beta");
        filter(&mut conn, user, "title:beta");
        assert!(candidate_ids(&conn, user).is_empty());
    }

    #[test]
    fn a_filtered_article_read_in_the_batch_before_is_not_kept() {
        let mut conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let shown = add_article(&conn, feed, "stable");
        let hidden = add_article(&conn, feed, "beta");
        for article in [shown, hidden] {
            read_marks::open(&conn, user, article, START - 1).unwrap();
        }
        filter(&mut conn, user, "title:beta");
        assert_eq!(kept_ids(&conn, user), [shown]);
    }

    #[test]
    fn a_filtered_article_read_during_the_batch_leaves_at_once() {
        let mut conn = open();
        let user = add_user(&conn, "alice");
        let article = add_article(&conn, add_feed(&conn, user, URL), "beta");
        read_marks::open(&conn, user, article, START + 1).unwrap();
        filter(&mut conn, user, "beta");
        assert!(candidate_ids(&conn, user).is_empty());
    }

    #[test]
    fn the_30_articles_of_a_site_are_counted_after_filtering() {
        let mut conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let newest_first: Vec<i64> = (0..40)
            .map(|age| add_dated(&conn, feed, START - 100 - age, START - 100))
            .collect();
        for age in 0..5 {
            let title = format!("title:{}-", START - 100 - age);
            filter(&mut conn, user, &title);
        }
        assert_eq!(candidate_ids(&conn, user), newest_first[5..35]);
    }

    const DAY: i64 = 86_400;
    const SHOWN_WINDOW: i64 = 14 * DAY;
    const AUTO_WINDOW: i64 = 28 * DAY;
    const AROUND: [i64; 3] = [-1, 0, 1];

    fn add_dated(conn: &Connection, feed: i64, published_at: i64, fetched_at: i64) -> i64 {
        let key = format!("{published_at}-{fetched_at}");
        let article = NewArticle {
            dedup_key: &key,
            title: &key,
            url: None,
            published_at,
            fetched_at,
            content: "",
        };
        insert_new(conn, feed, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn set_counting_since(conn: &Connection, feed: i64, since: Option<i64>) {
        conn.execute(
            "UPDATE feeds SET counting_since = ?2 WHERE id = ?1",
            params![feed, since],
        )
        .unwrap();
    }

    fn set_level(conn: &Connection, feed: i64, level: &str) {
        conn.execute(
            "UPDATE feeds SET level = ?2 WHERE id = ?1",
            params![feed, level],
        )
        .unwrap();
    }

    fn lone_site(level: &str, since: Option<i64>) -> (Connection, i64, i64) {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        set_level(&conn, feed, level);
        set_counting_since(&conn, feed, since);
        add_dated(&conn, feed, START - 100, START - 100);
        (conn, user, feed)
    }

    fn kept_ids(conn: &Connection, user: i64) -> Vec<i64> {
        kept(conn, user, START)
            .unwrap()
            .iter()
            .map(|kept| kept.article_id)
            .collect()
    }

    fn only_is_less(conn: &Connection, user: i64) -> bool {
        let found = candidates(conn, user, START).unwrap();
        assert_eq!(found.len(), 1);
        found[0].is_less
    }

    #[test]
    fn candidates_were_published_within_14_days_of_the_batch() {
        for (offset, shown) in AROUND.into_iter().zip([false, true, true]) {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = add_feed(&conn, user, URL);
            add_dated(&conn, feed, START - SHOWN_WINDOW + offset, START - 100);
            assert_eq!(candidate_ids(&conn, user).len() == 1, shown, "{offset}");
        }
    }

    #[test]
    fn candidates_were_fetched_before_the_batch_started() {
        for (offset, shown) in AROUND.into_iter().zip([true, false, false]) {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = add_feed(&conn, user, URL);
            set_counting_since(&conn, feed, Some(START - DAY));
            add_dated(&conn, feed, START - 100, START + offset);
            assert_eq!(candidate_ids(&conn, user).len() == 1, shown, "{offset}");
        }
    }

    #[test]
    fn the_first_fetch_of_a_site_shows_at_once_but_a_later_one_waits() {
        let first_fetch = START + 100;
        for (offset, shown) in AROUND.into_iter().zip([true, true, false]) {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = add_feed(&conn, user, URL);
            set_counting_since(&conn, feed, Some(first_fetch));
            add_dated(&conn, feed, START - 100, first_fetch + offset);
            assert_eq!(candidate_ids(&conn, user).len() == 1, shown, "{offset}");
        }
    }

    #[test]
    fn an_article_read_before_the_batch_is_no_longer_a_candidate() {
        for (offset, shown) in AROUND.into_iter().zip([false, true, true]) {
            let (conn, user, _) = lone_site("normal", None);
            let article = candidate_ids(&conn, user)[0];
            read_marks::open(&conn, user, article, START + offset).unwrap();
            assert_eq!(candidate_ids(&conn, user).len() == 1, shown, "{offset}");
        }
    }

    #[test]
    fn reading_and_fetching_during_a_batch_change_neither_candidates_nor_is_less() {
        let (conn, user, feed) = lone_site("auto", Some(START - AUTO_WINDOW - DAY));
        let before = candidate_ids(&conn, user);
        assert!(only_is_less(&conn, user));
        read_marks::open(&conn, user, before[0], START + 1).unwrap();
        add_dated(&conn, feed, START - 50, START + 1);
        assert_eq!(candidate_ids(&conn, user), before);
        assert!(only_is_less(&conn, user));
    }

    #[test]
    fn an_automatic_site_turns_less_from_28_days_after_it_started_counting() {
        for (offset, less) in AROUND.into_iter().zip([true, true, false]) {
            let (conn, user, _) = lone_site("auto", Some(START - AUTO_WINDOW + offset));
            assert_eq!(only_is_less(&conn, user), less, "{offset}");
        }
    }

    #[test]
    fn a_site_that_never_started_counting_is_not_less() {
        let (conn, user, _) = lone_site("auto", None);
        assert!(!only_is_less(&conn, user));
    }

    #[test]
    fn only_opening_an_article_published_in_the_last_28_days_keeps_a_site_normal() {
        for (offset, less) in AROUND.into_iter().zip([true, false, false]) {
            let (conn, user, feed) = lone_site("auto", Some(START - 2 * AUTO_WINDOW));
            let opened = add_dated(&conn, feed, START - AUTO_WINDOW + offset, START - DAY);
            read_marks::open(&conn, user, opened, START - DAY).unwrap();
            assert_eq!(only_is_less(&conn, user), less, "{offset}");
        }
    }

    #[test]
    fn opening_an_article_changes_is_less_only_from_the_next_batch() {
        for (offset, less) in AROUND.into_iter().zip([false, true, true]) {
            let (conn, user, feed) = lone_site("auto", Some(START - 2 * AUTO_WINDOW));
            let opened = add_dated(&conn, feed, START - SHOWN_WINDOW - DAY, START - DAY);
            read_marks::open(&conn, user, opened, START + offset).unwrap();
            assert_eq!(only_is_less(&conn, user), less, "{offset}");
        }
    }

    #[test]
    fn a_chosen_level_decides_whether_a_site_is_less_or_immediate() {
        for (level, expected) in [
            ("now", (true, false)),
            ("normal", (false, false)),
            ("less", (false, true)),
        ] {
            let (conn, user, _) = lone_site(level, Some(START - 2 * AUTO_WINDOW));
            let found = candidates(&conn, user, START).unwrap();
            assert_eq!((found[0].is_now, found[0].is_less), expected, "{level}");
        }
    }

    #[test]
    fn kept_articles_were_read_during_the_batch_before() {
        for (read_at, stays) in [
            (START - 601, false),
            (START - 600, true),
            (START - 599, true),
            (START - 1, true),
            (START, false),
            (START + 1, false),
            (0, false),
        ] {
            let (conn, user, _) = lone_site("normal", None);
            let article = candidate_ids(&conn, user)[0];
            read_marks::open(&conn, user, article, read_at).unwrap();
            assert_eq!(kept_ids(&conn, user).len() == 1, stays, "{read_at}");
        }
    }

    #[test]
    fn kept_articles_were_published_within_14_days_of_the_batch() {
        for (offset, stays) in AROUND.into_iter().zip([false, true, true]) {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = add_feed(&conn, user, URL);
            let article = add_dated(&conn, feed, START - SHOWN_WINDOW + offset, START - DAY);
            read_marks::open(&conn, user, article, START - 1).unwrap();
            assert_eq!(kept_ids(&conn, user).len() == 1, stays, "{offset}");
        }
    }

    #[test]
    fn saved_sites_and_other_users_keep_nothing() {
        let (conn, alice, feed) = lone_site("normal", None);
        let bob = add_user(&conn, "bob");
        let article = candidate_ids(&conn, alice)[0];
        read_marks::open(&conn, alice, article, START - 1).unwrap();
        assert_eq!(kept_ids(&conn, alice), [article]);
        assert!(kept_ids(&conn, bob).is_empty());
        set_level(&conn, feed, "saved");
        assert!(kept_ids(&conn, alice).is_empty());
    }

    #[test]
    fn only_the_users_own_sites_that_are_not_saved_are_shown_sites() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        add_feed(&conn, bob, URL);
        assert!(!has_shown_sites(&conn, alice).unwrap());
        let saved = add_feed(&conn, alice, URL);
        set_level(&conn, saved, "saved");
        assert!(!has_shown_sites(&conn, alice).unwrap());
        add_feed(&conn, alice, OTHER_URL);
        assert!(has_shown_sites(&conn, alice).unwrap());
    }

    #[test]
    fn a_site_gives_its_30_newest_unread_articles() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let newest_first: Vec<i64> = (0..35)
            .map(|age| add_dated(&conn, feed, START - 100 - age, START - 100))
            .collect();
        assert_eq!(candidate_ids(&conn, user), newest_first[..30]);
    }

    #[test]
    fn of_35_articles_with_one_date_the_30_highest_ids_are_candidates() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let mut ids: Vec<i64> = (0..35)
            .map(|key| add_article(&conn, feed, &key.to_string()))
            .collect();
        ids.reverse();
        assert_eq!(candidate_ids(&conn, user), ids[..30]);
    }

    #[test]
    fn each_site_has_its_own_30_articles() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let mut newest = Vec::new();
        for url in [URL, OTHER_URL] {
            let feed = add_feed(&conn, user, url);
            let ids: Vec<i64> = (0..35)
                .map(|age| add_dated(&conn, feed, START - 100 - age, START - 100))
                .collect();
            newest.extend_from_slice(&ids[..30]);
        }
        assert_eq!(candidate_ids(&conn, user), newest);
    }

    #[test]
    fn a_card_reads_only_the_first_65536_characters_of_content() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, user, URL);
        let content = "字".repeat(65_535) + "尾多";
        let article = NewArticle {
            dedup_key: "long",
            title: "long",
            url: None,
            published_at: START - 100,
            fetched_at: START - 100,
            content: &content,
        };
        insert_new(&conn, feed, &article).unwrap();
        let shown = cards(&conn, user, &[conn.last_insert_rowid()]).unwrap();
        assert_eq!(shown[0].content.chars().count(), 65_536);
        assert!(shown[0].content.ends_with("字尾"));
    }
}
