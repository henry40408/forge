use super::name::Name;
use super::wire::{self, Answer, Query};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub const CAPACITY: usize = 8 * 1024 * 1024;
pub const MAX_MESSAGE: usize = 4096;
pub const MAX_LIFETIME: u32 = 86_400;

const ENTRY_OVERHEAD: usize = 128;
const KEY_FIXED: usize = 6;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    name: Name,
    qtype: u16,
    qclass: u16,
    dnssec_ok: bool,
    checking_disabled: bool,
}

impl Key {
    fn of(query: &Query) -> Key {
        Key {
            name: query.name.clone(),
            qtype: query.qtype,
            qclass: query.qclass,
            dnssec_ok: query.edns.is_some_and(|edns| edns.dnssec_ok),
            checking_disabled: query.checking_disabled,
        }
    }

    fn size(&self) -> usize {
        self.name.as_wire().len() + KEY_FIXED
    }
}

struct Entry {
    answer: Arc<Answer>,
    stored: Instant,
    expires: Instant,
    size: usize,
}

#[derive(Default)]
struct Entries {
    map: HashMap<Key, Entry>,
    size: usize,
    generation: u64,
}

impl Entries {
    fn insert(&mut self, key: Key, entry: Entry) {
        self.size += entry.size;
        if let Some(old) = self.map.insert(key, entry) {
            self.size -= old.size;
        }
    }

    fn remove(&mut self, key: &Key) {
        if let Some(old) = self.map.remove(key) {
            self.size -= old.size;
        }
    }

    fn drop_expired(&mut self, now: Instant) {
        let size = &mut self.size;
        self.map.retain(|_, entry| {
            let keep = entry.expires > now;
            if !keep {
                *size -= entry.size;
            }
            keep
        });
    }

    fn shrink_to(&mut self, target: usize) {
        let Some(newest_dropped) = self.newest_to_drop(target) else {
            return;
        };
        let size = &mut self.size;
        self.map.retain(|_, entry| {
            let keep = *size <= target || entry.stored > newest_dropped;
            if !keep {
                *size -= entry.size;
            }
            keep
        });
    }

    fn newest_to_drop(&self, target: usize) -> Option<Instant> {
        let mut oldest_first: Vec<(Instant, usize)> = self
            .map
            .values()
            .map(|entry| (entry.stored, entry.size))
            .collect();
        oldest_first.sort_unstable();
        let mut left = self.size;
        oldest_first
            .into_iter()
            .take_while(|(_, size)| {
                let too_big = left > target;
                left = left.saturating_sub(*size);
                too_big
            })
            .last()
            .map(|(stored, _)| stored)
    }
}

pub struct Cache {
    capacity: usize,
    entries: Mutex<Entries>,
}

impl Cache {
    pub fn new(capacity: usize) -> Self {
        Cache {
            capacity,
            entries: Mutex::default(),
        }
    }

    pub fn reply(&self, query: &Query, now: Instant) -> Option<Vec<u8>> {
        let (answer, age) = self.fresh(&Key::of(query), now)?;
        Some(wire::reply(query, &answer, age))
    }

    fn fresh(&self, key: &Key, now: Instant) -> Option<(Arc<Answer>, u32)> {
        let entries = self.lock();
        let entry = entries.map.get(key).filter(|entry| entry.expires > now)?;
        let age = now.saturating_duration_since(entry.stored).as_secs();
        Some((entry.answer.clone(), u32::try_from(age).unwrap_or(u32::MAX)))
    }

    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn store(&self, query: &Query, answer: &Answer, now: Instant, generation: u64) {
        let Some(lifetime) = answer.lifetime.filter(|&lifetime| lifetime > 0) else {
            return;
        };
        if answer.message.len() > MAX_MESSAGE {
            return;
        }
        let key = Key::of(query);
        let offsets = size_of_val(answer.ttl_offsets.as_slice());
        let size = key.size() + answer.message.len() + offsets + ENTRY_OVERHEAD;
        if size > self.capacity {
            return;
        }
        let entry = Entry {
            answer: Arc::new(answer.clone()),
            stored: now,
            expires: now + Duration::from_secs(u64::from(lifetime.min(MAX_LIFETIME))),
            size,
        };
        let mut entries = self.lock();
        if entries.generation != generation {
            return;
        }
        entries.remove(&key);
        if entries.size + size > self.capacity {
            entries.drop_expired(now);
        }
        if entries.size + size > self.capacity {
            let most_free = self.capacity - self.capacity / 10;
            entries.shrink_to(most_free.min(self.capacity - size));
        }
        entries.insert(key, entry);
    }

    pub fn clear(&self) {
        let mut entries = self.lock();
        *entries = Entries {
            generation: entries.generation + 1,
            ..Entries::default()
        };
    }

    pub fn size(&self) -> usize {
        self.lock().size
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
