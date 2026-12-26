use crate::store;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const JUMP: i64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub wall: i64,
    pub monotonic: i64,
}

impl Reading {
    fn offset(self) -> i64 {
        self.wall - self.monotonic
    }
}

#[derive(Clone)]
pub struct Clock {
    read: Arc<dyn Fn() -> Reading + Send + Sync>,
    offset: Arc<Mutex<i64>>,
}

impl Clock {
    pub fn system() -> Clock {
        let started = Instant::now();
        Clock::with(move || {
            let since_epoch = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is before 1970");
            Reading {
                wall: since_epoch.as_secs() as i64,
                monotonic: started.elapsed().as_secs() as i64,
            }
        })
    }

    pub fn with(read: impl Fn() -> Reading + Send + Sync + 'static) -> Clock {
        let offset = read().offset();
        Clock {
            read: Arc::new(read),
            offset: Arc::new(Mutex::new(offset)),
        }
    }

    pub fn wall(&self) -> i64 {
        (self.read)().wall
    }

    pub fn settle(&self, conn: &mut Connection) -> rusqlite::Result<i64> {
        let reading = (self.read)();
        let mut offset = self.offset.lock().unwrap_or_else(PoisonError::into_inner);
        let moved = reading.offset() - *offset;
        if moved.abs() > JUMP {
            store::checks::restart(conn, reading.wall, moved)?;
            *offset = reading.offset();
        }
        Ok(reading.wall)
    }
}
