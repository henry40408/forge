pub mod writer;

use crate::dns::name::Name;
use crate::dns::resolve::Source;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CAPACITY: usize = 20_000;

const FLUSH_WAIT: Duration = Duration::from_secs(1);
const FULL_RETRY: Duration = Duration::from_millis(10);
const REPORT_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allowed = 0,
    Blocked = 1,
    Failed = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    OwnDomain(Name),
    Lists(Arc<[Arc<str>]>),
    NoReply,
    TooManyQuestions,
    Cache,
    Upstream,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub at: i64,
    pub source: Source,
    pub name: Name,
    pub outcome: Outcome,
    pub reason: Option<Reason>,
}

pub enum Message {
    Entry(Entry),
    Flush(tokio::sync::oneshot::Sender<()>),
    Stop,
}

#[derive(Default)]
struct Drops {
    count: AtomicU64,
    reported_at: Mutex<Option<Instant>>,
}

impl Drops {
    fn report(&self) {
        if self.count.load(Ordering::Relaxed) == 0 {
            return;
        }
        let Ok(mut reported_at) = self.reported_at.try_lock() else {
            return;
        };
        if reported_at.is_some_and(|at| at.elapsed() < REPORT_EVERY) {
            return;
        }
        let count = self.count.swap(0, Ordering::Relaxed);
        forge_log::log!("log queue full: dropped {count} entries");
        *reported_at = Some(Instant::now());
    }
}

#[derive(Clone)]
pub struct LogQueue {
    sender: SyncSender<Message>,
    drops: Arc<Drops>,
}

impl LogQueue {
    pub fn push(&self, entry: Entry) {
        if self.sender.try_send(Message::Entry(entry)).is_err() {
            self.drops.count.fetch_add(1, Ordering::Relaxed);
        }
        self.drops.report();
    }

    pub async fn flush(&self) {
        let _ = tokio::time::timeout(FLUSH_WAIT, self.write_now()).await;
    }

    async fn write_now(&self) {
        let (done, written) = tokio::sync::oneshot::channel();
        let mut message = Message::Flush(done);
        while let Err(TrySendError::Full(back)) = self.sender.try_send(message) {
            message = back;
            tokio::time::sleep(FULL_RETRY).await;
        }
        let _ = written.await;
    }

    pub fn stop(&self) {
        let Err(TrySendError::Full(message)) = self.sender.try_send(Message::Stop) else {
            return;
        };
        let sender = self.sender.clone();
        std::thread::spawn(move || sender.send(message));
    }
}

pub fn queue(capacity: usize) -> (LogQueue, Receiver<Message>) {
    let (sender, receiver) = sync_channel(capacity);
    let drops = Arc::default();
    (LogQueue { sender, drops }, receiver)
}

#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod writer_tests;
