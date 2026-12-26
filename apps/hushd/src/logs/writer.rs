use super::{CAPACITY, Entry, Message};
use crate::state::lock_db;
use crate::store::logs;
use rusqlite::Connection;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const BATCH: usize = 5_000;
pub const MAX_ROWS: i64 = 1_000_000;
pub const KEEP_SECONDS: i64 = 7 * 86_400;

const WRITE_EVERY: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);
const DAY: Duration = Duration::from_secs(86_400);
const DELETE_CHUNK: i64 = 1_000;
const PAUSE: Duration = Duration::from_millis(20);
const PATIENCE: Duration = Duration::from_secs(1);
const WAL_LIMIT: i64 = 4 * 1024 * 1024;

pub fn spawn(
    db: Arc<Mutex<Connection>>,
    receiver: Receiver<Message>,
    clock: fn() -> i64,
) -> JoinHandle<()> {
    limit_wal(&lock_db(&db));
    let writer = Writer {
        db,
        clock,
        pending: Vec::new(),
        written_at: Instant::now(),
        chores: Chores::new(),
    };
    std::thread::spawn(move || writer.run(&receiver))
}

fn limit_wal(conn: &Connection) {
    if let Err(error) = conn.pragma_update(None, "journal_size_limit", WAL_LIMIT) {
        forge_log::log!("cannot limit the journal size: {error}");
    }
}

struct Writer {
    db: Arc<Mutex<Connection>>,
    clock: fn() -> i64,
    pending: Vec<Entry>,
    written_at: Instant,
    chores: Chores,
}

impl Writer {
    fn run(mut self, receiver: &Receiver<Message>) {
        loop {
            let mut quiet = false;
            match receiver.recv_timeout(self.wait()) {
                Ok(Message::Entry(entry)) => self.add(entry),
                Ok(Message::Flush(done)) => {
                    self.write();
                    let _ = done.send(());
                }
                Ok(Message::Stop) => return self.finish(receiver),
                Err(RecvTimeoutError::Disconnected) => return self.write(),
                Err(RecvTimeoutError::Timeout) => quiet = true,
            }
            if self.written_at.elapsed() >= WRITE_EVERY {
                self.write();
            }
            if self.chores.may_step(quiet) {
                self.chores.step(&self.db, (self.clock)());
            }
        }
    }

    fn wait(&self) -> Duration {
        let until_write = WRITE_EVERY.saturating_sub(self.written_at.elapsed());
        self.chores
            .rest_left()
            .map_or(until_write, |rest| rest.min(until_write))
    }

    fn add(&mut self, entry: Entry) {
        self.pending.push(entry);
        if self.pending.len() >= BATCH {
            self.write();
        }
    }

    fn write(&mut self) {
        self.written_at = Instant::now();
        if self.pending.is_empty() {
            return;
        }
        if let Err(error) = logs::insert(&mut lock_db(&self.db), &self.pending, MAX_ROWS) {
            forge_log::log!("cannot write {} log entries: {error}", self.pending.len());
        }
        self.pending.clear();
    }

    fn finish(mut self, receiver: &Receiver<Message>) {
        let mut waiting = Vec::new();
        for message in receiver.try_iter().take(CAPACITY) {
            match message {
                Message::Entry(entry) => self.pending.push(entry),
                Message::Flush(done) => waiting.push(done),
                Message::Stop => {}
            }
        }
        self.write();
        for done in waiting {
            let _ = done.send(());
        }
    }
}

struct Chores {
    next_step_at: Instant,
    hourly_at: Option<Instant>,
    daily_at: Option<Instant>,
    old_rows: bool,
    orphans: bool,
}

impl Chores {
    fn new() -> Self {
        Chores {
            next_step_at: Instant::now(),
            hourly_at: None,
            daily_at: None,
            old_rows: false,
            orphans: false,
        }
    }

    fn has_work(&self) -> bool {
        self.old_rows || self.orphans || is_due(self.hourly_at, HOUR) || is_due(self.daily_at, DAY)
    }

    fn rest_left(&self) -> Option<Duration> {
        self.has_work()
            .then(|| self.next_step_at.saturating_duration_since(Instant::now()))
    }

    fn may_step(&self, quiet: bool) -> bool {
        let overdue = Instant::now().checked_duration_since(self.next_step_at);
        self.has_work() && overdue.is_some_and(|overdue| quiet || overdue >= PATIENCE)
    }

    fn step(&mut self, db: &Mutex<Connection>, now: i64) {
        let started = Instant::now();
        self.run_next(db, now);
        self.next_step_at = Instant::now() + started.elapsed().max(PAUSE);
    }

    fn run_next(&mut self, db: &Mutex<Connection>, now: i64) {
        if is_due(self.hourly_at, HOUR) {
            self.hourly_at = Some(Instant::now());
            self.old_rows = true;
            self.orphans = true;
        }
        if self.old_rows {
            let result = logs::delete_older(&lock_db(db), now - KEEP_SECONDS, DELETE_CHUNK);
            self.old_rows = more_left(result);
            return;
        }
        if self.orphans {
            let result = logs::delete_orphans(&lock_db(db), DELETE_CHUNK);
            self.orphans = more_left(result);
            return;
        }
        if is_due(self.daily_at, DAY) {
            self.daily_at = Some(Instant::now());
            if let Err(error) = logs::delete_unused_texts(&lock_db(db)) {
                forge_log::log!("cannot delete unused log texts: {error}");
            }
        }
    }
}

fn is_due(last: Option<Instant>, every: Duration) -> bool {
    last.is_none_or(|at| at.elapsed() >= every)
}

fn more_left(result: rusqlite::Result<bool>) -> bool {
    result.unwrap_or_else(|error| {
        forge_log::log!("cannot delete old log rows: {error}");
        false
    })
}
