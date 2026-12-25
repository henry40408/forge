use crate::Viewer;
use crate::audit::{Audit, Event};
use crate::authz;
use crate::forward_auth::Denial;
use crate::{cookies, sessions, users};
use axum::http::{HeaderMap, HeaderName};
use rusqlite::Connection;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use ui::Lang;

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

    pub fn needs_password_change(&self) -> bool {
        matches!(self, Self::Session { user, .. } if user.must_change_password)
    }

    pub fn viewer(&self, lang: Lang) -> Viewer {
        authz::viewer_of(self.user(), self.can_log_out(), lang)
    }
}

pub struct Lookup<'a> {
    pub conn: &'a Connection,
    pub headers: &'a HeaderMap,
    pub peer: IpAddr,
    pub trusted_proxies: &'a [IpAddr],
    pub now: i64,
    pub audit: &'a Audit,
}

pub fn resolve(lookup: &Lookup) -> rusqlite::Result<Option<Identity>> {
    if lookup.trusted_proxies.is_empty() {
        return session_identity(lookup.conn, lookup.headers, lookup.now);
    }
    let username = forward_auth_username(lookup.headers, lookup.peer, lookup.trusted_proxies);
    let Ok(username) = username else {
        return Ok(None);
    };
    forward_auth_identity(lookup, &username)
}

