use crate::store::deliveries::Waiting;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::time::Instant;

pub const SERVICE_PACE: Duration = Duration::from_secs(1);
pub const SERVICE_REST: Duration = Duration::from_secs(5);
pub const PAIR_PACE: Duration = Duration::from_secs(60);
pub const TEST_PACE: Duration = Duration::from_secs(10);
pub const TEST_PATIENCE: Duration = Duration::from_secs(5);
pub const REFUSAL_REST: Duration = Duration::from_secs(30 * 60);
const FIRST_WAITS: [u64; 5] = [30, 60, 120, 300, 600];
const LATER_WAIT: u64 = 30 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Send(Waiting),
    Wait(Instant),
    Idle,
}

#[derive(Default)]
struct Backoff {
    failures: usize,
    until: Option<Instant>,
}

impl Backoff {
    fn fail(&mut self, now: Instant) {
        let seconds = FIRST_WAITS.get(self.failures).copied();
        self.failures += 1;
        self.until = Some(now + Duration::from_secs(seconds.unwrap_or(LATER_WAIT)));
    }
}

#[derive(Default)]
struct Hold {
    backoff: Backoff,
    refused_until: Option<Instant>,
    tried: Option<Instant>,
}

impl Hold {
    fn release(&mut self) {
        self.backoff = Backoff::default();
        self.refused_until = None;
    }

    fn holds_back(&self, now: Instant) -> bool {
        [self.backoff.until, self.refused_until]
            .into_iter()
            .flatten()
            .any(|until| now < until)
    }
}

#[derive(Default)]
pub struct Planner {
    last: Option<Instant>,
    service_rest: Option<Instant>,
    channels: HashMap<i64, Hold>,
    pairs: HashMap<(i64, i64), Instant>,
    users: HashMap<i64, Instant>,
    tests: HashMap<i64, Instant>,
    generation: u64,
}

impl Planner {
    pub fn next(&mut self, waiting: &[Waiting], now: Instant) -> Step {
        self.drop_stale(waiting, now);
        let candidates = oldest_of_each_pair(waiting)
            .into_iter()
            .map(|row| (self.ready_at(row, now), row));
        let ready = candidates
            .clone()
            .filter(|(ready_at, _)| *ready_at <= now)
            .map(|(_, row)| row)
            .min_by_key(|row| self.turn(row));
        let Some(row) = ready.cloned() else {
            let earliest = candidates.map(|(ready_at, _)| ready_at).min();
            return earliest.map_or(Step::Idle, Step::Wait);
        };
        self.last = Some(now);
        self.channels.entry(row.channel_id).or_default().tried = Some(now);
        self.users.insert(row.user_id, now);
        Step::Send(row)
    }

    pub fn admit_test(&mut self, user: i64, now: Instant) -> bool {
        self.tests.retain(|_, tested| now < *tested + TEST_PACE);
        if self.tests.contains_key(&user) {
            return false;
        }
        self.tests.insert(user, now);
        true
    }

    pub fn take_test_turn(&mut self, waiting: &[Waiting], now: Instant) -> Result<(), Instant> {
        let paced = self.paced(now);
        if paced > now {
            return Err(paced);
        }
        let alert_is_ready = oldest_of_each_pair(waiting)
            .into_iter()
            .any(|row| self.ready_at(row, now) <= now);
        if alert_is_ready {
            return Err(now + SERVICE_PACE);
        }
        self.last = Some(now);
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn delivered(&mut self, row: &Waiting, now: Instant) {
        self.hold_pair((row.check_id, row.channel_id), now + PAIR_PACE);
        self.succeeded(row.channel_id);
    }

    pub fn hold_pair(&mut self, pair: (i64, i64), until: Instant) {
        self.pairs.insert(pair, until);
    }

    #[cfg(test)]
    pub fn kept(&self) -> (usize, usize, usize) {
        (self.channels.len(), self.users.len(), self.pairs.len())
    }

    pub fn test_delivered(&mut self, channel: i64) {
        self.succeeded(channel);
    }

    pub fn unreachable(&mut self, channel: i64, now: Instant) {
        self.service_rest = Some(now + SERVICE_REST);
        self.rejected(channel, now);
    }

    pub fn rejected(&mut self, channel: i64, now: Instant) {
        self.channels.entry(channel).or_default().backoff.fail(now);
    }

    pub fn refused(&mut self, channel: i64, now: Instant) {
        let hold = self.channels.entry(channel).or_default();
        hold.refused_until = Some(now + REFUSAL_REST);
    }

    pub fn retry_now(&mut self) {
        self.channels.values_mut().for_each(Hold::release);
        self.generation += 1;
    }

    fn succeeded(&mut self, channel: i64) {
        self.service_rest = None;
        self.channels.entry(channel).or_default().release();
    }

    fn drop_stale(&mut self, waiting: &[Waiting], now: Instant) {
        self.pairs.retain(|_, until| now < *until);
        let channels: HashSet<i64> = waiting.iter().map(|row| row.channel_id).collect();
        self.channels
            .retain(|id, hold| channels.contains(id) || hold.holds_back(now));
        let users: HashSet<i64> = waiting.iter().map(|row| row.user_id).collect();
        self.users
            .retain(|id, sent| users.contains(id) || now < *sent + PAIR_PACE);
    }

    fn paced(&self, now: Instant) -> Instant {
        self.last.map_or(now, |last| now.max(last + SERVICE_PACE))
    }

    fn ready_at(&self, row: &Waiting, now: Instant) -> Instant {
        let hold = self.channels.get(&row.channel_id);
        let pair = self.pairs.get(&(row.check_id, row.channel_id));
        let limits = [
            self.service_rest,
            hold.and_then(|hold| hold.backoff.until),
            hold.and_then(|hold| hold.refused_until),
            pair.copied(),
        ];
        limits
            .into_iter()
            .flatten()
            .fold(self.paced(now), Instant::max)
    }

    fn turn(&self, row: &Waiting) -> (Option<Instant>, Option<Instant>, i64) {
        let after_a_wait = self.service_rest.is_some();
        let tried = after_a_wait
            .then(|| self.channels.get(&row.channel_id))
            .flatten()
            .and_then(|hold| hold.tried);
        (self.users.get(&row.user_id).copied(), tried, row.id)
    }
}

fn oldest_of_each_pair(waiting: &[Waiting]) -> Vec<&Waiting> {
    let mut pairs = HashSet::new();
    waiting
        .iter()
        .filter(|row| pairs.insert((row.check_id, row.channel_id)))
        .collect()
}
