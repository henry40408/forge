use super::images::article_url;
use crate::excerpt::searchable_text;
use crate::full_text::{self, FullTextError};
use crate::state::{AppState, now};
use crate::store::articles;
use crate::store::full_texts::{self, NewFullText};
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use tokio::task;
use url::Url;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/articles/{id}/full-text", post(fetch))
        .route("/articles/{id}/full-text/delete", post(delete))
        .route_layer(middleware::from_fn(require_same_origin))
}

struct Job {
    user_id: i64,
    article_id: i64,
    url: Url,
}

enum Outcome {
    Saved,
    Gone,
    Failed(FullTextError),
}

async fn fetch(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, StatusCode> {
    let Path(article_id) = path.map_err(|_| StatusCode::NOT_FOUND)?;
    let url = web_url(&state, current.id, article_id)?.ok_or(StatusCode::NOT_FOUND)?;
    let permit = state.full_text_permits.clone().acquire_owned().await;
    let permit = permit.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let job = Job {
        user_id: current.id,
        article_id,
        url,
    };
    let outcome = task::spawn_blocking(move || {
        let _permit = permit;
        fetch_and_save(&state, &job)
    })
    .await
    .map_err(|error| {
        forge_log::log!("background task error: {error}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?
    .map_err(internal)?;
    respond(article_id, outcome)
}

fn web_url(state: &AppState, user_id: i64, article_id: i64) -> Result<Option<Url>, StatusCode> {
    let article =
        articles::find_for_user(&state.lock_db(), user_id, article_id).map_err(internal)?;
    Ok(article.as_ref().and_then(article_url))
}

fn fetch_and_save(state: &AppState, job: &Job) -> rusqlite::Result<Outcome> {
    let content = match full_text::fetch(&state.fetcher, &job.url) {
        Ok(content) => content,
        Err(error) => return Ok(Outcome::Failed(error)),
    };
    let text = searchable_text(&content);
    let new = NewFullText {
        user_id: job.user_id,
        article_id: job.article_id,
        content: &content,
        text: &text,
        fetched_at: now(),
    };
    if !full_texts::save(&mut state.lock_db(), &new)? {
        return Ok(Outcome::Gone);
    }
    Ok(Outcome::Saved)
}

fn respond(article_id: i64, outcome: Outcome) -> Result<Response, StatusCode> {
    let target = match outcome {
        Outcome::Saved => article_path(article_id),
        Outcome::Gone => return Err(StatusCode::NOT_FOUND),
        Outcome::Failed(error) => format!(
            "{}?error={}#full-text",
            article_path(article_id),
            error.code()
        ),
    };
    Ok(Redirect::to(&target).into_response())
}

async fn delete(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, StatusCode> {
    let Path(article_id) = path.map_err(|_| StatusCode::NOT_FOUND)?;
    if !full_texts::delete(&mut state.lock_db(), current.id, article_id).map_err(internal)? {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Redirect::to(&article_path(article_id)).into_response())
}

fn article_path(article_id: i64) -> String {
    format!("/articles/{article_id}")
}

fn internal(error: rusqlite::Error) -> StatusCode {
    forge_log::log!("database error: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}
