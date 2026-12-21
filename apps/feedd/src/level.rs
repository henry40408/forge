use crate::store::articles::LatestPost;
use crate::store::sites::HomeSite;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Now,
    Weekly,
    Saved,
}

impl Level {
    pub fn parse(stored: &str) -> Option<Level> {
        match stored {
            "now" => Some(Level::Now),
            "weekly" => Some(Level::Weekly),
            "saved" => Some(Level::Saved),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Now => "now",
            Level::Weekly => "weekly",
            Level::Saved => "saved",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Now => "立刻顯示",
            Level::Weekly => "每週顯示",
            Level::Saved => "只收藏",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Auto,
    Manual(Level),
}

impl Choice {
    pub const ALL: [Choice; 4] = [
        Choice::Auto,
        Choice::Manual(Level::Now),
        Choice::Manual(Level::Weekly),
        Choice::Manual(Level::Saved),
    ];

    pub fn parse(value: &str) -> Option<Choice> {
        Choice::ALL
            .into_iter()
            .find(|choice| choice.value() == value)
    }

    pub fn current(level: Level, is_manual: bool) -> Choice {
        if is_manual {
            return Choice::Manual(level);
        }
        Choice::Auto
    }

    pub fn value(self) -> &'static str {
        match self {
            Choice::Auto => "auto",
            Choice::Manual(level) => level.as_str(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Choice::Auto => "自動",
            Choice::Manual(level) => level.label(),
        }
    }
}

impl FromSql for Level {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let stored = value.as_str()?;
        Level::parse(stored).ok_or_else(|| FromSqlError::Other(format!("level {stored}").into()))
    }
}

impl ToSql for Level {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

pub struct Group {
    pub level: Level,
    pub sites: Vec<GroupedSite>,
}

pub struct GroupedSite {
    pub site: HomeSite,
    pub posts: Vec<LatestPost>,
}

impl GroupedSite {
    fn latest_published_at(&self) -> Option<i64> {
        self.posts.first().map(|post| post.published_at)
    }
}

pub fn group(sites: Vec<HomeSite>, posts: Vec<LatestPost>) -> Vec<Group> {
    let mut posts_by_feed = posts_by_feed(posts);
    let mut entries: Vec<GroupedSite> = sites
        .into_iter()
        .map(|site| {
            let posts = posts_by_feed.remove(&site.id).unwrap_or_default();
            GroupedSite { site, posts }
        })
        .collect();
    entries.sort_by_key(|entry| Reverse((entry.latest_published_at(), entry.site.id)));
    bucket(entries)
}

fn posts_by_feed(posts: Vec<LatestPost>) -> HashMap<i64, Vec<LatestPost>> {
    let mut by_feed: HashMap<i64, Vec<LatestPost>> = HashMap::new();
    for post in posts {
        by_feed.entry(post.feed_id).or_default().push(post);
    }
    for feed_posts in by_feed.values_mut() {
        feed_posts.sort_by_key(|post| Reverse((post.published_at, post.id)));
    }
    by_feed
}

fn bucket(entries: Vec<GroupedSite>) -> Vec<Group> {
    let mut buckets: BTreeMap<Level, Vec<GroupedSite>> = BTreeMap::new();
    for entry in entries {
        buckets.entry(entry.site.level).or_default().push(entry);
    }
    buckets
        .into_iter()
        .map(|(level, sites)| Group { level, sites })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn site(id: i64, level: Level) -> HomeSite {
        HomeSite {
            id,
            title: format!("site-{id}"),
            url: format!("https://example.com/{id}.xml"),
            level,
            icon_version: None,
            has_held: false,
        }
    }

    fn post(id: i64, feed_id: i64, published_at: i64) -> LatestPost {
        LatestPost {
            id,
            feed_id,
            title: format!("post-{id}"),
            published_at,
            is_read: false,
        }
    }

    fn layout(groups: &[Group]) -> Vec<(Level, Vec<i64>)> {
        groups
            .iter()
            .map(|group| {
                let ids = group.sites.iter().map(|entry| entry.site.id).collect();
                (group.level, ids)
            })
            .collect()
    }

    fn stored_level(sql: &str) -> rusqlite::Result<Level> {
        let conn = Connection::open_in_memory().unwrap();
        conn.query_row(sql, [], |row| row.get(0))
    }

    #[test]
    fn stored_levels_are_parsed_and_unknown_ones_are_not() {
        assert_eq!(Level::parse("now"), Some(Level::Now));
        assert_eq!(Level::parse("weekly"), Some(Level::Weekly));
        assert_eq!(Level::parse("saved"), Some(Level::Saved));
        assert_eq!(Level::parse("daily"), None);
        assert_eq!(Level::parse(""), None);
        assert_eq!(Level::parse("auto"), None);
    }

    #[test]
    fn levels_round_trip_through_their_stored_text() {
        for level in [Level::Now, Level::Weekly, Level::Saved] {
            assert_eq!(Level::parse(level.as_str()), Some(level));
            let conn = Connection::open_in_memory().unwrap();
            let stored: Level = conn
                .query_row("SELECT ?1", [level], |row| row.get(0))
                .unwrap();
            assert_eq!(stored, level);
        }
    }

    #[test]
    fn levels_read_from_a_row_and_unknown_values_fail() {
        assert_eq!(stored_level("SELECT 'weekly'").unwrap(), Level::Weekly);
        assert!(stored_level("SELECT 'daily'").is_err());
        assert!(stored_level("SELECT 3").is_err());
    }

    #[test]
    fn levels_are_labelled_for_the_page() {
        assert_eq!(Level::Now.label(), "立刻顯示");
        assert_eq!(Level::Weekly.label(), "每週顯示");
        assert_eq!(Level::Saved.label(), "只收藏");
    }

    #[test]
    fn choices_come_in_page_order_with_their_form_values() {
        let shown: Vec<(&str, &str)> = Choice::ALL
            .iter()
            .map(|choice| (choice.value(), choice.label()))
            .collect();
        assert_eq!(
            shown,
            [
                ("auto", "自動"),
                ("now", "立刻顯示"),
                ("weekly", "每週顯示"),
                ("saved", "只收藏"),
            ]
        );
    }

    #[test]
    fn every_choice_parses_from_its_form_value_and_nothing_else_does() {
        for choice in Choice::ALL {
            assert_eq!(Choice::parse(choice.value()), Some(choice));
        }
        for unknown in ["", "Auto", "daily", " now", "now ", "自動", "manual"] {
            assert_eq!(Choice::parse(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn the_current_choice_is_auto_unless_the_level_was_set_by_hand() {
        for level in [Level::Now, Level::Weekly, Level::Saved] {
            assert_eq!(Choice::current(level, false), Choice::Auto);
            assert_eq!(Choice::current(level, true), Choice::Manual(level));
        }
    }

    #[test]
    fn groups_come_in_order_and_empty_groups_are_omitted() {
        let sites = vec![
            site(1, Level::Weekly),
            site(2, Level::Now),
            site(3, Level::Now),
        ];
        let groups = group(sites, Vec::new());
        assert_eq!(
            layout(&groups),
            [(Level::Now, vec![3, 2]), (Level::Weekly, vec![1])]
        );
        assert!(group(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn newer_last_post_comes_first_and_sites_without_posts_come_last() {
        let sites = vec![
            site(1, Level::Weekly),
            site(2, Level::Weekly),
            site(3, Level::Weekly),
            site(4, Level::Weekly),
        ];
        let posts = vec![post(10, 1, 100), post(11, 3, 300), post(12, 4, 200)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Level::Weekly, vec![3, 4, 1, 2])]);
    }

    #[test]
    fn ties_are_broken_by_newest_feed_id_first() {
        let sites = vec![
            site(1, Level::Now),
            site(2, Level::Now),
            site(3, Level::Now),
            site(4, Level::Now),
        ];
        let posts = vec![post(10, 1, 100), post(11, 2, 100)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Level::Now, vec![2, 1, 4, 3])]);
    }

    #[test]
    fn site_position_follows_its_newest_post_not_the_order_given() {
        let sites = vec![site(1, Level::Now), site(2, Level::Now)];
        let posts = vec![post(10, 1, 50), post(11, 1, 400), post(12, 2, 300)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Level::Now, vec![1, 2])]);
    }

    #[test]
    fn posts_of_a_site_are_newest_first_with_ties_by_id() {
        let sites = vec![site(1, Level::Now)];
        let posts = vec![post(1, 1, 10), post(3, 1, 20), post(2, 1, 20)];
        let groups = group(sites, posts);
        let ids: Vec<i64> = groups[0].sites[0].posts.iter().map(|p| p.id).collect();
        assert_eq!(ids, [3, 2, 1]);
    }

    #[test]
    fn posts_stay_with_their_own_site() {
        let sites = vec![site(1, Level::Now), site(2, Level::Now)];
        let posts = vec![post(10, 1, 10), post(11, 2, 20), post(12, 2, 30)];
        let groups = group(sites, posts);
        let counts: Vec<(i64, usize)> = groups[0]
            .sites
            .iter()
            .map(|entry| (entry.site.id, entry.posts.len()))
            .collect();
        assert_eq!(counts, [(2, 2), (1, 1)]);
    }
}
