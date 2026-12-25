use crate::net::Fetcher;
use crate::worker::WorkerHandle;
use auth::Auth;
use axum::extract::FromRef;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const IMAGE_PERMITS: usize = 4;
const FULL_TEXT_PERMITS: usize = 2;
const IMAGE_PERMIT_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct AppState {
    pub auth: Auth,
    pub db: Arc<Mutex<Connection>>,
    pub fetcher: Fetcher,
    pub worker: WorkerHandle,
    pub image_permits: Arc<Semaphore>,
    pub full_text_permits: Arc<Semaphore>,
}

impl AppState {
    pub fn new(
        auth: Auth,
        db: Arc<Mutex<Connection>>,
        fetcher: Fetcher,
        worker: WorkerHandle,
    ) -> Self {
        AppState {
            auth,
            db,
            fetcher,
            worker,
            image_permits: Arc::new(Semaphore::new(IMAGE_PERMITS)),
            full_text_permits: Arc::new(Semaphore::new(FULL_TEXT_PERMITS)),
        }
    }

    pub fn lock_db(&self) -> MutexGuard<'_, Connection> {
        lock_db(&self.db)
    }

    pub async fn acquire_image_permit(&self) -> Option<OwnedSemaphorePermit> {
        acquire_permit(&self.image_permits, IMAGE_PERMIT_WAIT).await
    }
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

async fn acquire_permit(permits: &Arc<Semaphore>, wait: Duration) -> Option<OwnedSemaphorePermit> {
    let acquired = tokio::time::timeout(wait, Arc::clone(permits).acquire_owned()).await;
    acquired.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const SHORT_WAIT: Duration = Duration::from_millis(20);

    fn poisoned_db() -> Mutex<Connection> {
        let db = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let holder = Arc::clone(&db);
        let _ = thread::spawn(move || {
            let _guard = holder.lock().unwrap();
            panic!("poison the mutex");
        })
        .join();
        assert!(db.is_poisoned());
        Arc::into_inner(db).unwrap()
    }

    #[test]
    fn lock_db_recovers_from_a_poisoned_mutex() {
        let db = poisoned_db();
        let answer: i64 = lock_db(&db)
            .query_row("SELECT 42", [], |row| row.get(0))
            .unwrap();
        assert_eq!(answer, 42);
    }

    #[test]
    fn now_is_after_2020() {
        assert!(now() > 1_577_836_800);
    }

    #[tokio::test]
    async fn permit_is_granted_while_one_is_free() {
        let permits = Arc::new(Semaphore::new(1));
        let permit = acquire_permit(&permits, SHORT_WAIT).await;
        assert!(permit.is_some());
        assert_eq!(permits.available_permits(), 0);
    }

    #[tokio::test]
    async fn permit_wait_gives_up_when_all_permits_are_taken() {
        let permits = Arc::new(Semaphore::new(1));
        let held = acquire_permit(&permits, SHORT_WAIT).await;
        assert!(acquire_permit(&permits, SHORT_WAIT).await.is_none());
        drop(held);
        assert!(acquire_permit(&permits, SHORT_WAIT).await.is_some());
    }
}
