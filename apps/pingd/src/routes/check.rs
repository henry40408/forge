use super::address::address_from_host;
use super::{Id, blocking, changes, has_code, not_found};
use crate::checks::events;
use crate::pages::check::{ChannelChoice, CheckView, Notice, ReportAddress, check_page};
use crate::pages::confirm::{Doomed, confirm_page};
use crate::state::{AppState, lock_db};
use crate::store::checks::Check;
use crate::store::{channels, checks, projects, reports, settings};
use auth::CurrentUser;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::HOST;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/checks/{id}/pause", post(pause))
        .route("/checks/{id}/resume", post(resume))
        .route("/checks/{id}/renew", post(renew))
        .route("/checks/{id}/channels", post(choose_channels))
        .route("/checks/{id}/delete", post(delete));
    Router::new()
        .route("/checks/{id}", get(show))
        .route("/checks/{id}/delete", get(confirm_delete))
        .merge(changes(posts))
}

struct Asked {
    user: i64,
    check: i64,
    host: Option<String>,
    params: HashMap<String, String>,
}

async fn show(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let asked = Asked {
        user: current.id,
        check: id,
        host: headers
            .get(HOST)
            .and_then(|host| host.to_str().ok())
            .map(str::to_owned),
        params,
    };
    let view = blocking(move || {
        let now = state.clock.wall();
        load_view(&lock_db(&state.db), &asked, now)
    })
    .await?;
    let Some(view) = view else {
        return Ok(not_found(current.viewer));
    };
    let page = check_page(current.viewer, &view);
    Ok(page.into_response())
}

fn load_view(conn: &Connection, asked: &Asked, now: i64) -> rusqlite::Result<Option<CheckView>> {
    let Some(check) = checks::find(conn, asked.user, asked.check)? else {
        return Ok(None);
    };
    let Some(project) = projects::find(conn, asked.user, check.project_id)? else {
        return Ok(None);
    };
    let enabled = channels::enabled(conn, check.id)?;
    let channels = channels::rows(conn, project.id)?
        .into_iter()
        .map(|row| ChannelChoice {
            on: enabled.contains(&row.channel.id),
            row,
        })
        .collect();
    let before = asked
        .params
        .get("before")
        .and_then(|before| before.parse().ok());
    let base_url = settings::load(conn)?.base_url;
    Ok(Some(CheckView {
        history: reports::page(conn, check.id, before)?,
        is_older: before.is_some(),
        address: report_address(base_url, asked.host.as_deref(), check.uuid),
        notice: notice(&check, &asked.params),
        project,
        check,
        channels,
        now,
    }))
}

fn report_address(base_url: Option<String>, host: Option<&str>, uuid: Uuid) -> ReportAddress {
    let is_set = base_url.is_some();
    let base = base_url
        .or_else(|| host.and_then(address_from_host))
        .unwrap_or_default();
    ReportAddress {
        url: format!("{base}/ping/{uuid}"),
        is_set,
    }
}

fn notice(check: &Check, params: &HashMap<String, String>) -> Option<Notice> {
    let subject = &check.subject;
    [
        ("added", Notice::Added, subject.times.last_at.is_none()),
        ("saved", Notice::Saved, true),
        ("paused", Notice::Paused, subject.paused),
        ("resumed", Notice::Resumed, !subject.paused),
        ("renewed", Notice::Renewed, true),
        ("channels", Notice::Channels, true),
    ]
    .into_iter()
    .find(|(key, _, agrees)| *agrees && has_code(params, key))
    .map(|(_, notice, _)| notice)
}

async fn owned(
    state: AppState,
    (user, id): (i64, i64),
    work: impl FnOnce(&mut Connection, &AppState, Check) -> rusqlite::Result<()> + Send + 'static,
) -> Result<bool, StatusCode> {
    blocking(move || {
        let mut conn = lock_db(&state.db);
        let Some(check) = checks::find(&conn, user, id)? else {
            return Ok(false);
        };
        work(&mut conn, &state, check)?;
        Ok(true)
    })
    .await
}

fn back_to(current: &CurrentUser, found: bool, to: &str) -> Response {
    if !found {
        return not_found(current.viewer);
    }
    Redirect::to(to).into_response()
}

async fn pause(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let found = owned(state, (current.id, id), move |conn, state, _| {
        let now = state.clock.settle(conn)?;
        checks::pause(conn, id, now)?;
        state.alarm.wake();
        Ok(())
    })
    .await?;
    Ok(back_to(&current, found, &format!("/checks/{id}?paused=1")))
}

async fn resume(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let found = owned(state, (current.id, id), move |conn, state, _| {
        let now = state.clock.settle(conn)?;
        checks::change(conn, id, |subject| events::resume(subject, now), now)?;
        state.alarm.wake();
        state.notifier.wake();
        Ok(())
    })
    .await?;
    Ok(back_to(&current, found, &format!("/checks/{id}?resumed=1")))
}

async fn renew(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let found = owned(state, (current.id, id), move |conn, _, _| {
        checks::renew(conn, id)
    })
    .await?;
    Ok(back_to(&current, found, &format!("/checks/{id}?renewed=1")))
}

async fn choose_channels(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let chosen: Vec<i64> = url::form_urlencoded::parse(&body)
        .filter(|(key, _)| key == "on")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    let found = owned(state, (current.id, id), move |conn, _, check| {
        let allowed: Vec<i64> = channels::rows(conn, check.project_id)?
            .into_iter()
            .map(|row| row.channel.id)
            .filter(|channel| chosen.contains(channel))
            .collect();
        channels::enable_only(conn, id, &allowed)
    })
    .await?;
    Ok(back_to(
        &current,
        found,
        &format!("/checks/{id}?channels=1"),
    ))
}

async fn confirm_delete(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let check = blocking(move || checks::find(&lock_db(&state.db), user, id)).await?;
    let Some(check) = check else {
        return Ok(not_found(current.viewer));
    };
    let doomed = Doomed::Check {
        id,
        name: check.name,
    };
    Ok(confirm_page(current.viewer, &doomed).into_response())
}

async fn delete(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let project = blocking(move || {
        let conn = lock_db(&state.db);
        let Some(check) = checks::find(&conn, user, id)? else {
            return Ok(None);
        };
        checks::delete(&conn, id)?;
        state.alarm.wake();
        Ok(Some(check.project_id))
    })
    .await?;
    let Some(project) = project else {
        return Ok(not_found(current.viewer));
    };
    Ok(Redirect::to(&format!("/projects/{project}?deleted=1")).into_response())
}
