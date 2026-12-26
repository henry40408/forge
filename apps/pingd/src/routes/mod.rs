#[cfg(test)]
mod access_tests;
mod address;
mod channels;
#[cfg(test)]
mod channels_tests;
mod check;
mod check_form;
#[cfg(test)]
mod check_form_tests;
#[cfg(test)]
mod checks_tests;
mod home;
#[cfg(test)]
mod home_tests;
mod project;
#[cfg(test)]
mod projects_tests;
mod settings;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod support_tests;
#[cfg(test)]
mod wiring_tests;

use crate::pages::{self, not_found_page};
use crate::state::AppState;
use crate::store::MAX_NAME;
use auth::{CurrentUser, Viewer, require_same_origin};
use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Request};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName, HeaderValue, REFERRER_POLICY,
    VARY,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;
use ui::{PAGE_CSP, Text};

const FORM_BODY_LIMIT: usize = 16 * 1024;

pub fn router(state: AppState) -> Router {
    let auth = state.auth.clone();
    let app = Router::new()
        .merge(home::router())
        .merge(project::router())
        .merge(channels::router())
        .merge(check_form::router())
        .merge(check::router())
        .merge(settings::router())
        .merge(ui::router())
        .fallback(unknown)
        .with_state(state);
    auth.protect(app).layer(middleware::from_fn(page_headers))
}

fn changes(router: Router<AppState>) -> Router<AppState> {
    router
        .route_layer(DefaultBodyLimit::max(FORM_BODY_LIMIT))
        .route_layer(middleware::from_fn(require_same_origin))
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

struct Id(i64);

impl FromRequestParts<AppState> for Id {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let current = CurrentUser::from_request_parts(parts, state).await?;
        Path::<i64>::from_request_parts(parts, state)
            .await
            .map(|Path(id)| Id(id))
            .map_err(|_| not_found(current.viewer))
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

fn has_code(params: &HashMap<String, String>, name: &str) -> bool {
    params.get(name).is_some_and(|value| value == "1")
}

fn checked_name(typed: &str) -> Result<String, Text> {
    let name = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(pages::NAME_REQUIRED);
    }
    if name.chars().any(char::is_control) {
        return Err(pages::NAME_HAS_CONTROL);
    }
    if name.chars().count() > MAX_NAME {
        return Err(pages::NAME_TOO_LONG);
    }
    Ok(name)
}

async fn page_headers(request: Request, next: Next) -> Response {
    let cache = cache_policy(request.method());
    let mut response = next.run(request).await;
    if is_html(response.headers()) {
        set_default(&mut response, CONTENT_SECURITY_POLICY, PAGE_CSP);
        set_default(&mut response, REFERRER_POLICY, "no-referrer");
        set_default(&mut response, VARY, "Accept-Language");
        set_default(&mut response, CACHE_CONTROL, cache);
    }
    response
}

fn cache_policy(method: &Method) -> &'static str {
    if matches!(*method, Method::GET | Method::HEAD) {
        "no-store"
    } else {
        "no-cache"
    }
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
