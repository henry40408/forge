use super::cache::{self, Cache};
use super::rules::{Rules, Verdict};
use super::upstream::Upstreams;
use super::wire::{self, Parsed, Query};
use crate::logs::{Entry, LogQueue, Outcome, Reason};
use crate::state::now;
use std::net::IpAddr;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Instant;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const OPEN_QUESTIONS: usize = 512;
const RESOLVER_ARPA: &[u8] = b"\x08resolver\x04arpa\x00";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Unregistered(IpAddr),
    Device(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Stream,
}

pub struct Dns {
    rules: RwLock<Arc<Rules>>,
    pub cache: Cache,
    pub upstreams: Upstreams,
    pub log: LogQueue,
    questions: Arc<Semaphore>,
}

pub enum Step {
    Done(Option<Vec<u8>>),
    AskUpstream(Pending),
}

pub struct Pending {
    query: Query,
    client: Client,
    cache_generation: u64,
    _permit: OwnedSemaphorePermit,
}

#[derive(Clone, Copy)]
struct Client {
    source: Source,
    transport: Transport,
}

struct Resolution {
    reply: Vec<u8>,
    outcome: Outcome,
    reason: Option<Reason>,
}

impl Resolution {
    fn allowed(reply: Vec<u8>, reason: Option<Reason>) -> Self {
        Resolution {
            reply,
            outcome: Outcome::Allowed,
            reason,
        }
    }

    fn blocked(query: &Query, reason: Reason) -> Self {
        Resolution {
            reply: wire::blocked(query),
            outcome: Outcome::Blocked,
            reason: Some(reason),
        }
    }

    fn failed(query: &Query, reason: Reason) -> Self {
        Resolution {
            reply: wire::without_records(query, wire::SERVFAIL),
            outcome: Outcome::Failed,
            reason: Some(reason),
        }
    }
}

impl Dns {
    pub fn new(rules: Rules, upstreams: Upstreams, log: LogQueue) -> Self {
        Dns {
            rules: RwLock::new(Arc::new(rules)),
            cache: Cache::new(cache::CAPACITY),
            upstreams,
            log,
            questions: Arc::new(Semaphore::new(OPEN_QUESTIONS)),
        }
    }

    pub fn rules(&self) -> Arc<Rules> {
        Arc::clone(&self.rules.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn set_rules(&self, rules: Rules) {
        let rules = Arc::new(rules);
        let old = std::mem::replace(
            &mut *self.rules.write().unwrap_or_else(PoisonError::into_inner),
            rules,
        );
        drop(old);
    }

    pub fn start(self: &Arc<Self>, packet: &[u8], source: Source, transport: Transport) -> Step {
        let query = match wire::parse_query(packet) {
            Parsed::Query(query) => query,
            Parsed::Reply(reply) => return Step::Done(Some(reply)),
            Parsed::Ignore => return Step::Done(None),
        };
        let client = Client { source, transport };
        if let Some(resolution) = self.answer_locally(&query) {
            return Step::Done(Some(self.conclude(&query, client, resolution)));
        }
        let Ok(permit) = Arc::clone(&self.questions).try_acquire_owned() else {
            let resolution = Resolution::failed(&query, Reason::TooManyQuestions);
            return Step::Done(Some(self.conclude(&query, client, resolution)));
        };
        Step::AskUpstream(Pending {
            query,
            client,
            cache_generation: self.cache.generation(),
            _permit: permit,
        })
    }

    pub async fn finish(self: Arc<Self>, pending: Pending) -> Vec<u8> {
        let resolution = self.ask_upstreams(&pending).await;
        self.conclude(&pending.query, pending.client, resolution)
    }

    fn answer_locally(&self, query: &Query) -> Option<Resolution> {
        if is_resolver_discovery(query) {
            let reply = wire::without_records(query, wire::NOERROR);
            return Some(Resolution::allowed(reply, None));
        }
        if let Some(reason) = self.block_reason(query) {
            return Some(Resolution::blocked(query, reason));
        }
        let reply = self.cache.reply(query, Instant::now())?;
        Some(Resolution::allowed(reply, Some(Reason::Cache)))
    }

    fn block_reason(&self, query: &Query) -> Option<Reason> {
        if query.qclass != wire::CLASS_IN {
            return None;
        }
        match self.rules().judge(&query.name) {
            Verdict::BlockedByOwn(domain) => Some(Reason::OwnDomain(domain)),
            Verdict::BlockedByLists(lists) => Some(Reason::Lists(lists)),
            Verdict::Pass | Verdict::AllowedByOwn(_) | Verdict::AllowedByList => None,
        }
    }

    async fn ask_upstreams(&self, pending: &Pending) -> Resolution {
        let query = &pending.query;
        let Some(answer) = self.upstreams.ask(query).await else {
            return Resolution::failed(query, Reason::NoReply);
        };
        let generation = pending.cache_generation;
        self.cache.store(query, &answer, Instant::now(), generation);
        Resolution::allowed(wire::reply(query, &answer, 0), Some(Reason::Upstream))
    }

    fn conclude(&self, query: &Query, client: Client, resolution: Resolution) -> Vec<u8> {
        self.log.push(Entry {
            at: now(),
            source: client.source,
            name: query.name.clone(),
            outcome: resolution.outcome,
            reason: resolution.reason,
        });
        match client.transport {
            Transport::Udp => wire::fit_udp(query, resolution.reply),
            Transport::Stream => resolution.reply,
        }
    }
}

fn is_resolver_discovery(query: &Query) -> bool {
    query
        .name
        .self_and_parents()
        .any(|name| name == RESOLVER_ARPA)
}
