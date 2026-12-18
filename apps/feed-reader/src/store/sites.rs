use crate::frequency::Day;
use rusqlite::{Connection, OptionalExtension, params};

const REFRESH_FREQUENCIES_SQL: &str = "WITH stale AS MATERIALIZED (SELECT s.feed_id AS id, (SELECT count(*) FROM (SELECT 1 FROM articles a WHERE a.feed_id = s.feed_id AND a.published_at >= ?3 AND a.published_at < ?4 LIMIT 31)) AS recent FROM subscriptions s JOIN feeds f ON f.id = s.feed_id WHERE s.user_id = ?1 AND f.frequency_day IS NOT ?2 AND f.fetch_status <> 'pending') UPDATE feeds SET frequency = CASE WHEN stale.recent <= 4 THEN 'occasional' WHEN stale.recent <= 30 THEN 'regular' ELSE 'frequent' END, frequency_day = ?2 FROM stale WHERE feeds.id = stale.id";

const LIST_SQL: &str = "SELECT f.id, f.title, f.url, f.frequency, v.version FROM subscriptions s JOIN feeds f ON f.id = s.feed_id LEFT JOIN favicons v ON v.feed_id = f.id WHERE s.user_id = ?1";

const FIND_SQL: &str = "SELECT f.id, f.title, f.url, f.site_url, v.version FROM subscriptions s JOIN feeds f ON f.id = s.feed_id LEFT JOIN favicons v ON v.feed_id = f.id WHERE s.user_id = ?1 AND s.feed_id = ?2";

pub struct Site {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub site_url: String,
    pub icon_version: Option<i64>,
}

pub struct HomeSite {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub frequency: Option<String>,
    pub icon_version: Option<i64>,
}

pub fn refresh_frequencies(
    conn: &Connection,
    user_id: i64,
    today: &Day,
) -> rusqlite::Result<usize> {
    conn.execute(
        REFRESH_FREQUENCIES_SQL,
        params![user_id, today.number, today.window_start, today.window_end],
    )
}

