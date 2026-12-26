use crate::clock::Clock;
use crate::notify::Notifier;
use crate::ping::Rates;
use crate::watch::Alarm;
use auth::Auth;
use axum::extract::FromRef;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Clone)]
pub struct AppState {
    pub auth: Auth,
    pub db: Arc<Mutex<Connection>>,
    pub alarm: Alarm,
    pub notifier: Notifier,
    pub rates: Arc<Rates>,
    pub clock: Clock,
}

impl FromRef<AppState> for Auth {
    fn from_ref(state: &AppState) -> Self {
        state.auth.clone()
    }
}

pub fn lock_db(db: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    db.lock().unwrap_or_else(PoisonError::into_inner)
}
