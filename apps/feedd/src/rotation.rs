use std::collections::HashMap;

pub const BATCH_SECONDS: i64 = 600;
pub const HOME_SIZE: usize = 30;
const TURN: f64 = 0.732_051;

#[derive(Clone, Copy)]
struct Costs {
    repeat: f64,
    wait: f64,
}

const NOW: Costs = Costs {
    repeat: 1.0,
    wait: 0.0,
};
const NORMAL: Costs = Costs {
    repeat: 1.0,
    wait: 1.0,
};
const LESS: Costs = Costs {
    repeat: 7.0,
    wait: 7.0,
};

pub struct Kept {
    pub article_id: i64,
    pub feed_id: i64,
}

pub struct Candidate {
    pub article_id: i64,
    pub feed_id: i64,
    pub rank: i64,
    pub is_now: bool,
    pub is_less: bool,
}

struct Scored {
    article_id: i64,
    score: f64,
    position: f64,
}

pub fn batch_start(now: i64) -> i64 {
    now - now % BATCH_SECONDS
}

pub fn choose(kept: &[Kept], candidates: &[Candidate], start: i64) -> Vec<i64> {
    let kept = &kept[..kept.len().min(HOME_SIZE)];
    let mut ids: Vec<i64> = kept.iter().map(|kept| kept.article_id).collect();
    let drawn = lowest_first(score_all(kept, candidates, start / BATCH_SECONDS));
    ids.extend(drawn.into_iter().take(HOME_SIZE - kept.len()));
    ids
}

fn score_all(kept: &[Kept], candidates: &[Candidate], batch: i64) -> Vec<Scored> {
    let mut ahead = kept_per_site(kept);
    candidates
        .iter()
        .filter(|candidate| !is_kept(kept, candidate.article_id))
        .map(|candidate| {
            let place = ahead.entry(candidate.feed_id).or_default();
            let scored = score(candidate, *place, batch);
            *place += 1;
            scored
        })
        .collect()
}

fn is_kept(kept: &[Kept], article_id: i64) -> bool {
    kept.iter().any(|kept| kept.article_id == article_id)
}

fn kept_per_site(kept: &[Kept]) -> HashMap<i64, u32> {
    let mut counts = HashMap::new();
    for article in kept {
        *counts.entry(article.feed_id).or_default() += 1;
    }
    counts
}

fn score(candidate: &Candidate, place: u32, batch: i64) -> Scored {
    let costs = costs_of(candidate);
    let position = position(candidate.rank, batch);
    Scored {
        article_id: candidate.article_id,
        score: costs.repeat * f64::from(place) + costs.wait * position,
        position,
    }
}

fn costs_of(candidate: &Candidate) -> Costs {
    if candidate.is_now {
        NOW
    } else if candidate.is_less {
        LESS
    } else {
        NORMAL
    }
}

fn position(rank: i64, batch: i64) -> f64 {
    ((rank + batch) as f64 * TURN).fract()
}

