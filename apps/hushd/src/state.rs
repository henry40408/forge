use crate::devices::DeviceMap;
use crate::dns::resolve::Dns;
use crate::lists::refresh::Refresher;
use auth::Auth;
use axum::extract::FromRef;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct AppState {
    pub auth: Auth,
    pub db: Arc<Mutex<Connection>>,
    pub dns: Arc<Dns>,
    pub devices: Arc<DeviceMap>,
    pub lists: Refresher,
}

impl FromRef<AppState> for Auth {
    fn from_ref(state: &AppState) -> Self {
        state.auth.clone()
    }
}

pub fn lock_db(db: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    db.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before 1970");
    elapsed.as_secs() as i64
}
