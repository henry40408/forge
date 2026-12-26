use super::{FORM_BODY_LIMIT, blocking, form_value, is_html, not_found};
use crate::devices::new_token;
use crate::pages::devices::{
    DeviceError, DeviceNotice, DeviceView, DevicesView, Listed, MAX_NAME, delete_page, device_page,
    devices_page,
};
use crate::profile::mobileconfig;
use crate::state::{AppState, lock_db, now};
use crate::store;
use crate::store::devices::{Added, Device, NewDevice, Renamed};
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, ORIGIN, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use url::Url;
use url::form_urlencoded::Serializer;

const PROFILE_TYPE: &str = "application/x-apple-aspen-config";
const PROFILE_FILE: &str = r#"attachment; filename="hushd.mobileconfig""#;

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route(
            "/devices",
            post(register).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route(
            "/devices/{id}/rename",
            post(rename).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route("/devices/{id}/delete", post(delete))
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new()
        .route("/devices", get(show))
        .route("/devices/{id}", get(show_device))
        .route("/devices/{id}/delete", get(confirm_delete))
        .route("/devices/{id}/profile", get(download_profile))
        .merge(changes)
        .route_layer(middleware::from_fn(same_origin_referrer))
}

async fn same_origin_referrer(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if is_html(response.headers()) {
        response
            .headers_mut()
            .insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    }
    response
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(mut params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    state.dns.log.flush().await;
    let deleted = params.remove("deleted");
    let user = current.id;
    let mut view = blocking(move || load_view(&lock_db(&state.db), user)).await?;
    view.deleted = deleted.filter(|name| {
        view.devices
            .iter()
            .all(|listed| &listed.device.name != name)
    });
    Ok(devices_page(current.viewer, &view).into_response())
}

fn load_view(conn: &Connection, user_id: i64) -> rusqlite::Result<DevicesView> {
    let devices = store::devices::list(conn, user_id)?
        .into_iter()
        .map(|device| {
            let last_query = store::logs::last_query(conn, device.id)?;
            Ok(Listed { device, last_query })
        })
        .collect::<rusqlite::Result<_>>()?;
    Ok(DevicesView {
        devices,
        deleted: None,
        rejected: None,
    })
}

async fn register(
    current: CurrentUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let typed = form_value(&body, "name");
    let name = tidy(&typed);
    let origin = match checked(&name, &headers) {
        Ok(origin) => origin,
        Err(error) => return rejected(&current, state, (error, typed)).await,
    };
    let user = current.id;
    let worker = state.clone();
    let added = blocking(move || add_device(&worker, user, &name, &origin)).await?;
    let error = match added {
        Added::Device(id) => {
            return Ok(Redirect::to(&format!("/devices/{id}?registered=1")).into_response());
        }
        Added::NameTaken => DeviceError::NameTaken,
        Added::TooMany => DeviceError::TooMany,
    };
    rejected(&current, state, (error, typed)).await
}

fn tidy(typed: &str) -> String {
    typed.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn checked(name: &str, headers: &HeaderMap) -> Result<String, DeviceError> {
    check_name(name)?;
    https_origin(headers).ok_or(DeviceError::NeedsHttps)
}

fn check_name(name: &str) -> Result<(), DeviceError> {
    if name.is_empty() {
        return Err(DeviceError::NameRequired);
    }
    if name.chars().count() > MAX_NAME {
        return Err(DeviceError::NameTooLong);
    }
    Ok(())
}

fn https_origin(headers: &HeaderMap) -> Option<String> {
    let origin = Url::parse(headers.get(ORIGIN)?.to_str().ok()?).ok()?;
    (origin.scheme() == "https").then(|| origin.origin().ascii_serialization())
}

fn add_device(state: &AppState, user_id: i64, name: &str, origin: &str) -> rusqlite::Result<Added> {
    let token = new_token();
    let mut conn = lock_db(&state.db);
    let new = NewDevice {
        user_id,
        name,
        token: &token,
        origin,
        now: now(),
    };
    let added = store::devices::add(&mut conn, &new)?;
    if let Added::Device(id) = added {
        state.devices.insert(&token, id);
    }
    Ok(added)
}

async fn rejected(
    current: &CurrentUser,
    state: AppState,
    rejection: (DeviceError, String),
) -> Result<Response, StatusCode> {
    let user = current.id;
    let mut view = blocking(move || load_view(&lock_db(&state.db), user)).await?;
    view.rejected = Some(rejection);
    Ok((StatusCode::BAD_REQUEST, devices_page(current.viewer, &view)).into_response())
}

async fn owned_device(
    current: &CurrentUser,
    state: AppState,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Device, Response> {
    let Ok(Path(id)) = path else {
        return Err(not_found(current.viewer));
    };
    let user = current.id;
    let found = blocking(move || store::devices::find(&lock_db(&state.db), user, id))
        .await
        .map_err(IntoResponse::into_response)?;
    found.ok_or_else(|| not_found(current.viewer))
}

async fn show_device(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, Response> {
    let device = owned_device(&current, state, path).await?;
    let view = DeviceView {
        device,
        notice: notice(&params),
        rejected: None,
    };
    Ok(private_page(&current, &view))
}

fn notice(params: &HashMap<String, String>) -> Option<DeviceNotice> {
    if params.contains_key("registered") {
        return Some(DeviceNotice::Registered);
    }
    params
        .contains_key("renamed")
        .then_some(DeviceNotice::Renamed)
}

fn private_page(current: &CurrentUser, view: &DeviceView) -> Response {
    let page = device_page(current.viewer, view);
    ([(CACHE_CONTROL, "no-store")], page).into_response()
}

async fn rename(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    body: Bytes,
) -> Result<Response, Response> {
    let device = owned_device(&current, state.clone(), path).await?;
    let typed = form_value(&body, "name");
    let name = tidy(&typed);
    if let Err(error) = check_name(&name) {
        return Ok(rename_rejected(&current, device, (error, typed)));
    }
    let (user, id) = (current.id, device.id);
    let renamed =
        blocking(move || store::devices::rename(&mut lock_db(&state.db), user, id, &name))
            .await
            .map_err(IntoResponse::into_response)?;
    Ok(match renamed {
        Renamed::Done => Redirect::to(&format!("/devices/{id}?renamed=1")).into_response(),
        Renamed::NameTaken => rename_rejected(&current, device, (DeviceError::NameTaken, typed)),
        Renamed::Missing => not_found(current.viewer),
    })
}

fn rename_rejected(
    current: &CurrentUser,
    device: Device,
    rejection: (DeviceError, String),
) -> Response {
    let view = DeviceView {
        device,
        notice: None,
        rejected: Some(rejection),
    };
    (StatusCode::BAD_REQUEST, private_page(current, &view)).into_response()
}

async fn confirm_delete(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, Response> {
    let device = owned_device(&current, state, path).await?;
    Ok(delete_page(current.viewer, &device).into_response())
}

async fn download_profile(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, Response> {
    let device = owned_device(&current, state, path).await?;
    let headers = [
        (CONTENT_TYPE, PROFILE_TYPE),
        (CONTENT_DISPOSITION, PROFILE_FILE),
        (CACHE_CONTROL, "no-store"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    Ok((headers, mobileconfig(&device)).into_response())
}

async fn delete(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, Response> {
    let device = owned_device(&current, state.clone(), path).await?;
    let user = current.id;
    let id = device.id;
    blocking(move || {
        let conn = lock_db(&state.db);
        if store::devices::delete(&conn, user, id)? {
            state.devices.remove(id);
        }
        Ok(())
    })
    .await
    .map_err(IntoResponse::into_response)?;
    let query = Serializer::new(String::new())
        .append_pair("deleted", &device.name)
        .finish();
    Ok(Redirect::to(&format!("/devices?{query}")).into_response())
}
