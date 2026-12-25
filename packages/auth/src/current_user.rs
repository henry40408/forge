use crate::Viewer;
use crate::audit::{Event, Reason};
use crate::forward_auth::{self, Denial, DeniedRequest};
use crate::routes::{Auth, ServerError, current_identity, signed_out_destination};
use axum::extract::{ConnectInfo, FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use std::net::SocketAddr;
use ui::Lang;

pub(crate) const SET_PASSWORD_PATH: &str = "/account/set-password";

pub struct CurrentUser {
    pub id: i64,
    pub username: String,
    pub viewer: Viewer,
}

impl<S> FromRequestParts<S> for CurrentUser
where
    Auth: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        lookup(&Auth::from_ref(state), parts, peer)
    }
}

fn lookup(auth: &Auth, parts: &Parts, peer: SocketAddr) -> Result<CurrentUser, Response> {
    let Some(identity) = current_identity(auth, &parts.headers, peer).map_err(database_error)?
    else {
        return Err(signed_out_response(auth, parts, peer));
    };
    if identity.needs_password_change() {
        return Err(password_change_redirect(auth, parts, peer));
    }
    let user = identity.user();
    Ok(CurrentUser {
        id: user.id,
        username: user.username.clone(),
        viewer: identity.viewer(Lang::from_headers(&parts.headers)),
    })
}

pub(crate) fn password_change_redirect(auth: &Auth, parts: &Parts, peer: SocketAddr) -> Response {
    auth.audit().record(Event::access_denied(
        Reason::PasswordChangeRequired,
        &parts.method,
        parts.uri.path(),
        peer.ip(),
    ));
    Redirect::to(SET_PASSWORD_PATH).into_response()
}

pub(crate) fn signed_out_response(auth: &Auth, parts: &Parts, peer: SocketAddr) -> Response {
    if auth.forward_auth_enabled() {
        return forward_auth_rejection(auth, parts, peer);
    }
    signed_out_redirect(auth, parts, peer)
}

fn forward_auth_rejection(auth: &Auth, parts: &Parts, peer: SocketAddr) -> Response {
    let cause = match forward_auth::denial(auth, &parts.headers, peer.ip()) {
        Ok(cause) => cause.unwrap_or(Denial::MissingRemoteUser),
        Err(error) => return database_error(error),
    };
    let denied = DeniedRequest {
        peer: peer.ip(),
        method: &parts.method,
        path: parts.uri.path(),
        lang: Lang::from_headers(&parts.headers),
    };
    forward_auth::reject(auth, cause, &denied)
}

fn signed_out_redirect(auth: &Auth, parts: &Parts, peer: SocketAddr) -> Response {
    auth.audit().record(Event::access_denied(
        Reason::NoSession,
        &parts.method,
        parts.uri.path(),
        peer.ip(),
    ));
    match signed_out_destination(auth) {
        Ok(destination) => Redirect::to(destination).into_response(),
        Err(error) => database_error(error),
    }
}

fn database_error(error: rusqlite::Error) -> Response {
    ServerError::from(error).into_response()
}
