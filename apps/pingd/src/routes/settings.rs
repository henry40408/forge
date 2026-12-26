use super::address::{parse_address, same_server};
use super::{Admin, blocking, changes, form_value};
use crate::notify::Notifier;
use crate::pages::settings::{
    BAD_BASE_URL, BAD_NTFY_URL, BAD_TOKEN, Invalid, Notice, Section, SettingsRejected,
    SettingsView, TOKEN_REQUIRED, settings_page,
};
use crate::state::{AppState, lock_db};
use crate::store::channels::Service;
use crate::store::settings::{self, Settings};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use ui::Text;

const MAX_TOKEN: usize = 200;

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/settings/address", post(save_address))
        .route("/settings/ntfy", post(save_ntfy))
        .route("/settings/pushover", post(save_pushover));
    Router::new()
        .route("/settings", get(show))
        .merge(changes(posts))
}

async fn load(state: &AppState) -> Result<Settings, StatusCode> {
    let db = state.db.clone();
    blocking(move || settings::load(&lock_db(&db))).await
}

async fn show(
    Admin(current): Admin,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let settings = load(&state).await?;
    let view = SettingsView {
        notice: notice(&settings, params.get("saved").map(String::as_str)),
        settings,
        rejected: None,
    };
    Ok(settings_page(current.viewer, &view))
}

fn notice(settings: &Settings, saved: Option<&str>) -> Option<Notice> {
    let has_ntfy = settings.ntfy_url.is_some();
    match saved? {
        "address" if settings.base_url.is_some() => Some(Notice::Address),
        "ntfy" if has_ntfy => Some(Notice::Ntfy),
        "ntfy-token-removed" if has_ntfy && settings.ntfy_token.is_none() => {
            Some(Notice::NtfyTokenRemoved)
        }
        "pushover" if settings.pushover_token.is_some() => Some(Notice::Pushover),
        _ => None,
    }
}

struct Saved {
    code: &'static str,
    service: Option<Service>,
}

fn bad_url(error: Text) -> Invalid {
    Invalid {
        field: "url",
        error,
    }
}

fn bad_token(error: Text) -> Invalid {
    Invalid {
        field: "token",
        error,
    }
}

fn typed_token(body: &[u8]) -> Result<Option<String>, Invalid> {
    let token = form_value(body, "token").trim().to_owned();
    if token.is_empty() {
        return Ok(None);
    }
    if token.len() > MAX_TOKEN || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(bad_token(BAD_TOKEN));
    }
    Ok(Some(token))
}

fn apply_address(settings: &mut Settings, body: &[u8]) -> Result<Saved, Invalid> {
    settings.base_url =
        Some(parse_address(&form_value(body, "url")).ok_or_else(|| bad_url(BAD_BASE_URL))?);
    Ok(Saved {
        code: "address",
        service: None,
    })
}

fn apply_ntfy(settings: &mut Settings, body: &[u8]) -> Result<Saved, Invalid> {
    let url = parse_address(&form_value(body, "url")).ok_or_else(|| bad_url(BAD_NTFY_URL))?;
    let typed = typed_token(body)?;
    let had_token = settings.ntfy_token.is_some();
    let moved = settings
        .ntfy_url
        .as_deref()
        .is_some_and(|old| !same_server(old, &url));
    let forgotten = moved || !form_value(body, "forget").is_empty();
    let kept = settings.ntfy_token.take().filter(|_| !forgotten);
    settings.ntfy_token = typed.or(kept);
    settings.ntfy_url = Some(url);
    let removed = had_token && settings.ntfy_token.is_none();
    Ok(Saved {
        code: if removed {
            "ntfy-token-removed"
        } else {
            "ntfy"
        },
        service: Some(Service::Ntfy),
    })
}

fn apply_pushover(settings: &mut Settings, body: &[u8]) -> Result<Saved, Invalid> {
    if let Some(token) = typed_token(body)? {
        settings.pushover_token = Some(token);
    }
    if settings.pushover_token.is_none() {
        return Err(bad_token(TOKEN_REQUIRED));
    }
    Ok(Saved {
        code: "pushover",
        service: Some(Service::Pushover),
    })
}

type Apply = fn(&mut Settings, &[u8]) -> Result<Saved, Invalid>;

async fn save(
    state: &AppState,
    body: Bytes,
    apply: Apply,
) -> Result<Result<Saved, Invalid>, StatusCode> {
    let db = state.db.clone();
    let notifier = state.notifier.clone();
    blocking(move || {
        let mut conn = lock_db(&db);
        let mut settings = settings::load(&conn)?;
        let applied = apply(&mut settings, &body);
        if let Ok(saved) = &applied {
            commit(&mut conn, &settings, (&notifier, saved.service))?;
        }
        Ok(applied)
    })
    .await
}

fn commit(
    conn: &mut Connection,
    settings: &Settings,
    (notifier, service): (&Notifier, Option<Service>),
) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    settings::save(&transaction, settings)?;
    if let Some(service) = service {
        notifier.retry_now(&transaction, service)?;
    }
    transaction.commit()
}

async fn submit(
    Admin(current): Admin,
    state: AppState,
    body: Bytes,
    (section, apply): (Section, Apply),
) -> Result<Response, StatusCode> {
    let typed_url = form_value(&body, "url");
    let forget = !form_value(&body, "forget").is_empty();
    let invalid = match save(&state, body, apply).await? {
        Ok(saved) => {
            let to = format!("/settings?saved={}", saved.code);
            return Ok(Redirect::to(&to).into_response());
        }
        Err(invalid) => invalid,
    };
    let view = SettingsView {
        settings: load(&state).await?,
        notice: None,
        rejected: Some(SettingsRejected {
            section,
            invalid,
            typed_url,
            forget,
        }),
    };
    let page = settings_page(current.viewer, &view);
    Ok((StatusCode::BAD_REQUEST, page).into_response())
}

async fn save_address(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(admin, state, body, (Section::Address, apply_address)).await
}

async fn save_ntfy(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(admin, state, body, (Section::Ntfy, apply_ntfy)).await
}

async fn save_pushover(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(admin, state, body, (Section::Pushover, apply_pushover)).await
}
