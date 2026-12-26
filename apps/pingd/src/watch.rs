use crate::clock::Clock;
use crate::state::lock_db;
use crate::store::channels::{self, Problem};
use crate::store::{checks, deliveries, reports};
use crate::time::span::DAY;
use rusqlite::Connection;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use tokio::time::sleep;

const LONGEST_SLEEP: Duration = Duration::from_secs(30);
const CHECKS_PER_STEP: usize = 100;
const ORPHANS_PER_STEP: usize = 50;

#[derive(Clone, Default)]
pub struct Alarm(Arc<Notify>);

impl Alarm {
    pub fn wake(&self) {
        self.0.notify_one();
    }

    async fn rung(&self) {
        self.0.notified().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stepped {
    pub queued: bool,
    pub until_deadline: Option<i64>,
}

pub fn step(conn: &mut Connection, clock: &Clock) -> rusqlite::Result<Stepped> {
    let now = clock.settle(conn)?;
    deliveries::delete_for_disabled_users(conn)?;
    give_up(conn, now)?;
    let ticked = checks::tick(conn, now, CHECKS_PER_STEP)?;
    let next = checks::next_deadline(conn)?;
    Ok(Stepped {
        queued: ticked > 0,
        until_deadline: next.map(|deadline| deadline.saturating_sub(now).max(0)),
    })
}

fn give_up(conn: &mut Connection, now: i64) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    for channel in deliveries::delete_older(&transaction, now - DAY)? {
        channels::set_problem(&transaction, channel, Some(Problem::GaveUp), now)?;
    }
    transaction.commit()
}

pub struct Watch {
    pub db: Arc<Mutex<Connection>>,
    pub alarm: Alarm,
    pub notifier: crate::notify::Notifier,
    pub clock: Clock,
}

impl Watch {
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let mut sweeping = true;
        while !*stop.borrow() {
            let pause = self.until_next().await;
            let rest = self.sweep(&mut sweeping).await;
            tokio::select! {
                () = sleep(rest.map_or(pause, |rest| rest.min(pause))) => {}
                () = self.alarm.rung() => sweeping = true,
                _ = stop.wait_for(|stop| *stop) => return,
            }
        }
    }

    async fn until_next(&self) -> Duration {
        let clock = self.clock.clone();
        let Some(stepped) = self.on_database(move |conn| step(conn, &clock)).await else {
            return LONGEST_SLEEP;
        };
        if stepped.queued {
            self.notifier.wake();
        }
        stepped.until_deadline.map_or(LONGEST_SLEEP, |seconds| {
            Duration::from_secs(seconds as u64).min(LONGEST_SLEEP)
        })
    }

    async fn sweep(&self, sweeping: &mut bool) -> Option<Duration> {
        if !*sweeping {
            return None;
        }
        let swept = self
            .on_database(|conn| {
                let started = Instant::now();
                let more = reports::delete_orphans(conn, ORPHANS_PER_STEP)?;
                Ok(more.then(|| started.elapsed()))
            })
            .await
            .flatten();
        *sweeping = swept.is_some();
        swept
    }

    async fn on_database<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Option<T> {
        let db = Arc::clone(&self.db);
        match tokio::task::spawn_blocking(move || work(&mut lock_db(&db))).await {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                forge_log::log!("database error: {error}");
                None
            }
            Err(error) => {
                forge_log::log!("background task error: {error}");
                None
            }
        }
    }
}
