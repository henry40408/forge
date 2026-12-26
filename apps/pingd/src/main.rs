mod checks;
mod clock;
#[cfg(test)]
mod clock_tests;
mod config;
mod html;
mod listener;
#[cfg(test)]
mod listener_tests;
#[cfg(test)]
mod main_tests;
mod notify;
mod pages;
mod ping;
#[cfg(test)]
mod ping_tests;
mod routes;
mod shutdown;
mod state;
mod store;
mod time;
mod watch;
#[cfg(test)]
mod watch_tests;

use auth::Auth;
use axum::Router;
use axum::serve::ListenerExt;
use clock::Clock;
use listener::LimitedListener;
use notify::Notifier;
use ping::Rates;
use rusqlite::Connection;
use shutdown::Signals;
use state::AppState;
use std::future::IntoFuture;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::channels::Service;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};
use watch::{Alarm, Watch};

const APP_NAME: &str = "pingd";
const VERSION: &str = match option_env!("FORGE_VERSION") {
    Some(version) => version,
    None => "dev",
};
const MIGRATIONS: &[&str] = &[
    auth::MIGRATIONS[0],
    auth::MIGRATIONS[1],
    auth::MIGRATIONS[2],
    include_str!("../migrations/0001_pingd.sql"),
    include_str!("../migrations/0002_ntfy_login.sql"),
    include_str!("../migrations/0003_exit_code.sql"),
];

const DRAIN_LIMIT: Duration = Duration::from_secs(4);

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|info| forge_log::log!("{info}")));
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            forge_log::log!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    forge_log::log!("{APP_NAME} {VERSION}");
    let config = config::from_env()?;
    let mut conn = db_migrate::open(&config.database_path, MIGRATIONS)?;
    let clock = Clock::system();
    store::checks::restart(&mut conn, clock.wall(), 0)
        .map_err(|error| format!("cannot restart the checks: {error}"))?;
    let state = build_state((conn, clock), config.trusted_proxies)?;
    let runtime = build_runtime()?;
    runtime.block_on(serve(config.addr, state))?;
    runtime.shutdown_background();
    Ok(())
}

fn build_state(
    (conn, clock): (Connection, Clock),
    trusted_proxies: Vec<IpAddr>,
) -> Result<AppState, String> {
    let db = Arc::new(Mutex::new(conn));
    let auth = Auth::new(Arc::clone(&db), trusted_proxies, html::page)
        .map_err(|error| format!("cannot count users: {error}"))?;
    Ok(AppState {
        auth,
        db: Arc::clone(&db),
        alarm: Alarm::default(),
        notifier: Notifier::new(db, clock.clone()),
        rates: Arc::new(Rates::default()),
        clock,
    })
}

fn build_runtime() -> Result<Runtime, String> {
    Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start a runtime: {error}"))
}

async fn serve(addr: SocketAddr, state: AppState) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("cannot listen on {addr}: {error}"))?;
    let signals = shutdown::install()?;
    let local = listener
        .local_addr()
        .map_err(|error| format!("cannot read listen address: {error}"))?;
    forge_log::log!("listening on {local}");
    let routes = ping::router(state.clone()).merge(routes::router(state.clone()));
    let app = ping::guard(routes);
    run_until_signal((listener, signals), app, state).await;
    Ok(())
}

async fn run_until_signal(
    (listener, signals): (TcpListener, Signals),
    app: Router,
    state: AppState,
) {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let watcher = Watch {
        db: state.db,
        alarm: state.alarm,
        notifier: state.notifier.clone(),
        clock: state.clock,
    };
    let watcher = tokio::spawn(watcher.run(stopped.clone()));
    let ntfy = state.notifier.clone().run(Service::Ntfy, stopped.clone());
    let ntfy = tokio::spawn(ntfy);
    let pushover = state.notifier.run(Service::Pushover, stopped.clone());
    let pushover = tokio::spawn(pushover);
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    let mut http_stopped = stopped;
    let listener = LimitedListener::new(listener).tap_io(|_| {});
    let http = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = http_stopped.wait_for(|stop| *stop).await;
    });
    let http = tokio::spawn(http.into_future());
    signals.requested().await;
    stop.send_replace(true);
    let drained = tokio::time::timeout(DRAIN_LIMIT, async {
        tokio::join!(http, watcher, ntfy, pushover)
    })
    .await;
    if drained.is_err() {
        forge_log::log!("shutdown limit reached");
    }
}
