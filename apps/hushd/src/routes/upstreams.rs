use super::{Admin, FORM_BODY_LIMIT, blocking, form_value};
use crate::dns::upstream::address::Address;
use crate::pages::upstreams::{AddFailure, Notice, Upstream, UpstreamsView, upstreams_page};
use crate::state::{AppState, lock_db};
use crate::store;
use crate::store::upstreams::{Added, Direction};
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route("/upstreams", post(add))
        .route("/upstreams/{id}/move", post(move_one))
        .route("/upstreams/{id}/delete", post(delete))
        .route_layer(DefaultBodyLimit::max(FORM_BODY_LIMIT))
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new().route("/upstreams", get(show)).merge(changes)
}

async fn show(
    Admin(current): Admin,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let view = blocking(move || {
        let mut view = load_view(&lock_db(&state.db), &state)?;
        view.notice = notice(&view.upstreams, &params);
        Ok(view)
    })
    .await?;
    Ok(upstreams_page(current.viewer, &view))
}

fn load_view(conn: &Connection, state: &AppState) -> rusqlite::Result<UpstreamsView> {
    let upstreams = store::upstreams::all(conn)?
        .into_iter()
        .map(|row| Upstream {
            id: row.id,
            health: state.dns.upstreams.health(&row.address),
            latency: state.dns.upstreams.latency(&row.address),
            address: row.address,
        })
        .collect();
    Ok(UpstreamsView {
        upstreams,
        notice: None,
        rejected: None,
    })
}

fn notice(upstreams: &[Upstream], params: &HashMap<String, String>) -> Option<Notice> {
    let listed = |key: &str| {
        let id: i64 = params.get(key)?.parse().ok()?;
        upstreams
            .iter()
            .enumerate()
            .find(|(_, upstream)| upstream.id == id)
    };
    if let Some((_, upstream)) = listed("added") {
        return Some(Notice::Added(upstream.address.clone()));
    }
    if let Some((index, upstream)) = listed("moved") {
        return Some(Notice::Moved {
            address: upstream.address.clone(),
            priority: index + 1,
        });
    }
    params.contains_key("deleted").then_some(Notice::Deleted)
}

fn apply_upstreams(conn: &Connection, state: &AppState) -> rusqlite::Result<()> {
    let addresses = store::upstreams::all(conn)?
        .into_iter()
        .map(|row| row.address)
        .collect();
    state.dns.upstreams.replace(addresses);
    state.dns.cache.clear();
    Ok(())
}

async fn add(
    Admin(current): Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let typed = form_value(&body, "address");
    let Some(address) = Address::parse(&typed) else {
        return rejected(&current, state, (AddFailure::Invalid, typed)).await;
    };
    let worker = state.clone();
    let added = blocking(move || add_upstream(&worker, &address)).await?;
    let failure = match added {
        Added::Upstream(id) => {
            return Ok(Redirect::to(&format!("/upstreams?added={id}")).into_response());
        }
        Added::AlreadyAdded => AddFailure::AlreadyAdded,
        Added::TooMany => AddFailure::TooMany,
    };
    rejected(&current, state, (failure, typed)).await
}

fn add_upstream(state: &AppState, address: &Address) -> rusqlite::Result<Added> {
    let mut conn = lock_db(&state.db);
    let added = store::upstreams::add(&mut conn, address)?;
    if let Added::Upstream(_) = added {
        apply_upstreams(&conn, state)?;
    }
    Ok(added)
}

async fn rejected(
    current: &CurrentUser,
    state: AppState,
    rejection: (AddFailure, String),
) -> Result<Response, StatusCode> {
    let mut view = blocking(move || load_view(&lock_db(&state.db), &state)).await?;
    view.rejected = Some(rejection);
    Ok((
        StatusCode::BAD_REQUEST,
        upstreams_page(current.viewer, &view),
    )
        .into_response())
}

async fn move_one(
    Admin(_): Admin,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    body: Bytes,
) -> Result<Redirect, StatusCode> {
    let Ok(Path(id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let direction = match form_value(&body, "direction").as_str() {
        "up" => Direction::Up,
        "down" => Direction::Down,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let moved = blocking(move || {
        let mut conn = lock_db(&state.db);
        let moved = store::upstreams::move_one(&mut conn, id, direction)?;
        if moved {
            apply_upstreams(&conn, &state)?;
        }
        Ok(moved)
    })
    .await?;
    if !moved {
        return Ok(Redirect::to("/upstreams"));
    }
    Ok(Redirect::to(&format!("/upstreams?moved={id}")))
}

async fn delete(
    Admin(_): Admin,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Redirect, StatusCode> {
    let Ok(Path(id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let deleted = blocking(move || {
        let conn = lock_db(&state.db);
        let deleted = store::upstreams::delete(&conn, id)?;
        if deleted {
            apply_upstreams(&conn, &state)?;
        }
        Ok(deleted)
    })
    .await?;
    if !deleted {
        return Ok(Redirect::to("/upstreams"));
    }
    Ok(Redirect::to("/upstreams?deleted=1"))
}
