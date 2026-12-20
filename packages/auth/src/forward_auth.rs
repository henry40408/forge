use crate::identity::forward_auth_username;
use crate::routes::{Auth, ServerError};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::net::{IpAddr, SocketAddr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Denial {
    UntrustedPeer,
    MissingRemoteUser,
}

pub(crate) fn reject(_cause: Denial, _peer: IpAddr, _method: &Method, _path: &str) -> Response {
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
        eprintln!("missing peer address");
        return ServerError.into_response();
    };
    let username = forward_auth_username(request.headers(), peer.ip(), auth.trusted_proxies());
    if let Err(cause) = username {
        return reject(cause, peer.ip(), request.method(), request.uri().path());
    }
    next.run(request).await
}
