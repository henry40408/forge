mod config;
mod devices;
#[cfg(test)]
mod devices_tests;
mod dns;
mod html;
mod listener;
#[cfg(test)]
mod listener_tests;
mod lists;
mod logs;
#[cfg(test)]
mod main_tests;
mod pages;
mod profile;
#[cfg(test)]
mod profile_tests;
mod routes;
mod runtime;
#[cfg(test)]
mod runtime_tests;
mod shutdown;
mod state;
mod store;
#[cfg(test)]
mod support_tests;

use auth::Auth;
use axum::Router;
use axum::serve::ListenerExt;
use devices::DeviceMap;
use dns::resolve::Dns;
use dns::rules::{Keys, ListRules, Rules};
use dns::server::{self, Listeners};
use dns::upstream::Upstreams;
use dns::upstream::address::Address;
use listener::LimitedListener;
use lists::fetch::Fetcher;
use lists::refresh::Refresher;
use logs::LogQueue;
use rusqlite::Connection;
use shutdown::Signals;
use state::AppState;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;

const APP_NAME: &str = "hushd";
const VERSION: &str = match option_env!("FORGE_VERSION") {
    Some(version) => version,
    None => "dev",
};
const MIGRATIONS: &[&str] = &[
    auth::MIGRATIONS[0],
    auth::MIGRATIONS[1],
    auth::MIGRATIONS[2],
    include_str!("../migrations/0001_hushd.sql"),
];

const DNS_THREADS: usize = 2;
const DRAIN_LIMIT: Duration = Duration::from_secs(4);
const JOURNAL_SIZE_LIMIT: &str = "PRAGMA journal_size_limit = 4194304";

struct Stored {
    rules: Rules,
    devices: DeviceMap,
    upstreams: Vec<Address>,
}

struct Network {
    signals: Signals,
    http: TcpListener,
    dns: Listeners,
}

struct Service {
    app: Router,
    dns: Arc<Dns>,
    log: LogQueue,
}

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
    let conn = db_migrate::open(&config.database_path, MIGRATIONS)?;
    let pages = build_runtime(Builder::new_multi_thread())?;
    let stored = load(&conn).map_err(|error| format!("cannot load the database: {error}"))?;
    let db = Arc::new(Mutex::new(conn));
    let auth = Auth::new(Arc::clone(&db), config.trusted_proxies, html::page)
        .map_err(|error| format!("cannot count users: {error}"))?;
    let mut dns_builder = Builder::new_multi_thread();
    dns_builder.worker_threads(DNS_THREADS);
    let dns_runtime = build_runtime(dns_builder)?;
    let (log, entries) = logs::queue(logs::CAPACITY);
    let upstreams = Upstreams::new(dns_runtime.handle().clone(), stored.upstreams);
    let dns = Arc::new(Dns::new(stored.rules, upstreams, log.clone()));
    let devices = Arc::new(stored.devices);
    let lists = Refresher::new(
        Arc::clone(&db),
        Arc::clone(&dns),
        Fetcher::new(),
        state::now,
    );
    let state = AppState {
        auth,
        db: Arc::clone(&db),
        dns: Arc::clone(&dns),
        devices: Arc::clone(&devices),
        lists: lists.clone(),
    };
    let web = runtime::on_runtime(routes::router(state), pages.handle().clone());
    let app = routes::doh::router(Arc::clone(&dns), devices).merge(web);
    let network = dns_runtime.block_on(listen(config.addr, &config.dns_addresses))?;
    let writer = logs::writer::spawn(db, entries, state::now);
    pages.spawn(lists.run_daily());
    let service = Service {
        app,
        dns,
        log: log.clone(),
    };
    dns_runtime.block_on(serve(network, service));
    log.stop();
    if writer.join().is_err() {
        forge_log::log!("log writer failed");
    }
    pages.shutdown_background();
    dns_runtime.shutdown_background();
    Ok(())
}

fn build_runtime(mut builder: Builder) -> Result<Runtime, String> {
    builder
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start a runtime: {error}"))
}

fn load(conn: &Connection) -> rusqlite::Result<Stored> {
    conn.query_row(JOURNAL_SIZE_LIMIT, [], |_| Ok(()))?;
    let rules = load_rules(conn)?;
    let devices = DeviceMap::default();
    devices.replace(store::devices::active_tokens(conn)?);
    let upstreams = store::upstreams::all(conn)?
        .into_iter()
        .map(|row| row.address)
        .collect();
    Ok(Stored {
        rules,
        devices,
        upstreams,
    })
}

fn load_rules(conn: &Connection) -> rusqlite::Result<Rules> {
    let mut rules = Rules::new(Keys::default());
    for list in store::lists::all(conn)? {
        let Some(body) = store::lists::body(conn, list.id)? else {
            continue;
        };
        match lists::parse::parse(&body) {
            Ok(parsed) => {
                let built = ListRules::build(rules.keys(), list.id, &list.name, &parsed.rules);
                rules = rules.with_list(built);
            }
            Err(error) => forge_log::log!("cannot load list {}: {error:?}", list.id),
        }
    }
    Ok(rules.with_own(&store::domains::all(conn)?))
}

async fn listen(http: SocketAddr, dns: &[SocketAddr]) -> Result<Network, String> {
    let listener = TcpListener::bind(http)
        .await
        .map_err(|error| format!("cannot listen on {http}: {error}"))?;
    let listeners = server::bind(dns).await?;
    let signals = shutdown::install()?;
    log_addresses(&listener, &listeners)
        .map_err(|error| format!("cannot read listen address: {error}"))?;
    Ok(Network {
        signals,
        http: listener,
        dns: listeners,
    })
}

fn log_addresses(http: &TcpListener, dns: &Listeners) -> std::io::Result<()> {
    forge_log::log!("listening on {}", http.local_addr()?);
    for socket in &dns.udp {
        forge_log::log!("dns listening on {}", socket.local_addr()?);
    }
    Ok(())
}

async fn serve(network: Network, service: Service) {
    let (stop, stopped) = watch::channel(false);
    let dns = tokio::spawn(server::serve(service.dns, network.dns, stopped.clone()));
    let app = service
        .app
        .into_make_service_with_connect_info::<SocketAddr>();
    let mut http_stopped = stopped;
    let listener = LimitedListener::new(network.http).tap_io(|_| {});
    let http = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = http_stopped.wait_for(|stop| *stop).await;
    });
    let http = tokio::spawn(http.into_future());
    network.signals.requested().await;
    let log = service.log;
    tokio::spawn(async move { log.flush().await });
    stop.send_replace(true);
    let drained = tokio::time::timeout(DRAIN_LIMIT, async { tokio::join!(dns, http) }).await;
    if drained.is_err() {
        forge_log::log!("shutdown limit reached");
    }
}
