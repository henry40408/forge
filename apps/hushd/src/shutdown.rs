use std::time::Duration;
use tokio::signal::unix::{Signal, SignalKind, signal};

const LIMIT: Duration = Duration::from_secs(5);

pub struct Signals {
    terminate: Signal,
    interrupt: Signal,
}

pub fn install() -> Result<Signals, String> {
    let terminate = signal(SignalKind::terminate())
        .map_err(|error| format!("cannot handle SIGTERM: {error}"))?;
    let interrupt = signal(SignalKind::interrupt())
        .map_err(|error| format!("cannot handle SIGINT: {error}"))?;
    Ok(Signals {
        terminate,
        interrupt,
    })
}

impl Signals {
    pub async fn requested(mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
        }
        forge_log::log!("shutting down");
        start_limit();
    }
}

fn start_limit() {
    std::thread::spawn(|| {
        std::thread::sleep(LIMIT);
        forge_log::log!("shutdown limit reached");
        std::process::exit(0);
    });
}