pub fn list_for_user(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<HomeSite>> {
    let mut statement = conn.prepare(LIST_SQL)?;
    let rows = statement.query_map([user_id], |row| {
        Ok(HomeSite {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            frequency: row.get(3)?,
            icon_version: row.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn find_for_user(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
) -> rusqlite::Result<Option<Site>> {
    conn.query_row(FIND_SQL, params![user_id, feed_id], |row| {
        Ok(Site {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            site_url: row.get(3)?,
            icon_version: row.get(4)?,
        })
    })
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frequency;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::favicons::{self, Icon};
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};

    const DAY: i64 = 86_400;
    const DAY_NUMBER: i64 = 19_675;

    fn day(number: i64) -> Day {
        frequency::today(number * DAY)
    }

    fn ok_feed(conn: &Connection, url: &str) -> i64 {
        let feed = add_feed(conn, url);
        conn.execute("UPDATE feeds SET fetch_status = 'ok' WHERE id = ?1", [feed])
            .unwrap();
        feed
    }

    fn add_posts(conn: &Connection, feed: i64, count: i64, published_at: i64) {
        for number in 0..count {
            let key = format!("{published_at}-{number}");
            let article = NewArticle {
                dedup_key: &key,
                title: &key,
                url: None,
                published_at,
                content: "",
            };
            insert_new(conn, feed, &article).unwrap();
        }
    }

    fn stored(conn: &Connection, feed: i64) -> (Option<String>, Option<i64>) {
        conn.query_row(
            "SELECT frequency, frequency_day FROM feeds WHERE id = ?1",
            [feed],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    fn stored_group(conn: &Connection, feed: i64) -> Option<String> {
        stored(conn, feed).0
    }

    fn feed_with_posts(conn: &Connection, user: i64, count: i64, published_at: i64) -> i64 {
        let feed = ok_feed(conn, "https://example.com/feed.xml");
        subscribe(conn, user, feed, 0).unwrap();
        add_posts(conn, feed, count, published_at);
        feed
    }

    #[test]
    fn subscriber_finds_the_site_with_its_fields() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, user, feed, 0).unwrap();
        let site = find_for_user(&conn, user, feed).unwrap().unwrap();
        assert_eq!(site.id, feed);
        assert_eq!(site.title, "Feed");
        assert_eq!(site.url, "https://example.com/feed.xml");
        assert_eq!(site.site_url, "https://example.com/");
        assert_eq!(site.icon_version, None);
    }

    #[test]
    fn site_carries_the_favicon_version_when_one_is_stored() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, user, feed, 0).unwrap();
        let icon = Icon {
            content_type: "image/png",
            body: &[1, 2, 3],
        };
        favicons::store(&conn, feed, icon, 42).unwrap();
        let site = find_for_user(&conn, user, feed).unwrap().unwrap();
        assert_eq!(site.icon_version, Some(42));
    }

    #[test]
    fn only_subscribers_find_a_site() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let feed = add_feed(&conn, "https://example.com/feed.xml");
        subscribe(&conn, alice, feed, 0).unwrap();
        assert!(find_for_user(&conn, bob, feed).unwrap().is_none());
        assert!(find_for_user(&conn, alice, feed + 1).unwrap().is_none());
        assert!(find_for_user(&conn, alice, -1).unwrap().is_none());
    }

    #[test]
    fn counts_map_to_groups_at_the_thresholds() {
        let expected = [
            (0, "occasional"),
            (4, "occasional"),
            (5, "regular"),
            (30, "regular"),
            (31, "frequent"),
            (100, "frequent"),
        ];
        for (count, group) in expected {
            let conn = open();
            let user = add_user(&conn, "alice");
            let today = day(DAY_NUMBER);
            let feed = feed_with_posts(&conn, user, count, today.window_start + 1);
            refresh_frequencies(&conn, user, &today).unwrap();
            let found = stored(&conn, feed);
            assert_eq!(found, (Some(group.to_owned()), Some(DAY_NUMBER)), "{count}");
        }
    }

    #[test]
    fn window_includes_its_start_and_excludes_its_end() {
        let today = day(DAY_NUMBER);
        let middle = today.window_start + 10 * DAY;
        let cases = [
            (today.window_start, "regular"),
            (today.window_start - 1, "occasional"),
            (today.window_end - 1, "regular"),
            (today.window_end, "occasional"),
        ];
        for (edge, group) in cases {
            let conn = open();
            let user = add_user(&conn, "alice");
            let feed = feed_with_posts(&conn, user, 4, middle);
            add_posts(&conn, feed, 1, edge);
            refresh_frequencies(&conn, user, &today).unwrap();
            assert_eq!(stored_group(&conn, feed).as_deref(), Some(group), "{edge}");
        }
    }

    #[test]
    fn first_refresh_of_a_day_writes_each_stale_feed_once() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let first = ok_feed(&conn, "https://one.example/feed.xml");
        let second = ok_feed(&conn, "https://two.example/feed.xml");
        subscribe(&conn, user, first, 0).unwrap();
        subscribe(&conn, user, second, 0).unwrap();
        let today = day(DAY_NUMBER);
        assert_eq!(refresh_frequencies(&conn, user, &today).unwrap(), 2);
        let settled = conn.total_changes();
        assert_eq!(refresh_frequencies(&conn, user, &today).unwrap(), 0);
        assert_eq!(conn.total_changes(), settled);
    }

    #[test]
    fn a_new_day_stores_the_day_even_when_the_group_stays_the_same() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let feed = feed_with_posts(&conn, user, 1, day(DAY_NUMBER).window_start + DAY);
        refresh_frequencies(&conn, user, &day(DAY_NUMBER)).unwrap();
        let before = conn.total_changes();
        assert_eq!(
            refresh_frequencies(&conn, user, &day(DAY_NUMBER + 1)).unwrap(),
            1
        );
        assert!(conn.total_changes() > before);
        let expected = (Some("occasional".to_owned()), Some(DAY_NUMBER + 1));
        assert_eq!(stored(&conn, feed), expected);
    }

    #[test]
    fn group_does_not_change_within_a_day_after_new_articles_arrive() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let today = day(DAY_NUMBER);
        let feed = feed_with_posts(&conn, user, 4, today.window_end - DAY);
        refresh_frequencies(&conn, user, &today).unwrap();
        add_posts(&conn, feed, 40, today.window_end - 2 * DAY);
        assert_eq!(refresh_frequencies(&conn, user, &today).unwrap(), 0);
        assert_eq!(stored_group(&conn, feed).as_deref(), Some("occasional"));
        refresh_frequencies(&conn, user, &day(DAY_NUMBER + 1)).unwrap();
        assert_eq!(stored_group(&conn, feed).as_deref(), Some("frequent"));
    }

    #[test]
    fn feeds_the_user_does_not_subscribe_to_are_untouched() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = ok_feed(&conn, "https://alice.example/feed.xml");
        let bobs = ok_feed(&conn, "https://bob.example/feed.xml");
        subscribe(&conn, alice, alices, 0).unwrap();
        subscribe(&conn, bob, bobs, 0).unwrap();
        assert_eq!(
            refresh_frequencies(&conn, alice, &day(DAY_NUMBER)).unwrap(),
            1
        );
        assert_eq!(stored(&conn, bobs), (None, None));
        assert_eq!(stored(&conn, alices).1, Some(DAY_NUMBER));
    }

    #[test]
    fn a_feed_subscribed_mid_day_is_computed_on_the_next_refresh() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let early = ok_feed(&conn, "https://early.example/feed.xml");
        subscribe(&conn, user, early, 0).unwrap();
        let today = day(DAY_NUMBER);
        refresh_frequencies(&conn, user, &today).unwrap();
        let late = ok_feed(&conn, "https://late.example/feed.xml");
        subscribe(&conn, user, late, 0).unwrap();
        assert_eq!(refresh_frequencies(&conn, user, &today).unwrap(), 1);
        assert_eq!(stored(&conn, late).1, Some(DAY_NUMBER));
    }

    #[test]
    fn pending_feeds_are_skipped_and_failed_feeds_are_computed() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let pending = add_feed(&conn, "https://pending.example/feed.xml");
        let failed = add_feed(&conn, "https://failed.example/feed.xml");
        conn.execute(
            "UPDATE feeds SET fetch_status = 'failed' WHERE id = ?1",
            [failed],
        )
        .unwrap();
        subscribe(&conn, user, pending, 0).unwrap();
        subscribe(&conn, user, failed, 0).unwrap();
        assert_eq!(
            refresh_frequencies(&conn, user, &day(DAY_NUMBER)).unwrap(),
            1
        );
        assert_eq!(stored(&conn, pending), (None, None));
        assert_eq!(stored_group(&conn, failed).as_deref(), Some("occasional"));
    }

    #[test]
    fn refresh_counts_each_feeds_own_articles() {
        let conn = open();
        let user = add_user(&conn, "alice");
        let today = day(DAY_NUMBER);
        let busy = feed_with_posts(&conn, user, 31, today.window_start + DAY);
        let quiet = ok_feed(&conn, "https://quiet.example/feed.xml");
        subscribe(&conn, user, quiet, 0).unwrap();
        add_posts(&conn, quiet, 2, today.window_start + DAY);
        refresh_frequencies(&conn, user, &today).unwrap();
        assert_eq!(stored_group(&conn, busy).as_deref(), Some("frequent"));
        assert_eq!(stored_group(&conn, quiet).as_deref(), Some("occasional"));
    }

    #[test]
    fn refresh_materializes_one_count_per_feed_using_the_feed_index() {
        let conn = open();
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {REFRESH_FREQUENCIES_SQL}"))
            .unwrap();
        let details: Vec<String> = statement
            .query_map(params![1, 2, 3, 4], |row| row.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let plan = details.join("\n");
        assert!(plan.contains("MATERIALIZE"), "{plan}");
        assert_eq!(
            plan.matches("CORRELATED SCALAR SUBQUERY").count(),
            1,
            "{plan}"
        );
        assert!(plan.contains("articles_by_feed_published"), "{plan}");
    }

    #[test]
    fn home_lists_the_users_sites_with_stored_group_and_icon() {
        let conn = open();
        let alice = add_user(&conn, "alice");
        let bob = add_user(&conn, "bob");
        let alices = ok_feed(&conn, "https://alice.example/feed.xml");
        let bobs = ok_feed(&conn, "https://bob.example/feed.xml");
        subscribe(&conn, alice, alices, 0).unwrap();
        subscribe(&conn, bob, bobs, 0).unwrap();
        let icon = Icon {
            content_type: "image/png",
            body: &[1],
        };
        favicons::store(&conn, alices, icon, 9).unwrap();
        let before = list_for_user(&conn, alice).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, alices);
        assert_eq!(before[0].title, "Feed");
        assert_eq!(before[0].url, "https://alice.example/feed.xml");
        assert_eq!(before[0].frequency, None);
        assert_eq!(before[0].icon_version, Some(9));
        refresh_frequencies(&conn, alice, &day(DAY_NUMBER)).unwrap();
        let after = list_for_user(&conn, alice).unwrap();
        assert_eq!(after[0].frequency.as_deref(), Some("occasional"));
        assert!(
            list_for_user(&conn, add_user(&conn, "carol"))
                .unwrap()
                .is_empty()
        );
    }
}
