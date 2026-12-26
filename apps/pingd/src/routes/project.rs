use super::{Id, blocking, changes, checked_name, form_value, has_code, not_found};
use crate::pages::confirm::{Doomed, confirm_page};
use crate::pages::project::{Notice, ProjectView, project_page};
use crate::pages::project_settings::{ProjectSettingsView, project_settings_page};
use crate::pages::{NAME_TAKEN, Rejected};
use crate::state::{AppState, lock_db};
use crate::store::projects::Project;
use crate::store::{Saved, channels, checks, projects};
use auth::CurrentUser;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/projects/{id}/rename", post(rename))
        .route("/projects/{id}/delete", post(delete));
    Router::new()
        .route("/projects/{id}", get(show))
        .route("/projects/{id}/settings", get(show_settings))
        .route("/projects/{id}/delete", get(confirm_delete))
        .merge(changes(posts))
}

async fn find(state: &AppState, user: i64, id: i64) -> Result<Option<Project>, StatusCode> {
    let db = state.db.clone();
    blocking(move || projects::find(&lock_db(&db), user, id)).await
}

async fn show(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let view = blocking(move || {
        let now = state.clock.wall();
        let conn = lock_db(&state.db);
        let Some(project) = projects::find(&conn, user, id)? else {
            return Ok(None);
        };
        let mut view = ProjectView {
            project,
            checks: checks::list(&conn, id, now)?,
            channels: channels::rows(&conn, id)?,
            notice: None,
            now,
        };
        view.notice = notice(&view, &params);
        Ok(Some(view))
    })
    .await?;
    let Some(view) = view else {
        return Ok(not_found(current.viewer));
    };
    Ok(project_page(current.viewer, &view).into_response())
}

fn notice(view: &ProjectView, params: &HashMap<String, String>) -> Option<Notice> {
    let is_empty = view.checks.is_empty() && view.channels.is_empty();
    if is_empty && has_code(params, "added") {
        return Some(Notice::Added);
    }
    has_code(params, "deleted").then_some(Notice::CheckDeleted)
}

async fn show_settings(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    let Some(project) = find(&state, current.id, id).await? else {
        return Ok(not_found(current.viewer));
    };
    let view = ProjectSettingsView {
        project,
        renamed: has_code(&params, "renamed"),
        rejected: None,
    };
    Ok(project_settings_page(current.viewer, &view).into_response())
}

async fn rename(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let Some(project) = find(&state, current.id, id).await? else {
        return Ok(not_found(current.viewer));
    };
    let typed = form_value(&body, "name");
    let error = match checked_name(&typed) {
        Ok(name) => {
            let db = state.db.clone();
            match blocking(move || projects::rename(&mut lock_db(&db), id, &name)).await? {
                Saved::Id(_) => {
                    let to = format!("/projects/{id}/settings?renamed=1");
                    return Ok(Redirect::to(&to).into_response());
                }
                Saved::NameTaken => NAME_TAKEN,
                Saved::TooMany | Saved::Gone => return Ok(not_found(current.viewer)),
            }
        }
        Err(error) => error,
    };
    let view = ProjectSettingsView {
        project,
        renamed: false,
        rejected: Some(Rejected {
            error,
            field: Some("name"),
            typed,
        }),
    };
    let page = project_settings_page(current.viewer, &view);
    Ok((StatusCode::BAD_REQUEST, page).into_response())
}

async fn confirm_delete(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let doomed = blocking(move || {
        let now = state.clock.wall();
        let conn = lock_db(&state.db);
        let Some(project) = projects::find(&conn, user, id)? else {
            return Ok(None);
        };
        Ok(Some(Doomed::Project {
            id,
            name: project.name,
            checks: checks::list(&conn, id, now)?.len() as i64,
            channels: channels::rows(&conn, id)?.len() as i64,
        }))
    })
    .await?;
    let Some(doomed) = doomed else {
        return Ok(not_found(current.viewer));
    };
    Ok(confirm_page(current.viewer, &doomed).into_response())
}

async fn delete(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let deleted = blocking(move || {
        let conn = lock_db(&state.db);
        if projects::find(&conn, user, id)?.is_none() {
            return Ok(false);
        }
        projects::delete(&conn, id)?;
        state.alarm.wake();
        Ok(true)
    })
    .await?;
    if !deleted {
        return Ok(not_found(current.viewer));
    }
    Ok(Redirect::to("/?deleted=1").into_response())
}
