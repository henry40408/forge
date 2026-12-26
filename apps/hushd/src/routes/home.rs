use super::blocking;
use crate::dns::upstream::Health;
use crate::pages::home::{HomeView, UpstreamAlert, home_page};
use crate::state::{AppState, lock_db, now};
use crate::store;
use crate::store::logs::Viewable;
use auth::CurrentUser;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use rusqlite::Connection;

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(show))
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
) -> Result<Html<String>, StatusCode> {
    state.dns.log.flush().await;
    let who = Viewable {
        user_id: current.id,
        is_admin: current.viewer.is_admin,
    };
    let view = blocking(move || load_view(&lock_db(&state.db), &state, &who)).await?;
    Ok(home_page(current.viewer, &view))
}

fn load_view(conn: &Connection, state: &AppState, who: &Viewable) -> rusqlite::Result<HomeView> {
    let lists = store::lists::all(conn)?;
    let has_lists = !lists.is_empty();
    let failed_lists = lists
        .into_iter()
        .filter(|list| who.is_admin && list.failed)
        .map(|list| list.name)
        .collect();
    let upstream_alert = if who.is_admin {
        upstream_alert(conn, state)?
    } else {
        None
    };
    Ok(HomeView {
        upstream_alert,
        failed_lists,
        has_lists,
        overview: store::logs::overview(conn, who, now())?,
    })
}

fn upstream_alert(conn: &Connection, state: &AppState) -> rusqlite::Result<Option<UpstreamAlert>> {
    let upstreams = store::upstreams::all(conn)?;
    if upstreams.is_empty() {
        return Ok(Some(UpstreamAlert::NoneConfigured));
    }
    let down: Vec<String> = upstreams
        .iter()
        .filter(|row| state.dns.upstreams.health(&row.address) == Health::Down)
        .map(|row| row.address.to_string())
        .collect();
    if down.len() == upstreams.len() {
        return Ok(Some(UpstreamAlert::AllDown));
    }
    Ok((!down.is_empty()).then_some(UpstreamAlert::SomeDown(down)))
}
