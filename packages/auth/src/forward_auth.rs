use crate::account::account_response;
use crate::audit::{Event, Reason};
use crate::identity::forward_auth_username;
use crate::pages::account_disabled_page;
use crate::routes::{Auth, ServerError};
use crate::users;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::net::{IpAddr, SocketAddr};
use ui::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Denial {
    UntrustedPeer,
    MissingRemoteUser,
    DisabledUser,
    UsernameCaseConflict,
}

pub(crate) fn denial(
    auth: &Auth,
    headers: &HeaderMap,
    peer: IpAddr,
) -> rusqlite::Result<Option<Denial>> {
    let username = match forward_auth_username(headers, peer, auth.trusted_proxies()) {
        Ok(username) => username,
        Err(cause) => return Ok(Some(cause)),
    };
    let conn = auth.lock_db();
    match users::find_by_username(&conn, &username)? {
        Some(user) if user.is_disabled() => Ok(Some(Denial::DisabledUser)),
        Some(_) => Ok(None),
        None if users::name_has_case_variant(&conn, &username)? => {
            Ok(Some(Denial::UsernameCaseConflict))
        }
        None => Ok(None),
    }
}

pub(crate) struct DeniedRequest<'a> {
    pub peer: IpAddr,
    pub method: &'a Method,
    pub path: &'a str,
    pub lang: Lang,
}

pub(crate) fn reject(auth: &Auth, cause: Denial, request: &DeniedRequest) -> Response {
    let reason = Reason::from(cause);
    auth.audit().record(Event::access_denied(
        reason,
        request.method,
        request.path,
        request.peer,
    ));
    if cause == Denial::DisabledUser {
        return account_response(StatusCode::FORBIDDEN, account_disabled_page(request.lang));
    }
    StatusCode::FORBIDDEN.into_response()
}

pub(crate) async fn gate(State(auth): State<Auth>, request: Request, next: Next) -> Response {
    if !auth.forward_auth_enabled() {
        return next.run(request).await;
    }
    let Some(ConnectInfo(peer)) = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .copied()
    else {
        forge_log::log!("missing peer address");
        return ServerError.into_response();
    };
    match denial(&auth, request.headers(), peer.ip()) {
        Ok(None) => next.run(request).await,
        Ok(Some(cause)) => {
            let denied = DeniedRequest {
                peer: peer.ip(),
                method: request.method(),
                path: request.uri().path(),
                lang: Lang::from_headers(request.headers()),
            };
            reject(&auth, cause, &denied)
        }
        Err(error) => ServerError::from(error).into_response(),
    }
}
