mod auth;
mod config;
mod cookies;
mod db;
mod html;
mod password;
mod routes;
mod sessions;
mod setup_code;
mod users;

use rusqlite::Connection;
use std::net::SocketAddr;
use std::process::ExitCode;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = config::from_env()?;
    let conn = db::open(&config.database_path)?;
    let setup_code =
        initial_setup_code(&conn).map_err(|error| format!("cannot count users: {error}"))?;
    let state = routes::AppState::new(conn, config.trusted_proxies, setup_code);
    serve(config.addr, state).await
}

fn initial_setup_code(conn: &Connection) -> rusqlite::Result<Option<String>> {
    if users::count(conn)? != 0 {
        return Ok(None);
    }
    let code = setup_code::generate();
    eprintln!("setup code: {code}");
    Ok(Some(code))
}

async fn serve(addr: SocketAddr, state: routes::AppState) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("cannot listen on {addr}: {error}"))?;
    eprintln!("listening on {addr}");
    let app = routes::router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .await
        .map_err(|error| format!("server error: {error}"))
}
