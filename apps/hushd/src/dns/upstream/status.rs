use super::Health;
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;

const SILENCES_BEFORE_PROBE: u32 = 3;
pub const LATENCY_SAMPLES: usize = 100;

pub(super) struct Status {
    state: Mutex<State>,
    pub suspected: Notify,
    pub connect_failed: Notify,
}

struct State {
    health: Health,
    silences: u32,
    times: VecDeque<Duration>,
}

impl State {
    fn set_health(&mut self, health: Health) {
        self.health = health;
        self.silences = 0;
    }

    fn record(&mut self, took: Duration) {
        if self.times.len() == LATENCY_SAMPLES {
            self.times.pop_front();
        }
        self.times.push_back(took);
    }
}

impl Status {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                health: Health::Unchecked,
                silences: 0,
                times: VecDeque::new(),
            }),
            suspected: Notify::new(),
            connect_failed: Notify::new(),
        }
    }

    pub fn health(&self) -> Health {
        self.state().health
    }

    pub fn is_down(&self) -> bool {
        self.health() == Health::Down
    }

    pub fn latency(&self) -> Option<Duration> {
        let mut times: Vec<Duration> = self.state().times.iter().copied().collect();
        times.sort_unstable();
        let upper = *times.get(times.len() / 2)?;
        let lower = times[(times.len() - 1) / 2];
        Some((lower + upper) / 2)
    }

    pub fn probe_replied(&self) {
        self.state().set_health(Health::Up);
    }

    pub fn answered(&self, took: Duration) {
        let mut state = self.state();
        state.record(took);
        state.set_health(Health::Up);
    }

    pub fn silent(&self) {
        let mut state = self.state();
        state.silences += 1;
        if state.silences == SILENCES_BEFORE_PROBE {
            self.suspected.notify_one();
        }
    }

    pub fn down(&self) -> bool {
        let mut state = self.state();
        let was_down = state.health == Health::Down;
        state.set_health(Health::Down);
        !was_down
    }

    pub fn unreachable(&self) {
        if self.down() {
            self.suspected.notify_one();
        }
        self.connect_failed.notify_one();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
