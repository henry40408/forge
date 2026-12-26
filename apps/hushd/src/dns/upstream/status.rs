use super::Health;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tokio::sync::Notify;

const SILENCES_BEFORE_PROBE: u32 = 3;

pub(super) struct Status {
    state: Mutex<State>,
    pub suspected: Notify,
    pub connect_failed: Notify,
}

struct State {
    health: Health,
    silences: u32,
}

impl Status {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                health: Health::Unchecked,
                silences: 0,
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

    pub fn replied(&self) {
        *self.state() = State {
            health: Health::Up,
            silences: 0,
        };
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
        *state = State {
            health: Health::Down,
            silences: 0,
        };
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
