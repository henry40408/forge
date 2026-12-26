use super::super::transport::{random_id, read_message, write_message};
use crate::dns::wire::{self, Query};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout_at};

type Waiting = HashMap<u16, oneshot::Sender<Vec<u8>>>;

pub(super) enum Lost {
    Closed,
    NoReply,
}

pub(super) struct Connection {
    inbox: Arc<Inbox>,
    outbox: mpsc::UnboundedSender<Vec<u8>>,
    task: AbortHandle,
}

struct Inbox {
    waiting: Mutex<Option<Waiting>>,
    received: AtomicU64,
}

struct Slot<'a> {
    inbox: &'a Inbox,
    id: u16,
}

impl Connection {
    pub fn start(
        stream: impl AsyncRead + AsyncWrite + Send + 'static,
        runtime: &Handle,
    ) -> Arc<Self> {
        let inbox = Arc::new(Inbox {
            waiting: Mutex::new(Some(HashMap::new())),
            received: AtomicU64::new(0),
        });
        let (outbox, outgoing) = mpsc::unbounded_channel();
        let task = runtime.spawn(run(stream, inbox.clone(), outgoing));
        Arc::new(Self {
            inbox,
            outbox,
            task: task.abort_handle(),
        })
    }

    pub fn is_closed(&self) -> bool {
        self.inbox.waiting().is_none()
    }

    pub async fn exchange(&self, query: &Query, deadline: Instant) -> Result<(Vec<u8>, u16), Lost> {
        let (slot, reply) = self.inbox.reserve().ok_or(Lost::Closed)?;
        let received_before = self.inbox.received.load(Ordering::Relaxed);
        self.outbox
            .send(wire::upstream_query(query, slot.id))
            .map_err(|_| Lost::Closed)?;
        let Ok(reply) = timeout_at(deadline, reply).await else {
            self.close_if_silent_since(received_before);
            return Err(Lost::NoReply);
        };
        let message = reply.map_err(|_| Lost::Closed)?;
        Ok((message, slot.id))
    }

    fn close_if_silent_since(&self, received_before: u64) {
        if self.inbox.received.load(Ordering::Relaxed) == received_before {
            self.close();
        }
    }

    fn close(&self) {
        self.task.abort();
        self.inbox.close();
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl Inbox {
    fn waiting(&self) -> MutexGuard<'_, Option<Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reserve(&self) -> Option<(Slot<'_>, oneshot::Receiver<Vec<u8>>)> {
        let mut waiting = self.waiting();
        let waiting = waiting.as_mut()?;
        let mut id = random_id();
        while waiting.contains_key(&id) {
            id = random_id();
        }
        let (sender, receiver) = oneshot::channel();
        waiting.insert(id, sender);
        Some((Slot { inbox: self, id }, receiver))
    }

    fn deliver(&self, message: Vec<u8>) {
        self.received.fetch_add(1, Ordering::Relaxed);
        let Some(&id) = message.first_chunk::<2>() else {
            return;
        };
        let sender = self
            .waiting()
            .as_mut()
            .and_then(|waiting| waiting.remove(&u16::from_be_bytes(id)));
        if let Some(sender) = sender {
            let _ = sender.send(message);
        }
    }

    fn close(&self) {
        self.waiting().take();
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(waiting) = self.inbox.waiting().as_mut() {
            waiting.remove(&self.id);
        }
    }
}

async fn run(
    stream: impl AsyncRead + AsyncWrite + Send + 'static,
    inbox: Arc<Inbox>,
    mut outgoing: mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let receiving = async {
        while let Ok(message) = read_message(&mut reader).await {
            inbox.deliver(message);
        }
    };
    let sending = async {
        while let Some(message) = outgoing.recv().await {
            if write_message(&mut writer, &message).await.is_err() {
                break;
            }
        }
    };
    tokio::select! {
        () = receiving => {}
        () = sending => {}
    }
    inbox.close();
}
