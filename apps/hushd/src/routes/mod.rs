#[cfg(test)]
mod access_tests;
mod devices;
#[cfg(test)]
mod devices_tests;
pub mod doh;
#[cfg(test)]
mod doh_tests;
mod filters;
#[cfg(test)]
mod filters_tests;
mod home;
#[cfg(test)]
mod home_tests;
mod logs;
#[cfg(test)]
mod logs_tests;
#[cfg(test)]
mod support_tests;
mod upstreams;
#[cfg(test)]
mod upstreams_tests;

use crate::dns::name::Name;
use crate::dns::rules::Verdict;
use crate::lists::parse::Action;
use crate::pages::{RuleNotice, not_found_page};
use crate::state::{AppState, lock_db};
use crate::store;
use auth::{CurrentUser, Viewer};
use axum::Router;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::header::{
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName, HeaderValue, REFERRER_POLICY, VARY,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use std::collections::HashMap;
use ui::PAGE_CSP;

const FORM_BODY_LIMIT: usize = 16 * 1024;
const USERS_PATH: &str = "/account/users";

pub fn router(state: AppState) -> Router {
    let auth = state.auth.clone();
    let app = Router::new()
        .merge(home::router())
        .merge(logs::router())
        .merge(filters::router())
        .merge(devices::router())
        .merge(upstreams::router())
        .merge(ui::router())
        .fallback(unknown)
        .with_state(state.clone());
    auth.protect(app)
        .layer(middleware::from_fn_with_state(state, reload_devices))
        .layer(middleware::from_fn(page_headers))
}

struct Admin(CurrentUser);

impl FromRequestParts<AppState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let current = CurrentUser::from_request_parts(parts, state).await?;
        if current.viewer.is_admin {
            return Ok(Admin(current));
        }
        forge_log::log!(
            "access denied: method={} path={} user={} reason=not_admin",
            parts.method,
            parts.uri.path(),
            current.username
        );
        Err(not_found(current.viewer))
    }
}

async fn unknown(current: CurrentUser) -> Response {
    not_found(current.viewer)
}

fn not_found(viewer: Viewer) -> Response {
    (StatusCode::NOT_FOUND, not_found_page(viewer)).into_response()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, StatusCode> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            forge_log::log!("database error: {error}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
        Err(error) => {
            forge_log::log!("background task error: {error}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

fn form_value(body: &[u8], name: &str) -> String {
    url::form_urlencoded::parse(body)
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

fn rule_notice(
    conn: &Connection,
    state: &AppState,
    params: &HashMap<String, String>,
) -> rusqlite::Result<Option<RuleNotice>> {
    let parsed = |key: &str| {
        params
            .get(key)
            .and_then(|typed| Name::own_domain(typed).ok())
    };
    let (ruled, unruled) = (parsed("ruled"), parsed("unruled"));
    if ruled.is_none() && unruled.is_none() {
        return Ok(None);
    }
    let own = store::domains::all(conn)?;
    let action_of = |domain: &Name| {
        own.iter()
            .find(|(name, _)| name == domain)
            .map(|(_, action)| *action)
    };
    if let Some(domain) = unruled.filter(|domain| action_of(domain).is_none()) {
        return Ok(Some(RuleNotice::Deleted(domain.to_string())));
    }
    Ok(ruled.and_then(|domain| Some(added_notice(state, &domain, action_of(&domain)?))))
}

fn added_notice(state: &AppState, domain: &Name, action: Action) -> RuleNotice {
    if action == Action::Allow {
        return RuleNotice::Allowed(domain.to_string());
    }
    match state.dns.rules().judge(domain) {
        Verdict::AllowedByOwn(parent) => RuleNotice::StillAllowed {
            domain: domain.to_string(),
            parent: parent.to_string(),
        },
        _ => RuleNotice::Blocked(domain.to_string()),
    }
}

async fn reload_devices(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let changes_users =
        request.method() == Method::POST && request.uri().path().starts_with(USERS_PATH);
    if !changes_users {
        return next.run(request).await;
    }
    let changed = tokio::spawn(async move {
        let response = next.run(request).await;
        blocking(move || {
            let conn = lock_db(&state.db);
            let tokens = store::devices::active_tokens(&conn)?;
            state.devices.replace(tokens);
            Ok(())
        })
        .await
        .map(|()| response)
    });
    match changed.await {
        Ok(Ok(response)) => response,
        Ok(Err(status)) => status.into_response(),
        Err(error) => {
            forge_log::log!("background task error: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn page_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if is_html(response.headers()) {
        set_default(&mut response, CONTENT_SECURITY_POLICY, PAGE_CSP);
        set_default(&mut response, REFERRER_POLICY, "no-referrer");
        set_default(&mut response, VARY, "Accept-Language");
    }
    response
}

fn is_html(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"))
}

fn set_default(response: &mut Response, name: HeaderName, value: &'static str) {
    response
        .headers_mut()
        .entry(name)
        .or_insert(HeaderValue::from_static(value));
}
