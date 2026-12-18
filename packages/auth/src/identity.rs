use crate::{cookies, sessions, users};
use axum::http::{HeaderMap, HeaderName};
use rusqlite::Connection;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};

const REMOTE_USER: HeaderName = HeaderName::from_static("remote-user");

pub enum Identity {
    ForwardAuth(users::User),
    Session { user: users::User, token: String },
}

impl Identity {
    pub fn user(&self) -> &users::User {
        match self {
            Self::ForwardAuth(user) => user,
            Self::Session { user, .. } => user,
        }
    }

    pub fn can_log_out(&self) -> bool {
        matches!(self, Self::Session { .. })
    }
}

pub struct Lookup<'a> {
    pub conn: &'a Connection,
    pub setup_code: &'a Mutex<Option<String>>,
    pub headers: &'a HeaderMap,
    pub peer: IpAddr,
    pub trusted_proxies: &'a [IpAddr],
    pub now: i64,
}

pub fn resolve(lookup: &Lookup) -> rusqlite::Result<Option<Identity>> {
    let username = forward_auth_username(lookup.headers, lookup.peer, lookup.trusted_proxies);
    match username {
        Some(username) => forward_auth_identity(lookup, &username).map(Some),
        None => session_identity(lookup.conn, lookup.headers, lookup.now),
    }
}

pub fn clear_setup_code(setup_code: &Mutex<Option<String>>) {
    *setup_code.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub fn forward_auth_username(
    headers: &HeaderMap,
    peer: IpAddr,
    trusted_proxies: &[IpAddr],
) -> Option<String> {
    let peer = peer.to_canonical();
    if !trusted_proxies
        .iter()
        .any(|proxy| proxy.to_canonical() == peer)
    {
        return None;
    }
    let mut values = headers.get_all(REMOTE_USER).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let username = std::str::from_utf8(value.as_bytes()).ok()?.trim();
    if username.is_empty() {
        return None;
    }
    Some(username.to_owned())
}

fn forward_auth_identity(lookup: &Lookup, username: &str) -> rusqlite::Result<Identity> {
    let user = users::find_or_create_passwordless(lookup.conn, username)?;
    clear_setup_code(lookup.setup_code);
    Ok(Identity::ForwardAuth(user))
}

pub fn session_identity(
    conn: &Connection,
    headers: &HeaderMap,
    now: i64,
) -> rusqlite::Result<Option<Identity>> {
    let Some(token) = cookies::session_token(headers) else {
        return Ok(None);
    };
    let user = sessions::find_user(conn, &token, now)?;
    Ok(user.map(|user| Identity::Session { user, token }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const TRUSTED: &str = "10.0.0.1";
    const OTHER: &str = "192.0.2.7";

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn headers_with(values: &[&[u8]]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(REMOTE_USER, HeaderValue::from_bytes(value).unwrap());
        }
        headers
    }

    fn username_from(values: &[&[u8]], peer: &str) -> Option<String> {
        forward_auth_username(&headers_with(values), ip(peer), &[ip(TRUSTED)])
    }

    #[test]
    fn trusted_peer_with_one_header_yields_username() {
        assert_eq!(
            username_from(&[b"alice"], TRUSTED),
            Some("alice".to_owned())
        );
    }

    #[test]
    fn username_is_trimmed() {
        assert_eq!(
            username_from(&[b"  alice \t"], TRUSTED),
            Some("alice".to_owned())
        );
    }

    #[test]
    fn non_ascii_utf8_username_is_accepted() {
        assert_eq!(
            username_from(&["王小明".as_bytes()], TRUSTED),
            Some("王小明".to_owned())
        );
    }

    #[test]
    fn untrusted_peer_is_ignored() {
        assert_eq!(username_from(&[b"alice"], OTHER), None);
    }

    #[test]
    fn empty_trusted_list_ignores_header() {
        let headers = headers_with(&[b"alice"]);
        assert_eq!(forward_auth_username(&headers, ip(TRUSTED), &[]), None);
    }

    #[test]
    fn missing_header_is_none() {
        assert_eq!(username_from(&[], TRUSTED), None);
    }

    #[test]
    fn two_headers_are_ignored() {
        assert_eq!(username_from(&[b"alice", b"bob"], TRUSTED), None);
        assert_eq!(username_from(&[b"alice", b"alice"], TRUSTED), None);
    }

    #[test]
    fn blank_header_is_ignored() {
        assert_eq!(username_from(&[b""], TRUSTED), None);
        assert_eq!(username_from(&[b"   "], TRUSTED), None);
    }

    #[test]
    fn invalid_utf8_header_is_ignored() {
        assert_eq!(username_from(&[&[0xff, 0xfe]], TRUSTED), None);
    }

    #[test]
    fn ipv4_mapped_ipv6_peer_matches_ipv4_proxy() {
        assert_eq!(
            username_from(&[b"alice"], "::ffff:10.0.0.1"),
            Some("alice".to_owned())
        );
    }

    #[test]
    fn ipv4_peer_matches_ipv4_mapped_ipv6_proxy() {
        let headers = headers_with(&[b"alice"]);
        let trusted = [ip("::ffff:10.0.0.1")];
        assert_eq!(
            forward_auth_username(&headers, ip(TRUSTED), &trusted),
            Some("alice".to_owned())
        );
    }

    #[test]
    fn identity_user_and_logout_availability() {
        let user = users::User {
            id: 1,
            username: "alice".to_owned(),
            password_hash: None,
        };
        let forward_auth = Identity::ForwardAuth(user.clone());
        let session = Identity::Session {
            user: user.clone(),
            token: "token".to_owned(),
        };
        assert_eq!(forward_auth.user(), &user);
        assert_eq!(session.user(), &user);
        assert!(!forward_auth.can_log_out());
        assert!(session.can_log_out());
    }
}
