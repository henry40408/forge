use crate::routes::lock_ignoring_poison;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub(crate) const CAPACITY: usize = 100_000;

const RESET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_DELAY: Duration = Duration::from_secs(900);
const LAST_DOUBLING: u32 = 11;

static KEY_HASHER: LazyLock<RandomState> = LazyLock::new(RandomState::new);

pub(crate) fn throttle_key(username: &str) -> u64 {
    KEY_HASHER.hash_one(username.trim())
}

pub(crate) fn delay(failures: u32) -> Duration {
    let doublings = failures.clamp(1, LAST_DOUBLING) - 1;
    Duration::from_secs(1 << doublings).min(MAX_DELAY)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Room {
    Reserved,
    IfFree,
}

#[derive(Clone, Copy)]
enum Slot {
    Key(u64),
    Overflow,
}

#[derive(Clone, Copy)]
struct Entry {
    failures: u32,
    last_attempt: Instant,
}

impl Entry {
    fn retry_at(&self) -> Instant {
        self.last_attempt + delay(self.failures)
    }

    fn expired(&self, now: Instant) -> bool {
        now >= self.last_attempt + RESET_AFTER
    }

    fn expires_at(&self) -> Instant {
        self.last_attempt + RESET_AFTER
    }
}

struct State {
    capacity: usize,
    entries: HashMap<u64, Entry>,
    overflow: Option<Entry>,
    sweep_after: Option<Instant>,
}

impl State {
    fn claim(&mut self, key: u64, room: Room, now: Instant) -> Result<(), Duration> {
        let slot = self.pick_slot(key, room, now);
        let current = self.entry(slot).filter(|entry| !entry.expired(now));
        if let Some(entry) = current.filter(|entry| now < entry.retry_at()) {
            return Err(entry.retry_at() - now);
        }
        let failures = current.map_or(1, |entry| entry.failures.saturating_add(1));
        self.store(
            slot,
            Entry {
                failures,
                last_attempt: now,
            },
        );
        Ok(())
    }

    fn pick_slot(&mut self, key: u64, room: Room, now: Instant) -> Slot {
        if room == Room::Reserved || self.entries.contains_key(&key) || self.has_room(now) {
            return Slot::Key(key);
        }
        Slot::Overflow
    }

    fn has_room(&mut self, now: Instant) -> bool {
        if self.entries.len() < self.capacity {
            return true;
        }
        self.sweep(now);
        self.entries.len() < self.capacity
    }

    fn sweep(&mut self, now: Instant) {
        if self.sweep_after.is_some_and(|after| now < after) {
            return;
        }
        self.entries.retain(|_, entry| !entry.expired(now));
        self.sweep_after = self.entries.values().map(Entry::expires_at).min();
    }

    fn entry(&self, slot: Slot) -> Option<Entry> {
        match slot {
            Slot::Key(key) => self.entries.get(&key).copied(),
            Slot::Overflow => self.overflow,
        }
    }

    fn store(&mut self, slot: Slot, entry: Entry) {
        match slot {
            Slot::Key(key) => {
                self.entries.insert(key, entry);
            }
            Slot::Overflow => self.overflow = Some(entry),
        }
    }
}

pub(crate) struct Throttle {
    state: Mutex<State>,
}

impl Throttle {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State {
                capacity,
                entries: HashMap::new(),
                overflow: None,
                sweep_after: None,
            }),
        }
    }

    pub(crate) fn claim(&self, key: u64, room: Room, now: Instant) -> Result<(), Duration> {
        lock_ignoring_poison(&self.state).claim(key, room, now)
    }

    pub(crate) fn forgive(&self, key: u64) {
        lock_ignoring_poison(&self.state).entries.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;
    use std::sync::Barrier;
    use std::thread;
    use std::time::{Duration, Instant};

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const KEY: u64 = 1;
    const USER: u64 = 500;
    const VICTIM: u64 = u64::MAX;
    const WAITS_UNTIL_THE_CAP: [u64; 12] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 900, 900];

    fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    fn millis(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn room(reserved: bool) -> Room {
        if reserved {
            return Room::Reserved;
        }
        Room::IfFree
    }

    fn claim_if_free(throttle: &Throttle, key: u64, now: Instant) -> Result<(), Duration> {
        throttle.claim(key, room(false), now)
    }

    fn claim_reserved(throttle: &Throttle, key: u64, now: Instant) -> Result<(), Duration> {
        throttle.claim(key, room(true), now)
    }

    fn flood(throttle: &Throttle, names: Range<u64>, now: Instant) {
        for name in names {
            let _ = claim_if_free(throttle, name, now);
        }
    }

    fn granted(throttle: &Throttle, names: Range<u64>, now: Instant) -> usize {
        names
            .filter(|name| claim_if_free(throttle, *name, now).is_ok())
            .count()
    }

    fn full_table_with_overflow_wait(now: Instant) -> Throttle {
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, now).unwrap();
        claim_if_free(&throttle, 2, now).unwrap();
        claim_if_free(&throttle, 3, now).unwrap();
        throttle
    }

    fn victim_waits_across_floods(
        throttle: &Throttle,
        reserved: bool,
        t0: Instant,
    ) -> Vec<Duration> {
        let mut waits = Vec::new();
        let mut next_name = 1_000;
        for round in 0..12 {
            let now = t0 + seconds(900 * round);
            throttle.claim(VICTIM, room(reserved), now).unwrap();
            waits.push(throttle.claim(VICTIM, room(reserved), now).unwrap_err());
            flood(throttle, next_name..next_name + 100_000, now);
            next_name += 100_000;
        }
        waits
    }

    fn parallel_grants(throttle: &Throttle, key: u64, reserved: bool, now: Instant) -> usize {
        let start = Barrier::new(16);
        thread::scope(|scope| {
            let attempts: Vec<_> = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        throttle.claim(key, room(reserved), now).is_ok()
                    })
                })
                .collect();
            let results: Vec<bool> = attempts
                .into_iter()
                .map(|attempt| attempt.join().unwrap())
                .collect();
            results.into_iter().filter(|granted| *granted).count()
        })
    }

    #[test]
    fn delay_doubles_from_one_second_to_512_seconds() {
        let expected = [
            (1, 1),
            (2, 2),
            (3, 4),
            (4, 8),
            (5, 16),
            (6, 32),
            (7, 64),
            (8, 128),
            (9, 256),
            (10, 512),
        ];
        for (failures, wait) in expected {
            assert_eq!(delay(failures), seconds(wait), "failure {failures}");
        }
    }

    #[test]
    fn delay_stops_at_fifteen_minutes() {
        for failures in [11, 12, 31, 32, 33, 64, 1000] {
            assert_eq!(delay(failures), seconds(900), "failure {failures}");
        }
    }

    #[test]
    fn throttle_key_ignores_spaces_around_the_username() {
        assert_eq!(throttle_key("alice"), throttle_key(" alice "));
        assert_eq!(throttle_key("alice"), throttle_key("\talice\n"));
    }

    #[test]
    fn throttle_key_is_the_same_for_the_same_username() {
        assert_eq!(throttle_key("alice"), throttle_key("alice"));
        assert_eq!(throttle_key("王小明"), throttle_key("王小明"));
    }

    #[test]
    fn throttle_key_is_case_sensitive() {
        assert_ne!(throttle_key("Alice"), throttle_key("alice"));
    }

    #[test]
    fn throttle_key_differs_between_usernames() {
        assert_ne!(throttle_key("alice"), throttle_key("bob"));
        assert_ne!(throttle_key(""), throttle_key("alice"));
    }

    #[test]
    fn the_first_claim_is_granted() {
        let throttle = Throttle::new(8);
        assert_eq!(claim_if_free(&throttle, KEY, Instant::now()), Ok(()));
    }

    #[test]
    fn a_claim_while_locked_reports_the_remaining_wait() {
        let throttle = Throttle::new(8);
        let t0 = Instant::now();
        claim_if_free(&throttle, KEY, t0).unwrap();
        assert_eq!(
            claim_if_free(&throttle, KEY, t0 + millis(400)),
            Err(millis(600))
        );
    }

    #[test]
    fn a_claim_is_granted_when_the_wait_ends() {
        let throttle = Throttle::new(8);
        let t0 = Instant::now();
        claim_if_free(&throttle, KEY, t0).unwrap();
        assert_eq!(
            claim_if_free(&throttle, KEY, t0 + millis(999)),
            Err(millis(1))
        );
        assert_eq!(claim_if_free(&throttle, KEY, t0 + seconds(1)), Ok(()));
    }

    #[test]
    fn each_granted_claim_doubles_the_next_wait_up_to_fifteen_minutes() {
        let throttle = Throttle::new(8);
        let mut now = Instant::now();
        for wait in WAITS_UNTIL_THE_CAP {
            claim_if_free(&throttle, KEY, now).unwrap();
            assert_eq!(claim_if_free(&throttle, KEY, now), Err(seconds(wait)));
            now += seconds(wait);
        }
    }

    #[test]
    fn a_claim_while_locked_neither_raises_the_count_nor_moves_the_wait() {
        let throttle = Throttle::new(8);
        let t0 = Instant::now();
        claim_if_free(&throttle, KEY, t0).unwrap();
        assert_eq!(
            claim_if_free(&throttle, KEY, t0 + millis(500)),
            Err(millis(500))
        );
        assert_eq!(
            claim_if_free(&throttle, KEY, t0 + millis(900)),
            Err(millis(100))
        );
        assert_eq!(claim_if_free(&throttle, KEY, t0 + seconds(1)), Ok(()));
        assert_eq!(
            claim_if_free(&throttle, KEY, t0 + seconds(1)),
            Err(seconds(2))
        );
    }

    #[test]
    fn keys_wait_independently() {
        let throttle = Throttle::new(8);
        let now = Instant::now();
        claim_if_free(&throttle, 1, now).unwrap();
        assert_eq!(claim_if_free(&throttle, 2, now), Ok(()));
        assert_eq!(claim_reserved(&throttle, 3, now), Ok(()));
    }

    #[test]
    fn a_key_keeps_one_entry_whatever_room_it_asks_for() {
        let throttle = Throttle::new(8);
        let t0 = Instant::now();
        claim_if_free(&throttle, KEY, t0).unwrap();
        assert_eq!(
            claim_reserved(&throttle, KEY, t0 + millis(500)),
            Err(millis(500))
        );
        claim_reserved(&throttle, 2, t0).unwrap();
        assert_eq!(
            claim_if_free(&throttle, 2, t0 + millis(500)),
            Err(millis(500))
        );
    }

    #[test]
    fn forgive_ends_the_streak() {
        let throttle = Throttle::new(8);
        let t0 = Instant::now();
        claim_if_free(&throttle, KEY, t0).unwrap();
        claim_if_free(&throttle, KEY, t0 + seconds(1)).unwrap();
        throttle.forgive(KEY);
        let now = t0 + seconds(1);
        assert_eq!(claim_if_free(&throttle, KEY, now), Ok(()));
        assert_eq!(claim_if_free(&throttle, KEY, now), Err(seconds(1)));
    }

    #[test]
    fn forgive_leaves_other_keys_alone() {
        let throttle = Throttle::new(8);
        let now = Instant::now();
        claim_if_free(&throttle, 1, now).unwrap();
        claim_if_free(&throttle, 2, now).unwrap();
        throttle.forgive(1);
        assert_eq!(claim_if_free(&throttle, 2, now), Err(seconds(1)));
    }

    #[test]
    fn forgive_of_a_key_without_an_entry_changes_nothing() {
        let throttle = Throttle::new(8);
        let now = Instant::now();
        throttle.forgive(KEY);
        assert_eq!(claim_if_free(&throttle, KEY, now), Ok(()));
        assert_eq!(claim_if_free(&throttle, KEY, now), Err(seconds(1)));
    }

    fn after_three_failures(throttle: &Throttle, t0: Instant) -> Instant {
        claim_if_free(throttle, KEY, t0).unwrap();
        claim_if_free(throttle, KEY, t0 + seconds(1)).unwrap();
        claim_if_free(throttle, KEY, t0 + seconds(3)).unwrap();
        t0 + seconds(3)
    }

    #[test]
    fn the_streak_resets_24_hours_after_the_last_failure() {
        let throttle = Throttle::new(8);
        let last = after_three_failures(&throttle, Instant::now());
        assert_eq!(claim_if_free(&throttle, KEY, last + DAY), Ok(()));
        assert_eq!(claim_if_free(&throttle, KEY, last + DAY), Err(seconds(1)));
    }

    #[test]
    fn the_streak_is_kept_just_before_24_hours() {
        let throttle = Throttle::new(8);
        let last = after_three_failures(&throttle, Instant::now());
        let now = last + DAY - millis(1);
        assert_eq!(claim_if_free(&throttle, KEY, now), Ok(()));
        assert_eq!(claim_if_free(&throttle, KEY, now), Err(seconds(8)));
    }

    #[test]
    fn parallel_claims_on_one_key_grant_exactly_one() {
        let throttle = Throttle::new(8);
        let now = Instant::now();
        assert_eq!(parallel_grants(&throttle, KEY, false, now), 1);
    }

    #[test]
    fn a_full_table_shares_one_overflow_wait_between_untracked_names() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        assert_eq!(claim_if_free(&throttle, 3, t0), Ok(()));
        assert_eq!(claim_if_free(&throttle, 4, t0), Err(seconds(1)));
        assert_eq!(claim_if_free(&throttle, 5, t0 + seconds(1)), Ok(()));
        assert_eq!(
            claim_if_free(&throttle, 6, t0 + seconds(1)),
            Err(seconds(2))
        );
    }

    #[test]
    fn tracked_names_keep_their_own_wait_in_a_full_table() {
        let t0 = Instant::now();
        let throttle = full_table_with_overflow_wait(t0);
        assert_eq!(
            claim_if_free(&throttle, 1, t0 + millis(300)),
            Err(millis(700))
        );
        assert_eq!(claim_if_free(&throttle, 2, t0 + seconds(1)), Ok(()));
    }

    #[test]
    fn the_table_never_holds_more_names_than_its_capacity() {
        let throttle = Throttle::new(4);
        let now = Instant::now();
        assert_eq!(granted(&throttle, 0..100, now), 4 + 1);
    }

    #[test]
    fn the_table_at_real_capacity_never_holds_more_names() {
        let throttle = Throttle::new(CAPACITY);
        let now = Instant::now();
        let names = 0..CAPACITY as u64 + 50;
        assert_eq!(granted(&throttle, names, now), CAPACITY + 1);
    }

    #[test]
    fn forgive_of_an_untracked_name_keeps_the_overflow_wait() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        claim_if_free(&throttle, 3, t0).unwrap();
        claim_if_free(&throttle, 5, t0 + seconds(1)).unwrap();
        throttle.forgive(6);
        assert_eq!(
            claim_if_free(&throttle, 7, t0 + seconds(1)),
            Err(seconds(2))
        );
    }

    #[test]
    fn forgive_of_a_tracked_name_frees_a_slot_for_a_new_name() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        claim_if_free(&throttle, 3, t0).unwrap();
        claim_if_free(&throttle, 5, t0 + seconds(1)).unwrap();
        throttle.forgive(1);
        let now = t0 + seconds(1);
        assert_eq!(claim_if_free(&throttle, 8, now), Ok(()));
        assert_eq!(claim_if_free(&throttle, 8, now), Err(seconds(1)));
    }

    #[test]
    fn entries_younger_than_24_hours_are_never_evicted() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        let almost = t0 + DAY - seconds(1);
        assert_eq!(claim_if_free(&throttle, 9, almost), Ok(()));
        assert_eq!(claim_if_free(&throttle, 10, almost), Err(seconds(1)));
        assert_eq!(claim_if_free(&throttle, 1, almost), Ok(()));
        assert_eq!(claim_if_free(&throttle, 1, almost), Err(seconds(2)));
    }

    #[test]
    fn entries_24_hours_old_are_swept_when_the_table_is_full() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        claim_if_free(&throttle, 3, t0).unwrap();
        let later = t0 + DAY;
        assert_eq!(claim_if_free(&throttle, 9, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 10, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 11, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 12, later), Err(seconds(1)));
    }

    #[test]
    fn a_sweep_removes_the_old_entries_and_keeps_the_young_ones() {
        let t0 = Instant::now();
        let throttle = Throttle::new(2);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0 + seconds(3600)).unwrap();
        let later = t0 + DAY;
        assert_eq!(claim_if_free(&throttle, 9, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 2, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 2, later), Err(seconds(2)));
        assert_eq!(claim_if_free(&throttle, 10, later), Ok(()));
        assert_eq!(claim_if_free(&throttle, 11, later), Err(seconds(1)));
    }

    fn overflow_with_three_failures(t0: Instant) -> (Throttle, Instant) {
        let throttle = Throttle::new(1);
        claim_if_free(&throttle, 1, t0).unwrap();
        claim_if_free(&throttle, 2, t0).unwrap();
        claim_if_free(&throttle, 3, t0 + seconds(1)).unwrap();
        claim_if_free(&throttle, 4, t0 + seconds(3)).unwrap();
        throttle.forgive(1);
        claim_if_free(&throttle, 5, t0 + seconds(36_000)).unwrap();
        (throttle, t0 + seconds(3))
    }

    #[test]
    fn the_overflow_entry_resets_24_hours_after_its_last_failure() {
        let (throttle, last) = overflow_with_three_failures(Instant::now());
        assert_eq!(claim_if_free(&throttle, 6, last + DAY), Ok(()));
        assert_eq!(claim_if_free(&throttle, 7, last + DAY), Err(seconds(1)));
    }

    #[test]
    fn the_overflow_entry_keeps_its_count_just_before_24_hours() {
        let (throttle, last) = overflow_with_three_failures(Instant::now());
        let now = last + DAY - millis(1);
        assert_eq!(claim_if_free(&throttle, 6, now), Ok(()));
        assert_eq!(claim_if_free(&throttle, 7, now), Err(seconds(8)));
    }

    #[test]
    fn a_reserved_key_gets_its_own_entry_in_a_full_table() {
        let t0 = Instant::now();
        let throttle = full_table_with_overflow_wait(t0);
        assert_eq!(claim_if_free(&throttle, 4, t0), Err(seconds(1)));
        assert_eq!(claim_reserved(&throttle, USER, t0 + millis(600)), Ok(()));
        assert_eq!(
            claim_reserved(&throttle, USER, t0 + seconds(1)),
            Err(millis(600))
        );
    }

    #[test]
    fn forgive_of_a_reserved_key_leaves_the_overflow_wait() {
        let t0 = Instant::now();
        let throttle = full_table_with_overflow_wait(t0);
        claim_reserved(&throttle, USER, t0).unwrap();
        throttle.forgive(USER);
        assert_eq!(
            claim_if_free(&throttle, 5, t0 + millis(400)),
            Err(millis(600))
        );
    }

    #[test]
    fn a_reserved_key_that_succeeds_starts_fresh_during_a_flood() {
        let t0 = Instant::now();
        let throttle = full_table_with_overflow_wait(t0);
        claim_reserved(&throttle, USER, t0).unwrap();
        throttle.forgive(USER);
        assert_eq!(claim_reserved(&throttle, USER, t0), Ok(()));
        assert_eq!(claim_reserved(&throttle, USER, t0), Err(seconds(1)));
    }

    #[test]
    fn a_victim_at_one_failure_keeps_its_wait_through_a_flood_of_fresh_names() {
        let t0 = Instant::now();
        let throttle = Throttle::new(CAPACITY);
        claim_if_free(&throttle, VICTIM, t0).unwrap();
        flood(&throttle, 0..CAPACITY as u64, t0 + millis(1));
        assert_eq!(
            claim_if_free(&throttle, VICTIM, t0 + millis(500)),
            Err(millis(500))
        );
        assert_eq!(claim_if_free(&throttle, VICTIM, t0 + seconds(1)), Ok(()));
        assert_eq!(
            claim_if_free(&throttle, VICTIM, t0 + seconds(1)),
            Err(seconds(2))
        );
    }

    #[test]
    fn guessing_then_flooding_never_resets_the_victims_wait() {
        let throttle = Throttle::new(4);
        let waits = victim_waits_across_floods(&throttle, false, Instant::now());
        assert_eq!(waits, WAITS_UNTIL_THE_CAP.map(seconds));
    }

    #[test]
    fn a_known_victim_first_seen_during_a_flood_keeps_its_wait() {
        let t0 = Instant::now();
        let throttle = Throttle::new(CAPACITY);
        let capacity = CAPACITY as u64;
        flood(&throttle, 0..capacity, t0);
        claim_reserved(&throttle, VICTIM, t0 + millis(1)).unwrap();
        flood(&throttle, capacity..2 * capacity, t0 + millis(2));
        assert_eq!(
            claim_reserved(&throttle, VICTIM, t0 + millis(501)),
            Err(millis(500))
        );
    }

    #[test]
    fn guessing_then_flooding_never_resets_a_known_victims_wait() {
        let throttle = Throttle::new(4);
        let t0 = Instant::now();
        flood(&throttle, 0..4, t0);
        let waits = victim_waits_across_floods(&throttle, true, t0);
        assert_eq!(waits, WAITS_UNTIL_THE_CAP.map(seconds));
    }

    #[test]
    fn parallel_claims_on_one_reserved_key_grant_exactly_one_in_a_full_table() {
        let now = Instant::now();
        let throttle = full_table_with_overflow_wait(now);
        assert_eq!(parallel_grants(&throttle, VICTIM, true, now), 1);
    }

    #[test]
    fn reserved_keys_add_entries_but_free_names_never_pass_the_capacity() {
        let now = Instant::now();
        let throttle = Throttle::new(3);
        assert_eq!(granted(&throttle, 0..50, now), 3 + 1);
        for user in 1000..1010 {
            assert_eq!(claim_reserved(&throttle, user, now), Ok(()), "user {user}");
        }
        assert_eq!(granted(&throttle, 50..100, now), 0);
        for user in 1000..1010 {
            assert_eq!(
                claim_reserved(&throttle, user, now),
                Err(seconds(1)),
                "user {user}"
            );
        }
    }
}
