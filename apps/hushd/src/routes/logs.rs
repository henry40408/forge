use super::{blocking, rule_notice};
use crate::dns::name::Name;
use crate::pages::logs::{LogQuery, LogRow, LogsView, logs_page};
use crate::state::{AppState, lock_db};
use crate::store;
use crate::store::logs::{Filter, Row, Viewable};
use auth::CurrentUser;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use rusqlite::Connection;
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new().route("/logs", get(show))
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    state.dns.log.flush().await;
    let query = LogQuery::from_pairs(params.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let who = viewable(&current);
    let view = blocking(move || {
        let conn = lock_db(&state.db);
        let mut view = load_view(&conn, &state, &who, query)?;
        if who.is_admin {
            view.notice = rule_notice(&conn, &state, &params)?;
        }
        Ok(view)
    })
    .await?;
    Ok(logs_page(current.viewer, &view))
}

pub(super) async fn rejected(
    current: &CurrentUser,
    state: AppState,
    query: LogQuery,
    error: String,
) -> Result<Html<String>, StatusCode> {
    let who = viewable(current);
    let mut view = blocking(move || load_view(&lock_db(&state.db), &state, &who, query)).await?;
    view.error = Some(error);
    Ok(logs_page(current.viewer, &view))
}

fn viewable(current: &CurrentUser) -> Viewable {
    Viewable {
        user_id: current.id,
        is_admin: current.viewer.is_admin,
    }
}

fn load_view(
    conn: &Connection,
    state: &AppState,
    who: &Viewable,
    query: LogQuery,
) -> rusqlite::Result<LogsView> {
    let filter = Filter {
        text: query.text.clone(),
        outcome: query.outcome,
        before: query.before,
    };
    let page = store::logs::page(conn, who, &filter)?;
    let rows = page
        .rows
        .into_iter()
        .map(|row| log_row(state, row))
        .collect();
    Ok(LogsView {
        query,
        rows,
        has_more: page.has_more,
        notice: None,
        error: None,
    })
}

fn log_row(state: &AppState, row: Row) -> LogRow {
    let blocked_now =
        Name::from_text(&row.name).is_ok_and(|name| state.dns.rules().judge(&name).is_blocked());
    LogRow { row, blocked_now }
}