fn lowest_first(mut scored: Vec<Scored>) -> Vec<i64> {
    scored.sort_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then(a.position.total_cmp(&b.position))
    });
    scored.into_iter().map(|scored| scored.article_id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::ops::Range;

    const DAY_SECONDS: i64 = 86_400;
    const DAY_ZERO: i64 = 20_000 * DAY_SECONDS;

    #[derive(Clone, Copy)]
    struct Group {
        first_feed: i64,
        feeds: i64,
        articles: i64,
        is_now: bool,
        is_less: bool,
    }

    fn normal(feeds: i64, articles: i64) -> Group {
        Group {
            first_feed: 1,
            feeds,
            articles,
            is_now: false,
            is_less: false,
        }
    }

    fn now(feeds: i64, articles: i64) -> Group {
        Group {
            first_feed: 1000,
            is_now: true,
            ..normal(feeds, articles)
        }
    }

    fn less(feeds: i64, articles: i64) -> Group {
        Group {
            first_feed: 2000,
            is_less: true,
            ..normal(feeds, articles)
        }
    }

    impl Group {
        fn feed_ids(self) -> Range<i64> {
            self.first_feed..self.first_feed + self.feeds
        }
    }

    fn candidates(groups: &[Group]) -> Vec<Candidate> {
        let mut feeds: Vec<(i64, Group)> = groups
            .iter()
            .flat_map(|&group| group.feed_ids().map(move |feed_id| (feed_id, group)))
            .collect();
        feeds.sort_by_key(|&(feed_id, _)| feed_id);
        let mut all = Vec::new();
        for (rank, (feed_id, group)) in (0..).zip(feeds) {
            all.extend((0..group.articles).map(|place| Candidate {
                article_id: feed_id * 100 + place,
                feed_id,
                rank,
                is_now: group.is_now,
                is_less: group.is_less,
            }));
        }
        all
    }

    fn batch(number: i64) -> i64 {
        DAY_ZERO + number * BATCH_SECONDS
    }

    fn drawn(candidates: &[Candidate], start: i64) -> Vec<i64> {
        choose(&[], candidates, start)
    }

    fn feeds_of(ids: &[i64]) -> HashSet<i64> {
        ids.iter().map(|id| id / 100).collect()
    }

    fn feeds_seen(candidates: &[Candidate], batches: i64) -> HashSet<i64> {
        (0..batches)
            .flat_map(|number| feeds_of(&drawn(candidates, batch(number))))
            .collect()
    }

    struct Tally {
        batches: i64,
        seen_in: HashMap<i64, Vec<i64>>,
        articles: HashMap<i64, u32>,
    }

    impl Tally {
        fn longest_wait(&self, feeds: Range<i64>) -> i64 {
            feeds.map(|feed| self.longest_wait_of(feed)).max().unwrap()
        }

        fn longest_wait_of(&self, feed: i64) -> i64 {
            let mut last = -1;
            let mut longest = 0;
            for &number in self.seen_in.get(&feed).into_iter().flatten() {
                longest = longest.max(number - last);
                last = number;
            }
            longest.max(self.batches - last)
        }

        fn articles_per_site(&self, group: Group) -> f64 {
            let total: u32 = group
                .feed_ids()
                .filter_map(|feed| self.articles.get(&feed))
                .sum();
            f64::from(total) / group.feeds as f64
        }
    }

    fn tally(candidates: &[Candidate], batches: i64) -> Tally {
        let mut tally = Tally {
            batches,
            seen_in: HashMap::new(),
            articles: HashMap::new(),
        };
        for number in 0..batches {
            let ids = drawn(candidates, batch(number));
            for &id in &ids {
                *tally.articles.entry(id / 100).or_default() += 1;
            }
            for feed in feeds_of(&ids) {
                tally.seen_in.entry(feed).or_default().push(number);
            }
        }
        tally
    }

    #[test]
    fn batches_start_every_ten_minutes() {
        assert_eq!(batch_start(1_200), 1_200);
        assert_eq!(batch_start(1_799), 1_200);
        assert_eq!(batch_start(1_800), 1_800);
    }

    #[test]
    fn at_most_thirty_articles_without_duplicates() {
        let ids = drawn(&candidates(&[normal(40, 3)]), batch(0));
        assert_eq!(ids.len(), HOME_SIZE);
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), HOME_SIZE);
    }

    #[test]
    fn second_articles_appear_only_when_sites_run_out() {
        let enough = drawn(&candidates(&[normal(30, 2)]), batch(0));
        assert!(enough.iter().all(|id| id % 100 == 0));

        let few = drawn(&candidates(&[normal(20, 3)]), batch(0));
        assert!(few[..20].iter().all(|id| id % 100 == 0));
        assert!(few[20..].iter().all(|id| id % 100 == 1));
        assert_eq!(few.len(), HOME_SIZE);
    }

    #[test]
    fn each_site_gives_its_newest_article_first() {
        let ids = drawn(&candidates(&[normal(1, 3)]), batch(0));
        assert_eq!(ids, [100, 101, 102]);
    }

    #[test]
    fn a_batch_is_stable_and_the_next_one_differs() {
        let all = candidates(&[normal(100, 1)]);
        assert_eq!(drawn(&all, batch(3)), drawn(&all, batch(3) + 599));
        assert_ne!(
            feeds_of(&drawn(&all, batch(3))),
            feeds_of(&drawn(&all, batch(4)))
        );
    }

    #[test]
    fn thirty_now_sites_leave_no_seat_for_others() {
        let all = candidates(&[normal(10, 1), now(30, 1)]);
        for number in 0..100 {
            let feeds = feeds_of(&drawn(&all, batch(number)));
            assert_eq!(feeds, (1000..1030).collect(), "batch {number}");
        }
    }

    #[test]
    fn more_than_thirty_now_sites_take_turns() {
        for count in [31, 45] {
            let all = candidates(&[normal(10, 1), now(count, 1)]);
            let first = feeds_of(&drawn(&all, batch(0)));
            assert_eq!(first.len(), HOME_SIZE);
            assert!(first.iter().all(|&feed| feed >= 1000));
            assert_eq!(i64::try_from(feeds_seen(&all, 10).len()), Ok(count));
        }
    }

    #[test]
    fn few_now_sites_are_in_every_batch() {
        let all = candidates(&[normal(100, 1), now(3, 1)]);
        for number in 0..10 {
            let feeds = feeds_of(&drawn(&all, batch(number)));
            assert!((1000..1003).all(|feed| feeds.contains(&feed)));
        }
    }

    #[test]
    fn every_site_appears_within_a_bounded_number_of_batches() {
        let all = candidates(&[normal(80, 30), now(5, 30), less(20, 30)]);
        let tally = tally(&all, 1500);
        assert_eq!(tally.longest_wait(1000..1005), 1);
        assert!(tally.longest_wait(1..81) <= 10);
        assert!(tally.longest_wait(2000..2020) <= 70);
    }

    #[test]
    fn every_site_is_seen_within_a_week_at_the_same_time_each_day() {
        let all = candidates(&[normal(100, 1)]);
        let seen: HashSet<i64> = (0..7)
            .flat_map(|day| feeds_of(&drawn(&all, batch(50) + day * DAY_SECONDS)))
            .collect();
        assert_eq!(seen.len(), 100);
    }

    #[test]
    fn a_less_site_gives_about_a_seventh_of_the_articles_of_a_normal_site() {
        let many = [normal(80, 30), now(5, 30), less(20, 30)];
        let few = [normal(10, 30), now(2, 30), less(3, 30)];
        for groups in [many, few] {
            let tally = tally(&candidates(&groups), 1500);
            let [normal, _, less] = groups.map(|group| tally.articles_per_site(group));
            let ratio = less / normal;
            assert!((1.0 / 8.0..=1.0 / 6.0).contains(&ratio), "{ratio}");
        }
    }

    #[test]
    fn the_example_in_the_formula_document_holds() {
        let candidate = Candidate {
            article_id: 1,
            feed_id: 1,
            rank: 2,
            is_now: false,
            is_less: false,
        };
        let newest = score(&candidate, 0, 10);
        assert_eq!(format!("{:.3}", newest.position), "0.785");
        assert_eq!(format!("{:.3}", newest.score), "0.785");
        assert_eq!(format!("{:.3}", score(&candidate, 1, 10).score), "1.785");
    }

    #[test]
    fn the_formula_document_has_the_numbers_of_the_code() {
        let document = include_str!("../FORMULA.md");
        for (level, costs) in [("立即", NOW), ("正常", NORMAL), ("較少", LESS)] {
            let row = format!("| {level} | {} | {} |", costs.repeat, costs.wait);
            assert!(document.contains(&row), "{row}");
        }
        assert!(document.contains(&format!("p = (i + k) × {TURN} 的小數部分")));
    }

    #[test]
    fn a_kept_article_counts_as_one_ahead_of_the_next_from_its_site() {
        let all = candidates(&[normal(2, 1)]);
        for number in 0..10 {
            let ids = choose(&[kept_from(1)], &all, batch(number));
            assert_eq!(ids, [190, 200, 100], "batch {number}");
        }
    }

    fn kept_from(feed_id: i64) -> Kept {
        Kept {
            article_id: feed_id * 100 + 90,
            feed_id,
        }
    }

    fn cards_of(ids: &[i64], feed_id: i64) -> usize {
        ids.iter().filter(|&&id| id / 100 == feed_id).count()
    }

    #[test]
    fn one_site_with_many_candidates_fills_thirty_places() {
        let ids = drawn(&candidates(&[normal(1, 35)]), batch(0));
        assert_eq!(ids, (100..130).collect::<Vec<i64>>());
    }

    #[test]
    fn kept_articles_come_first_and_fill_up_to_thirty() {
        let all = candidates(&[normal(40, 1)]);
        let alone = drawn(&all, batch(0));
        let kept: Vec<Kept> = (101..=110).map(kept_from).collect();
        let ids = choose(&kept, &all, batch(0));
        let kept_ids: Vec<i64> = kept.iter().map(|kept| kept.article_id).collect();
        assert_eq!(ids[..10], kept_ids[..]);
        assert_eq!(ids[10..], alone[..20]);
    }

    #[test]
    fn a_kept_article_is_not_drawn_again() {
        let all = candidates(&[normal(1, 3)]);
        let kept = Kept {
            article_id: 101,
            feed_id: 1,
        };
        assert_eq!(choose(&[kept], &all, batch(0)), [101, 100, 102]);
    }

    #[test]
    fn more_than_thirty_kept_articles_are_cut() {
        let kept: Vec<Kept> = (1..=31).map(kept_from).collect();
        let ids = choose(&kept, &candidates(&[normal(5, 1)]), batch(0));
        assert_eq!(ids.len(), HOME_SIZE);
    }

    #[test]
    fn a_kept_article_is_the_turn_of_its_site_when_sites_are_plenty() {
        let all = candidates(&[normal(40, 2)]);
        let kept: Vec<Kept> = (1..=10).map(kept_from).collect();
        let ids = choose(&kept, &all, batch(0));
        assert!((1..=10).all(|feed| cards_of(&ids, feed) == 1));
    }

    #[test]
    fn a_site_with_a_kept_article_still_gives_more_when_sites_are_few() {
        let ids = choose(&[kept_from(1)], &candidates(&[normal(3, 2)]), batch(0));
        assert_eq!(cards_of(&ids, 1), 3);
        let first_round: HashSet<i64> = ids[1..3].iter().copied().collect();
        assert_eq!(first_round, HashSet::from([200, 300]));
    }

    #[test]
    fn articles_with_the_same_score_go_by_position() {
        let ids = drawn(&candidates(&[now(3, 1)]), 10 * BATCH_SECONDS);
        assert_eq!(ids, [100_100, 100_000, 100_200]);
    }

    #[test]
    fn a_kept_article_counts_for_now_and_less_sites_too() {
        for number in 0..10 {
            let all = candidates(&[normal(1, 1), now(1, 1)]);
            let ids = choose(&[kept_from(1000)], &all, batch(number));
            assert_eq!(ids, [100_090, 100, 100_000]);
            let all = candidates(&[normal(1, 5), less(1, 1)]);
            let ids = choose(&[kept_from(2000)], &all, batch(number));
            assert_eq!(ids, [200_090, 100, 101, 102, 103, 104, 200_000]);
        }
    }
}
