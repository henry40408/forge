use std::collections::HashMap;

pub const BATCH_SECONDS: i64 = 600;
pub const HOME_SIZE: usize = 30;
const NOW_SEATS: usize = 15;
const DAY_SECONDS: i64 = 86_400;
const LESS_PERIOD_DAYS: i64 = 7;

pub struct Kept {
    pub article_id: i64,
    pub feed_id: i64,
}

pub struct Candidate {
    pub article_id: i64,
    pub feed_id: i64,
    pub is_now: bool,
    pub is_less: bool,
}

struct Site {
    feed_id: i64,
    is_now: bool,
    rounds: usize,
    articles: Vec<i64>,
}

pub fn batch_start(now: i64) -> i64 {
    now - now % BATCH_SECONDS
}

pub fn choose(kept: &[Kept], candidates: &[Candidate], start: i64) -> Vec<i64> {
    let kept = &kept[..kept.len().min(HOME_SIZE)];
    let mut ids: Vec<i64> = kept.iter().map(|kept| kept.article_id).collect();
    let order = ring_order(candidates, &ids, start);
    let drawn = deal(&order, &turns_taken(kept));
    ids.extend(drawn.into_iter().take(HOME_SIZE - kept.len()));
    ids
}

fn ring_order(candidates: &[Candidate], kept_ids: &[i64], start: i64) -> Vec<Site> {
    let day = start / DAY_SECONDS;
    let (now, others): (Vec<Site>, Vec<Site>) = taking_part(candidates, kept_ids, day)
        .into_iter()
        .partition(|site| site.is_now);
    let step = ring_step(start);
    let mut order = turn(now, step, NOW_SEATS);
    order.truncate(NOW_SEATS);
    let other_seats = HOME_SIZE - order.len();
    order.extend(turn(others, step, other_seats));
    order
}

fn ring_step(start: i64) -> usize {
    let day = start / DAY_SECONDS;
    let batch = start % DAY_SECONDS / BATCH_SECONDS;
    usize::try_from(day + batch).unwrap_or_default()
}

fn turns_taken(kept: &[Kept]) -> HashMap<i64, usize> {
    let mut taken = HashMap::new();
    for article in kept {
        *taken.entry(article.feed_id).or_default() += 1;
    }
    taken
}

fn taking_part(candidates: &[Candidate], kept_ids: &[i64], day: i64) -> Vec<Site> {
    let mut sites: Vec<Site> = Vec::new();
    let mut positions = HashMap::new();
    let fresh = candidates
        .iter()
        .filter(|candidate| !kept_ids.contains(&candidate.article_id));
    for candidate in fresh {
        if candidate.is_less && (candidate.feed_id + day) % LESS_PERIOD_DAYS != 0 {
            continue;
        }
        let position = *positions.entry(candidate.feed_id).or_insert_with(|| {
            sites.push(site_of(candidate));
            sites.len() - 1
        });
        sites[position].articles.push(candidate.article_id);
    }
    sites
}

fn site_of(candidate: &Candidate) -> Site {
    Site {
        feed_id: candidate.feed_id,
        is_now: candidate.is_now,
        rounds: if candidate.is_less { 1 } else { usize::MAX },
        articles: Vec::new(),
    }
}

fn turn(mut ring: Vec<Site>, step: usize, seats: usize) -> Vec<Site> {
    if ring.is_empty() {
        return ring;
    }
    ring.sort_by_key(|site| site.feed_id);
    let first = step * seats % ring.len();
    ring.rotate_left(first);
    ring
}