pub fn clear_setup_code(setup_code: &Mutex<Option<String>>) {
    *setup_code.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub fn forward_auth_username(
    headers: &HeaderMap,
    peer: IpAddr,
    trusted_proxies: &[IpAddr],
) -> Result<String, Denial> {
    let peer = peer.to_canonical();
    if !trusted_proxies
        .iter()
        .any(|proxy| proxy.to_canonical() == peer)
    {
        return Err(Denial::UntrustedPeer);
    }
    remote_user(headers).ok_or(Denial::MissingRemoteUser)
}

fn remote_user(headers: &HeaderMap) -> Option<String> {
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

fn forward_auth_identity(lookup: &Lookup, username: &str) -> rusqlite::Result<Option<Identity>> {
    let Some((user, created)) = users::find_or_create_passwordless(lookup.conn, username)? else {
        return Ok(None);
    };
    if user.is_disabled() {
        return Ok(None);
    }
    if created {
        lookup.audit.record(Event::ForwardAuthUserCreated {
            user: user.username.clone(),
            peer: lookup.peer,
        });
    }
    Ok(Some(Identity::ForwardAuth(user)))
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
    use crate::MIGRATIONS;
    use crate::audit::Audit;
    use crate::cookies::SESSION_COOKIE;
    use crate::forward_auth::Denial;
    use axum::http::HeaderValue;
    use axum::http::header::COOKIE;

    const TRUSTED: &str = "10.0.0.1";
    const OTHER: &str = "192.0.2.7";
    const NOW: i64 = 1_000;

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

    fn username_from(values: &[&[u8]], peer: &str) -> Result<String, Denial> {
        forward_auth_username(&headers_with(values), ip(peer), &[ip(TRUSTED)])
    }

    #[test]
    fn trusted_peer_with_one_header_yields_username() {
        assert_eq!(username_from(&[b"alice"], TRUSTED), Ok("alice".to_owned()));
    }

    #[test]
    fn username_is_trimmed() {
        assert_eq!(
            username_from(&[b"  alice \t"], TRUSTED),
            Ok("alice".to_owned())
        );
    }

    #[test]
    fn non_ascii_utf8_username_is_accepted() {
        assert_eq!(
            username_from(&["王小明".as_bytes()], TRUSTED),
            Ok("王小明".to_owned())
        );
    }

    #[test]
    fn untrusted_peer_is_denied_even_with_a_valid_header() {
        assert_eq!(
            username_from(&[b"alice"], OTHER),
            Err(Denial::UntrustedPeer)
        );
    }

    #[test]
    fn untrusted_peer_is_denied_as_untrusted_when_the_header_is_unusable() {
        let unusable: [&[&[u8]]; 4] = [&[], &[b""], &[b"alice", b"bob"], &[&[0xff, 0xfe]]];
        for values in unusable {
            assert_eq!(username_from(values, OTHER), Err(Denial::UntrustedPeer));
        }
    }

    #[test]
    fn empty_trusted_list_denies_every_peer() {
        let headers = headers_with(&[b"alice"]);
        assert_eq!(
            forward_auth_username(&headers, ip(TRUSTED), &[]),
            Err(Denial::UntrustedPeer)
        );
    }

    #[test]
    fn missing_header_is_a_missing_remote_user() {
        assert_eq!(username_from(&[], TRUSTED), Err(Denial::MissingRemoteUser));
    }

    #[test]
    fn two_headers_are_a_missing_remote_user() {
        assert_eq!(
            username_from(&[b"alice", b"bob"], TRUSTED),
            Err(Denial::MissingRemoteUser)
        );
        assert_eq!(
            username_from(&[b"alice", b"alice"], TRUSTED),
            Err(Denial::MissingRemoteUser)
        );
    }

    #[test]
    fn blank_header_is_a_missing_remote_user() {
        assert_eq!(
            username_from(&[b""], TRUSTED),
            Err(Denial::MissingRemoteUser)
        );
        assert_eq!(
            username_from(&[b"   "], TRUSTED),
            Err(Denial::MissingRemoteUser)
        );
    }

    #[test]
    fn invalid_utf8_header_is_a_missing_remote_user() {
        assert_eq!(
            username_from(&[&[0xff, 0xfe]], TRUSTED),
            Err(Denial::MissingRemoteUser)
        );
    }

    #[test]
    fn ipv4_mapped_ipv6_peer_matches_ipv4_proxy() {
        assert_eq!(
            username_from(&[b"alice"], "::ffff:10.0.0.1"),
            Ok("alice".to_owned())
        );
    }

    #[test]
    fn ipv4_peer_matches_ipv4_mapped_ipv6_proxy() {
        let headers = headers_with(&[b"alice"]);
        let trusted = [ip("::ffff:10.0.0.1")];
        assert_eq!(
            forward_auth_username(&headers, ip(TRUSTED), &trusted),
            Ok("alice".to_owned())
        );
    }

    fn open_db() -> Connection {
        db_migrate::open_in_memory(MIGRATIONS).unwrap()
    }

    fn cookie_headers_for(conn: &Connection, username: &str) -> HeaderMap {
        let (user, _) = users::find_or_create_passwordless(conn, username)
            .unwrap()
            .unwrap();
        conn.execute(
            "UPDATE users SET password_hash = 'hash' WHERE id = ?1",
            [user.id],
        )
        .unwrap();
        let new_session = sessions::NewSession {
            user_id: user.id,
            verified_hash: "hash",
            device: "",
            now: NOW,
        };
        let token = sessions::create(conn, &new_session).unwrap().unwrap();
        let mut headers = HeaderMap::new();
        let cookie = format!("{SESSION_COOKIE}={token}");
        headers.insert(COOKIE, HeaderValue::from_str(&cookie).unwrap());
        headers
    }

    fn resolve_for(
        conn: &Connection,
        headers: &HeaderMap,
        peer: &str,
        trusted_proxies: &[IpAddr],
    ) -> Option<Identity> {
        resolve(&Lookup {
            conn,
            headers,
            peer: ip(peer),
            trusted_proxies,
            now: NOW,
            audit: &Audit::memory(),
        })
        .unwrap()
    }

    #[test]
    fn password_mode_resolves_a_valid_session_cookie() {
        let conn = open_db();
        let headers = cookie_headers_for(&conn, "alice");
        let identity = resolve_for(&conn, &headers, OTHER, &[]).unwrap();
        assert!(matches!(identity, Identity::Session { .. }));
        assert_eq!(identity.user().username, "alice");
    }

    #[test]
    fn forward_auth_mode_ignores_a_valid_session_cookie_without_header() {
        let conn = open_db();
        let headers = cookie_headers_for(&conn, "alice");
        let trusted = [ip(TRUSTED)];
        assert!(resolve_for(&conn, &headers, TRUSTED, &trusted).is_none());
        assert!(resolve_for(&conn, &headers, OTHER, &trusted).is_none());
    }

    #[test]
    fn forward_auth_mode_ignores_a_valid_session_cookie_with_an_unusable_header() {
        let conn = open_db();
        let mut headers = cookie_headers_for(&conn, "alice");
        headers.append(REMOTE_USER, HeaderValue::from_static("   "));
        let trusted = [ip(TRUSTED)];
        assert!(resolve_for(&conn, &headers, TRUSTED, &trusted).is_none());
    }

    #[test]
    fn password_mode_ignores_remote_user() {
        let conn = open_db();
        let headers = headers_with(&[b"alice"]);
        assert!(resolve_for(&conn, &headers, TRUSTED, &[]).is_none());
        assert_eq!(users::count(&conn).unwrap(), 0);
    }

    #[test]
    fn identity_user_and_logout_availability() {
        let user = plain_user();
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

    fn plain_user() -> users::User {
        users::User {
            id: 1,
            username: "alice".to_owned(),
            password_hash: None,
            is_admin: false,
            must_change_password: false,
            temp_password_expires_at: None,
            disabled_at: None,
        }
    }

    fn forced_to_change() -> users::User {
        users::User {
            must_change_password: true,
            ..plain_user()
        }
    }

    fn session_of(user: users::User) -> Identity {
        Identity::Session {
            user,
            token: "token".to_owned(),
        }
    }

    #[test]
    fn a_session_needs_a_password_change_only_while_the_user_must_change_it() {
        assert!(session_of(forced_to_change()).needs_password_change());
        assert!(!session_of(plain_user()).needs_password_change());
    }

    #[test]
    fn a_forward_auth_identity_never_needs_a_password_change() {
        assert!(!Identity::ForwardAuth(forced_to_change()).needs_password_change());
        assert!(!Identity::ForwardAuth(plain_user()).needs_password_change());
    }

    fn open_db_with_alice_and_bob() -> Connection {
        let conn = open_db();
        users::find_or_create_passwordless(&conn, "alice").unwrap();
        users::find_or_create_passwordless(&conn, "bob").unwrap();
        conn
    }

    fn disable(conn: &Connection, username: &str) {
        conn.execute(
            "UPDATE users SET disabled_at = ?2 WHERE username = ?1",
            rusqlite::params![username, NOW],
        )
        .unwrap();
    }

    #[test]
    fn forward_auth_mode_resolves_no_identity_for_a_disabled_user() {
        let conn = open_db_with_alice_and_bob();
        disable(&conn, "bob");
        let trusted = [ip(TRUSTED)];
        let bob = headers_with(&[b"bob"]);
        assert!(resolve_for(&conn, &bob, TRUSTED, &trusted).is_none());
        let alice = headers_with(&[b"alice"]);
        assert!(resolve_for(&conn, &alice, TRUSTED, &trusted).is_some());
    }

    #[test]
    fn forward_auth_mode_resolves_a_user_again_once_the_user_is_enabled() {
        let conn = open_db_with_alice_and_bob();
        disable(&conn, "bob");
        conn.execute(
            "UPDATE users SET disabled_at = NULL WHERE username = 'bob'",
            [],
        )
        .unwrap();
        let bob = headers_with(&[b"bob"]);
        let identity = resolve_for(&conn, &bob, TRUSTED, &[ip(TRUSTED)]).unwrap();
        assert_eq!(identity.user().username, "bob");
    }

    #[test]
    fn forward_auth_mode_resolves_no_identity_and_adds_no_user_for_a_case_variant() {
        let conn = open_db_with_alice_and_bob();
        let trusted = [ip(TRUSTED)];
        for variant in ["Bob", "BOB"] {
            let headers = headers_with(&[variant.as_bytes()]);
            assert!(resolve_for(&conn, &headers, TRUSTED, &trusted).is_none());
        }
        assert_eq!(users::count(&conn).unwrap(), 2);
    }

    #[test]
    fn forward_auth_mode_resolves_no_identity_for_a_case_variant_of_a_disabled_user() {
        let conn = open_db_with_alice_and_bob();
        disable(&conn, "bob");
        let headers = headers_with(&[b"Bob"]);
        assert!(resolve_for(&conn, &headers, TRUSTED, &[ip(TRUSTED)]).is_none());
        assert_eq!(users::count(&conn).unwrap(), 2);
    }

    #[test]
    fn forward_auth_mode_creates_a_user_whose_name_only_differs_in_non_ascii_case() {
        let conn = open_db();
        users::find_or_create_passwordless(&conn, "émile").unwrap();
        let headers = headers_with(&["Émile".as_bytes()]);
        let identity = resolve_for(&conn, &headers, TRUSTED, &[ip(TRUSTED)]).unwrap();
        assert_eq!(identity.user().username, "Émile");
        assert_eq!(users::count(&conn).unwrap(), 2);
    }

    #[test]
    fn password_mode_resolves_no_identity_for_the_cookie_of_a_disabled_user() {
        let conn = open_db();
        cookie_headers_for(&conn, "alice");
        let headers = cookie_headers_for(&conn, "bob");
        assert!(resolve_for(&conn, &headers, OTHER, &[]).is_some());
        disable(&conn, "bob");
        assert!(resolve_for(&conn, &headers, OTHER, &[]).is_none());
    }

    #[test]
    fn password_mode_resolves_a_session_user_who_must_change_the_password_as_needing_it() {
        let conn = open_db();
        let headers = cookie_headers_for(&conn, "alice");
        conn.execute("UPDATE users SET must_change_password = 1", [])
            .unwrap();
        let identity = resolve_for(&conn, &headers, OTHER, &[]).unwrap();
        assert!(identity.needs_password_change());
    }
}
