use crate::store::articles::LatestPost;
use crate::store::sites::HomeSite;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

const SECONDS_PER_DAY: i64 = 86_400;
const WINDOW_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Frequency {
    Occasional,
    Regular,
    Frequent,
}

pub struct Day {
    pub number: i64,
    pub window_start: i64,
    pub window_end: i64,
}

pub struct Group {
    pub frequency: Frequency,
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

pub fn today(now: i64) -> Day {
    let number = now.div_euclid(SECONDS_PER_DAY);
    let window_end = number * SECONDS_PER_DAY;
    Day {
        number,
        window_start: window_end - WINDOW_DAYS * SECONDS_PER_DAY,
        window_end,
    }
}

pub fn parse(stored: Option<&str>) -> Frequency {
    match stored {
        Some("regular") => Frequency::Regular,
        Some("frequent") => Frequency::Frequent,
        _ => Frequency::Occasional,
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
    let mut buckets: BTreeMap<Frequency, Vec<GroupedSite>> = BTreeMap::new();
    for entry in entries {
        let frequency = parse(entry.site.frequency.as_deref());
        buckets.entry(frequency).or_default().push(entry);
    }
    buckets
        .into_iter()
        .map(|(frequency, sites)| Group { frequency, sites })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = SECONDS_PER_DAY;

    fn site(id: i64, frequency: Option<&str>) -> HomeSite {
        HomeSite {
            id,
            title: format!("site-{id}"),
            url: format!("https://example.com/{id}.xml"),
            frequency: frequency.map(Into::into),
            icon_version: None,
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

    fn layout(groups: &[Group]) -> Vec<(Frequency, Vec<i64>)> {
        groups
            .iter()
            .map(|group| {
                let ids = group.sites.iter().map(|entry| entry.site.id).collect();
                (group.frequency, ids)
            })
            .collect()
    }

    #[test]
    fn today_starts_at_utc_midnight_and_looks_back_thirty_days() {
        let day = today(5 * DAY + 3600);
        assert_eq!(day.number, 5);
        assert_eq!(day.window_end, 5 * DAY);
        assert_eq!(day.window_start, 5 * DAY - 30 * DAY);
    }

    #[test]
    fn today_changes_exactly_at_utc_midnight() {
        assert_eq!(today(5 * DAY - 1).number, 4);
        assert_eq!(today(5 * DAY).number, 5);
        assert_eq!(today(6 * DAY - 1).number, 5);
    }

    #[test]
    fn today_rounds_negative_times_toward_the_past() {
        let day = today(-1);
        assert_eq!(day.number, -1);
        assert_eq!(day.window_end, -DAY);
        assert_eq!(today(-DAY).number, -1);
        assert_eq!(today(-DAY - 1).number, -2);
    }

    #[test]
    fn missing_or_unknown_stored_frequency_is_occasional() {
        assert_eq!(parse(None), Frequency::Occasional);
        assert_eq!(parse(Some("weekly")), Frequency::Occasional);
        assert_eq!(parse(Some("")), Frequency::Occasional);
    }

    #[test]
    fn known_stored_frequencies_are_parsed() {
        assert_eq!(parse(Some("occasional")), Frequency::Occasional);
        assert_eq!(parse(Some("regular")), Frequency::Regular);
        assert_eq!(parse(Some("frequent")), Frequency::Frequent);
    }

    #[test]
    fn groups_come_in_order_and_empty_groups_are_omitted() {
        let sites = vec![
            site(1, Some("frequent")),
            site(2, Some("occasional")),
            site(3, None),
        ];
        let groups = group(sites, Vec::new());
        assert_eq!(
            layout(&groups),
            [
                (Frequency::Occasional, vec![3, 2]),
                (Frequency::Frequent, vec![1])
            ]
        );
        assert!(group(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn newer_last_post_comes_first_and_sites_without_posts_come_last() {
        let sites = vec![
            site(1, Some("regular")),
            site(2, Some("regular")),
            site(3, Some("regular")),
            site(4, Some("regular")),
        ];
        let posts = vec![post(10, 1, 100), post(11, 3, 300), post(12, 4, 200)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Frequency::Regular, vec![3, 4, 1, 2])]);
    }

    #[test]
    fn ties_are_broken_by_newest_feed_id_first() {
        let sites = vec![
            site(1, None),
            site(2, None),
            site(3, Some("occasional")),
            site(4, Some("occasional")),
        ];
        let posts = vec![post(10, 1, 100), post(11, 2, 100)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Frequency::Occasional, vec![2, 1, 4, 3])]);
    }

    #[test]
    fn site_position_follows_its_newest_post_not_the_order_given() {
        let sites = vec![site(1, None), site(2, None)];
        let posts = vec![post(10, 1, 50), post(11, 1, 400), post(12, 2, 300)];
        let groups = group(sites, posts);
        assert_eq!(layout(&groups), [(Frequency::Occasional, vec![1, 2])]);
    }

    #[test]
    fn posts_of_a_site_are_newest_first_with_ties_by_id() {
        let sites = vec![site(1, None)];
        let posts = vec![post(1, 1, 10), post(3, 1, 20), post(2, 1, 20)];
        let groups = group(sites, posts);
        let ids: Vec<i64> = groups[0].sites[0].posts.iter().map(|p| p.id).collect();
        assert_eq!(ids, [3, 2, 1]);
    }

    #[test]
    fn posts_stay_with_their_own_site() {
        let sites = vec![site(1, None), site(2, None)];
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
