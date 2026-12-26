use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const OPEN_QUESTIONS: usize = 64;

const TOKEN_BYTES: usize = 16;
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Default)]
struct Devices {
    tokens: HashMap<String, i64>,
    permits: HashMap<i64, Arc<Semaphore>>,
}

#[derive(Default)]
pub struct DeviceMap {
    devices: Mutex<Devices>,
}

impl DeviceMap {
    pub fn replace(&self, tokens: Vec<(String, i64)>) {
        self.lock().tokens = tokens.into_iter().collect();
    }

    pub fn insert(&self, token: &str, id: i64) {
        self.lock().tokens.insert(token.to_owned(), id);
    }

    pub fn remove(&self, id: i64) {
        let mut devices = self.lock();
        devices.tokens.retain(|_, owner| *owner != id);
        devices.permits.remove(&id);
    }

    pub fn find(&self, token: &str) -> Option<i64> {
        self.lock().tokens.get(token).copied()
    }

    pub fn permit(&self, id: i64) -> Option<OwnedSemaphorePermit> {
        let semaphore = self
            .lock()
            .permits
            .entry(id)
            .or_insert_with(|| Arc::new(Semaphore::new(OPEN_QUESTIONS)))
            .clone();
        semaphore.try_acquire_owned().ok()
    }

    fn lock(&self) -> MutexGuard<'_, Devices> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn new_token() -> String {
    let mut bytes = [0; TOKEN_BYTES];
    getrandom::fill(&mut bytes).expect("random source unavailable");
    base64_url(&bytes)
}

fn base64_url(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(group);
        for index in 0..=chunk.len() {
            let sextet = (bits >> (18 - 6 * index)) & 63;
            text.push(char::from(BASE64_URL[sextet as usize]));
        }
    }
    text
}