fn deal(order: &[Site], taken: &HashMap<i64, usize>) -> Vec<i64> {
    let mut turns: Vec<(usize, i64)> = order
        .iter()
        .flat_map(|site| {
            let first = taken.get(&site.feed_id).copied().unwrap_or_default();
            (first..site.rounds).zip(site.articles.iter().copied())
        })
        .collect();
    turns.sort_by_key(|&(round, _)| round);
    turns.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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

    fn candidates(groups: &[Group]) -> Vec<Candidate> {
        let mut all = Vec::new();
        for group in groups {
            for feed_id in group.first_feed..group.first_feed + group.feeds {
                all.extend((0..group.articles).map(|place| Candidate {
                    article_id: feed_id * 100 + place,
                    feed_id,
                    is_now: group.is_now,
                    is_less: group.is_less,
                }));
            }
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
    fn sites_take_turns_in_feed_order_whatever_the_order_given() {
        let mut all = candidates(&[normal(100, 1)]);
        all.reverse();
        let first: Vec<i64> = (1..=30).map(|feed| feed * 100).collect();
        let second: Vec<i64> = (31..=60).map(|feed| feed * 100).collect();
        assert_eq!(drawn(&all, batch(0)), first);
        assert_eq!(drawn(&all, batch(1)), second);
    }

    #[test]
    fn the_same_time_on_the_next_day_continues_with_the_next_sites() {
        for count in [100, 144, 240] {
            let all = candidates(&[normal(count, 1)]);
            let days = (count + 29) / 30;
            let seen: HashSet<i64> = (0..days)
                .flat_map(|day| feeds_of(&drawn(&all, batch(50) + day * DAY_SECONDS)))
                .collect();
            assert_eq!(i64::try_from(seen.len()), Ok(count), "{count} sites");
        }
    }

    #[test]
    fn every_site_appears_within_a_few_batches() {
        for count in [1, 29, 30, 31, 163, 1000] {
            let all = candidates(&[normal(count, 1)]);
            let batches = (count + 29) / 30;
            let seen = feeds_seen(&all, batches);
            assert_eq!(i64::try_from(seen.len()), Ok(count), "{count} sites");
        }
    }

    #[test]
    fn now_sites_take_at_most_fifteen_seats_and_rotate() {
        let now = Group {
            first_feed: 1000,
            is_now: true,
            ..normal(31, 1)
        };
        let all = candidates(&[normal(31, 1), now]);
        let first = feeds_of(&drawn(&all, batch(0)));
        assert_eq!(first.iter().filter(|&&feed| feed >= 1000).count(), 15);
        assert_eq!(first.len(), HOME_SIZE);
        assert_eq!(feeds_seen(&all, 3).len(), 62);
    }

    #[test]
    fn few_now_sites_are_in_every_batch() {
        let now = Group {
            first_feed: 1000,
            is_now: true,
            ..normal(3, 1)
        };
        let all = candidates(&[normal(100, 1), now]);
        for number in 0..10 {
            let feeds = feeds_of(&drawn(&all, batch(number)));
            assert!((1000..1003).all(|feed| feeds.contains(&feed)));
        }
    }

    #[test]
    fn a_less_site_appears_one_day_in_seven_with_one_article() {
        let less = Group {
            is_less: true,
            ..normal(3, 3)
        };
        let all = candidates(&[less]);
        let week: Vec<i64> = (0..7)
            .flat_map(|day| drawn(&all, batch(0) + day * DAY_SECONDS))
            .collect();
        let mut sorted = week.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [100, 200, 300]);
    }

    #[test]
    fn a_less_site_takes_part_when_feed_and_day_add_to_a_week() {
        let less = Group {
            first_feed: 6,
            is_less: true,
            ..normal(1, 1)
        };
        let day = 7 * 3000 + 1;
        assert_eq!(drawn(&candidates(&[less]), day * DAY_SECONDS), [600]);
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
    fn a_less_site_with_a_kept_article_gives_nothing_new() {
        let less = Group {
            first_feed: 7,
            is_less: true,
            ..normal(1, 3)
        };
        let all = candidates(&[normal(5, 1), less]);
        let on_its_day = 7 * 3000 * DAY_SECONDS;
        assert_eq!(cards_of(&drawn(&all, on_its_day), 7), 1);
        let ids = choose(&[kept_from(7)], &all, on_its_day);
        assert_eq!(cards_of(&ids, 7), 1);
        assert_eq!(ids.len(), 6);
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
}
