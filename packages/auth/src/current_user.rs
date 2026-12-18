use crate::routes::{Auth, ServerError, current_identity, signed_out_destination};
use axum::extract::{ConnectInfo, FromRef, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use std::net::SocketAddr;

pub struct CurrentUser {
    pub id: i64,
    pub username: String,
    pub can_log_out: bool,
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
        lookup(&Auth::from_ref(state), &parts.headers, peer)
    }
}

fn lookup(auth: &Auth, headers: &HeaderMap, peer: SocketAddr) -> Result<CurrentUser, Response> {
    let Some(identity) = current_identity(auth, headers, peer).map_err(database_error)? else {
        return Err(signed_out_redirect(auth));
    };
    let user = identity.user();
    Ok(CurrentUser {
        id: user.id,
        username: user.username.clone(),
        can_log_out: identity.can_log_out(),
    })
}

fn signed_out_redirect(auth: &Auth) -> Response {
    match signed_out_destination(auth) {
        Ok(destination) => Redirect::to(destination).into_response(),
        Err(error) => database_error(error),
    }
}

fn database_error(error: rusqlite::Error) -> Response {
    ServerError::from(error).into_response()
}
