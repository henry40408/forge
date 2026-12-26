use super::{blocking, changes, checked_name, form_value, has_code};
use crate::pages::home::{HomeView, TOO_MANY, home_page};
use crate::pages::{NAME_TAKEN, Rejected};
use crate::state::{AppState, lock_db};
use crate::store::{Saved, projects};
use auth::CurrentUser;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    let added = changes(Router::new().route("/projects", post(add)));
    Router::new().route("/", get(show)).merge(added)
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let mut view = load_view(state, current.id).await?;
    view.deleted = has_code(&params, "deleted");
    Ok(home_page(current.viewer, &view))
}

async fn load_view(state: AppState, user: i64) -> Result<HomeView, StatusCode> {
    let projects = blocking(move || {
        let now = state.clock.wall();
        projects::overviews(&lock_db(&state.db), user, now)
    })
    .await?;
    Ok(HomeView {
        projects,
        deleted: false,
        rejected: None,
    })
}

async fn add(
    current: CurrentUser,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let typed = form_value(&body, "name");
    let name = match checked_name(&typed) {
        Ok(name) => name,
        Err(error) => {
            let rejection = Rejected {
                error,
                field: Some("name"),
                typed,
            };
            return rejected(&current, state, rejection).await;
        }
    };
    let (db, user) = (state.db.clone(), current.id);
    let saved = blocking(move || projects::add(&mut lock_db(&db), user, &name)).await?;
    let (error, field) = match saved {
        Saved::Id(id) => {
            return Ok(Redirect::to(&format!("/projects/{id}?added=1")).into_response());
        }
        Saved::NameTaken => (NAME_TAKEN, Some("name")),
        Saved::TooMany => (TOO_MANY, None),
        Saved::Gone => return Err(StatusCode::NOT_FOUND),
    };
    rejected(
        &current,
        state,
        Rejected {
            error,
            field,
            typed,
        },
    )
    .await
}

async fn rejected(
    current: &CurrentUser,
    state: AppState,
    rejection: Rejected,
) -> Result<Response, StatusCode> {
    let mut view = load_view(state, current.id).await?;
    view.rejected = Some(rejection);
    Ok((StatusCode::BAD_REQUEST, home_page(current.viewer, &view)).into_response())
}
