mod client;
pub mod ntfy;
#[cfg(test)]
mod ntfy_tests;
pub mod plan;
pub mod pushover;
#[cfg(test)]
mod pushover_tests;
#[cfg(test)]
mod run_tests;
pub mod text;
#[cfg(test)]
mod text_tests;

use crate::clock::Clock;
use crate::state::lock_db;
use crate::store::channels::{self, Channel, Problem, Service};
use crate::store::deliveries::{self, Waiting};
use crate::store::settings::{self, Settings};
use plan::{PAIR_PACE, Planner, Step, TEST_PATIENCE};
use reqwest::Client;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep_until};

const PUSHOVER_URL: &str = "https://api.pushover.net/1/messages.json";
const DATABASE_REST: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub text: String,
    pub link: Option<String>,
    pub good: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    Failed(Problem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tested {
    Delivered,
    Failed(Problem),
    TooSoon,
    NotSetUp,
}

#[derive(Default)]
struct Lane {
    planner: Mutex<Planner>,
    wake: Notify,
}

impl Lane {
    fn planner(&self) -> MutexGuard<'_, Planner> {
        self.planner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum Route<'a> {
    Ntfy(ntfy::Target<'a>),
    Pushover(pushover::Target<'a>),
}

impl<'a> Route<'a> {
    fn new(channel: &'a Channel, settings: &'a Settings, pushover_url: &'a str) -> Option<Self> {
        let route = match channel.service {
            Service::Ntfy => Route::Ntfy(ntfy::Target {
                url: settings.ntfy_url.as_deref()?,
                token: settings.ntfy_token.as_deref(),
                topic: &channel.target,
            }),
            Service::Pushover => Route::Pushover(pushover::Target {
                url: pushover_url,
                token: settings.pushover_token.as_deref()?,
                user: &channel.target,
            }),
        };
        Some(route)
    }

    async fn send(&self, client: &Client, message: &Message) -> Sent {
        match self {
            Route::Ntfy(target) => ntfy::send(client, target, message).await,
            Route::Pushover(target) => pushover::send(client, target, message).await,
        }
    }
}

#[derive(Clone)]
pub struct Notifier {
    db: Arc<Mutex<Connection>>,
    client: Client,
    pushover_url: Arc<str>,
    clock: Clock,
    ntfy_lane: Arc<Lane>,
    pushover_lane: Arc<Lane>,
}

impl Notifier {
    pub fn new(db: Arc<Mutex<Connection>>, clock: Clock) -> Notifier {
        Notifier {
            db,
            client: client::build(),
            pushover_url: Arc::from(PUSHOVER_URL),
            clock,
            ntfy_lane: Arc::default(),
            pushover_lane: Arc::default(),
        }
    }

    pub fn with_pushover_url(self, url: &str) -> Notifier {
        Notifier {
            pushover_url: Arc::from(url),
            ..self
        }
    }

    pub fn wake(&self) {
        self.ntfy_lane.wake.notify_one();
        self.pushover_lane.wake.notify_one();
    }

    pub fn retry_now(&self, conn: &Connection, service: Service) -> rusqlite::Result<()> {
        deliveries::forgive(conn, service)?;
        let lane = self.lane(service);
        lane.planner().retry_now();
        lane.wake.notify_one();
        Ok(())
    }

    pub async fn test(&self, channel: Channel) -> rusqlite::Result<Tested> {
        let lane = self.lane(channel.service);
        let settings = self.timed(|conn, _| settings::load(conn)).await?;
        if Route::new(&channel, &settings, &self.pushover_url).is_none() {
            return Ok(Tested::NotSetUp);
        }
        let id = channel.id;
        let Some(user) = self.with_db(move |conn| channels::owner(conn, id)).await? else {
            return Ok(Tested::NotSetUp);
        };
        if !lane.planner().admit_test(user, Instant::now()) {
            return Ok(Tested::TooSoon);
        }
        if !self.take_test_turn(channel.service).await? {
            return Ok(Tested::TooSoon);
        }
        let Some(channel) = self
            .with_db(move |conn| channels::sendable(conn, id))
            .await?
        else {
            return Ok(Tested::NotSetUp);
        };
        let settings = self.timed(|conn, _| settings::load(conn)).await?;
        let Some(route) = Route::new(&channel, &settings, &self.pushover_url) else {
            return Ok(Tested::NotSetUp);
        };
        let message = text::test_message(channel.lang, settings.base_url.as_deref());
        if let Sent::Failed(problem) = route.send(&self.client, &message).await {
            return Ok(Tested::Failed(problem));
        }
        self.timed(move |conn, now| deliveries::tested(conn, id, now))
            .await?;
        lane.planner().test_delivered(id);
        lane.wake.notify_one();
        Ok(Tested::Delivered)
    }

    async fn take_test_turn(&self, service: Service) -> rusqlite::Result<bool> {
        let lane = self.lane(service);
        let give_up = Instant::now() + TEST_PATIENCE;
        loop {
            let waiting = self
                .with_db(move |conn| deliveries::waiting(conn, service))
                .await?;
            let turn = lane.planner().take_test_turn(&waiting, Instant::now());
            let Err(next) = turn else {
                return Ok(true);
            };
            if next > give_up {
                return Ok(false);
            }
            sleep_until(next).await;
        }
    }

    pub async fn run(self, service: Service, mut stop: watch::Receiver<bool>) {
        let lane = self.lane(service);
        if let Err(error) = self.recall(service).await {
            forge_log::log!("notification database error: {error}");
        }
        while !*stop.borrow() {
            let until = match self.next_step(service).await {
                Ok(Step::Send(row)) => {
                    if *stop.borrow() {
                        return;
                    }
                    let Err(error) = self.deliver(lane, &row).await else {
                        continue;
                    };
                    Some(database_rest(&error))
                }
                Ok(Step::Wait(until)) => Some(until),
                Ok(Step::Idle) => None,
                Err(error) => Some(database_rest(&error)),
            };
            tokio::select! {
                () = alarm(until) => {}
                () = lane.wake.notified() => {}
                () = stopped(&mut stop) => return,
            }
        }
    }

    fn lane(&self, service: Service) -> &Arc<Lane> {
        match service {
            Service::Ntfy => &self.ntfy_lane,
            Service::Pushover => &self.pushover_lane,
        }
    }

    async fn recall(&self, service: Service) -> rusqlite::Result<()> {
        let (refused, sent, now) = self
            .timed(move |conn, now| {
                let after = now - PAIR_PACE.as_secs() as i64;
                let sent = deliveries::sent_after(conn, service, after)?;
                Ok((deliveries::refused_channels(conn, service)?, sent, now))
            })
            .await?;
        let mut planner = self.lane(service).planner();
        let started = Instant::now();
        for channel in refused {
            planner.refused(channel, started);
        }
        for pair in sent {
            let elapsed = (now - pair.at).max(0) as u64;
            let left = Duration::from_secs(PAIR_PACE.as_secs() + 1 - elapsed);
            planner.hold_pair((pair.check_id, pair.channel_id), started + left);
        }
        Ok(())
    }

    async fn next_step(&self, service: Service) -> rusqlite::Result<Step> {
        let waiting = self
            .timed(move |conn, _| {
                deliveries::delete_for_disabled_users(conn)?;
                deliveries::waiting(conn, service)
            })
            .await?;
        Ok(self.lane(service).planner().next(&waiting, Instant::now()))
    }

    async fn deliver(&self, lane: &Arc<Lane>, row: &Waiting) -> rusqlite::Result<()> {
        let id = row.id;
        let shared = lane.clone();
        let (letter, generation, now) = self
            .timed(move |conn, now| {
                let letter = deliveries::letter(conn, id)?;
                Ok((letter, shared.planner().generation(), now))
            })
            .await?;
        let Some(letter) = letter else {
            return Ok(());
        };
        let Some(route) = Route::new(&letter.channel, &letter.settings, &self.pushover_url) else {
            lane.planner().rejected(row.channel_id, Instant::now());
            return Ok(());
        };
        let message = text::message(&letter, now);
        let sent_at = Instant::now();
        match route.send(&self.client, &message).await {
            Sent::Delivered => {
                lane.planner().delivered(row, sent_at);
                let row = row.clone();
                self.with_db(move |conn| deliveries::delivered(conn, &row, now))
                    .await
            }
            Sent::Failed(problem) => {
                let failure = Failure {
                    row: row.clone(),
                    problem,
                    at: letter.at,
                    generation,
                };
                self.note_failure(lane.clone(), failure).await
            }
        }
    }

    async fn note_failure(&self, lane: Arc<Lane>, failure: Failure) -> rusqlite::Result<()> {
        let clock = self.clock.clone();
        self.with_db(move |conn| {
            let now = clock.settle(conn)?;
            let transaction = conn.transaction()?;
            hold_back(&transaction, &lane, &failure)?;
            let channel = failure.row.channel_id;
            channels::set_problem(&transaction, channel, Some(failure.problem), now)?;
            transaction.commit()
        })
        .await
    }

    async fn timed<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection, i64) -> rusqlite::Result<T> + Send + 'static,
    ) -> rusqlite::Result<T> {
        let clock = self.clock.clone();
        self.with_db(move |conn| {
            let now = clock.settle(conn)?;
            work(conn, now)
        })
        .await
    }

    async fn with_db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> rusqlite::Result<T> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || work(&mut lock_db(&db)))
            .await
            .expect("notification database task failed")
    }
}

struct Failure {
    row: Waiting,
    problem: Problem,
    at: i64,
    generation: u64,
}

fn hold_back(conn: &Connection, lane: &Lane, failure: &Failure) -> rusqlite::Result<()> {
    let mut planner = lane.planner();
    if planner.generation() != failure.generation {
        return Ok(());
    }
    let channel = failure.row.channel_id;
    let now = Instant::now();
    match failure.problem {
        Problem::Refused(_) => {
            planner.refused(channel, now);
            return deliveries::refuse(conn, failure.row.id, failure.at);
        }
        Problem::Status(400..=499) => planner.rejected(channel, now),
        _ => planner.unreachable(channel, now),
    }
    Ok(())
}

fn database_rest(error: &rusqlite::Error) -> Instant {
    forge_log::log!("notification database error: {error}");
    Instant::now() + DATABASE_REST
}

async fn alarm(until: Option<Instant>) {
    match until {
        Some(until) => sleep_until(until).await,
        None => std::future::pending().await,
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}
