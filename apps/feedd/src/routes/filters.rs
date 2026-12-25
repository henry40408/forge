use super::{blocking, form_value};
use crate::pages::filters::{FiltersView, filters_page};
use crate::pages::search::SearchInput;
use crate::query;
use crate::state::AppState;
use crate::store::filters::{self, AddOutcome};
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, Redirect};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use url::form_urlencoded::Serializer;

const FORM_BODY_LIMIT: usize = 16 * 1024;

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route(
            "/filters",
            post(add).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route("/filters/{rule_id}/delete", post(delete))
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new().route("/filters", get(show)).merge(changes)
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(mut params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let deleted = params.remove("deleted");
    let view = blocking(move || load_view(&state.lock_db(), current.id, deleted)).await?;
    Ok(filters_page(current.viewer, &view))
}

fn load_view(
    conn: &Connection,
    user_id: i64,
    deleted: Option<String>,
) -> rusqlite::Result<FiltersView> {
    Ok(FiltersView {
        rules: filters::list(conn, user_id)?,
        deleted: confirmed_deletion(conn, user_id, deleted)?,
    })
}

fn confirmed_deletion(
    conn: &Connection,
    user_id: i64,
    deleted: Option<String>,
) -> rusqlite::Result<Option<String>> {
    let Some(query) = deleted
        .map(|raw| query::collapse(&raw))
        .filter(|text| query::parse(text, 0).is_ok_and(|parsed| parsed.is_rule()))
    else {
        return Ok(None);
    };
    let still_a_rule = filters::find(conn, user_id, &query)?.is_some();
    Ok((!still_a_rule).then_some(query))
}

async fn add(
    current: CurrentUser,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Redirect, StatusCode> {
    let input = SearchInput {
        q: query::collapse(&form_value(&body, "q")),
        utc_offset: String::new(),
    };
    if input.q.is_empty() {
        return Ok(Redirect::to(&input.url(&[])));
    }
    let raw = input.q.clone();
    let outcome = blocking(move || filters::add(&mut state.lock_db(), current.id, &raw)).await?;
    let filtered = match outcome {
        AddOutcome::Added | AddOutcome::Exists => "1",
        AddOutcome::Full | AddOutcome::NotARule => "",
    };
    Ok(Redirect::to(&input.url(&[("filtered", filtered)])))
}

async fn delete(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Redirect, StatusCode> {
    let Ok(Path(rule_id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let deleted =
        blocking(move || filters::delete(&mut state.lock_db(), current.id, rule_id)).await?;
    let Some(deleted) = deleted else {
        return Ok(Redirect::to("/filters"));
    };
    let query = Serializer::new(String::new())
        .append_pair("deleted", &deleted)
        .finish();
    Ok(Redirect::to(&format!("/filters?{query}")))
}
