use crate::forward_auth::Denial;
use crate::routes::lock_ignoring_poison;
use axum::http::Method;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

const MAX_VALUE_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    NoSession,
    CrossOrigin,
    SetupClosed,
    SetupRejected,
    SetupThrottled,
    UntrustedPeer,
    MissingRemoteUser,
}

impl Reason {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::NoSession => "no_session",
            Self::CrossOrigin => "cross_origin",
            Self::SetupClosed => "setup_closed",
            Self::SetupRejected => "setup_rejected",
            Self::SetupThrottled => "setup_throttled",
            Self::UntrustedPeer => "untrusted_peer",
            Self::MissingRemoteUser => "missing_remote_user",
        }
    }
}

impl From<Denial> for Reason {
    fn from(denial: Denial) -> Self {
        match denial {
            Denial::UntrustedPeer => Self::UntrustedPeer,
            Denial::MissingRemoteUser => Self::MissingRemoteUser,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    LoginSucceeded {
        user: String,
        peer: IpAddr,
    },
    LoginFailed {
        user: Option<String>,
        known: bool,
        peer: IpAddr,
    },
    LoginThrottled {
        user: Option<String>,
        known: bool,
        retry_after: u64,
        peer: IpAddr,
    },
    Logout {
        user: String,
        peer: IpAddr,
    },
    AccessDenied {
        reason: Reason,
        method: String,
        path: String,
        peer: IpAddr,
    },
    SetupCompleted {
        user: String,
        peer: IpAddr,
    },
    ForwardAuthUserCreated {
        user: String,
        peer: IpAddr,
    },
    PasswordChanged {
        user: String,
        sessions_ended: usize,
        peer: IpAddr,
    },
    PasswordChangeFailed {
        user: String,
        peer: IpAddr,
    },
    PasswordChangeThrottled {
        user: String,
        retry_after: u64,
        peer: IpAddr,
    },
    SessionsEnded {
        user: String,
        count: usize,
        peer: IpAddr,
    },
}

impl Event {
    pub(crate) fn access_denied(reason: Reason, method: &Method, path: &str, peer: IpAddr) -> Self {
        Self::AccessDenied {
            reason,
            method: method.to_string(),
            path: path.to_owned(),
            peer,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::LoginSucceeded { .. } => "login_succeeded",
            Self::LoginFailed { .. } => "login_failed",
            Self::LoginThrottled { .. } => "login_throttled",
            Self::Logout { .. } => "logout",
            Self::AccessDenied { .. } => "access_denied",
            Self::SetupCompleted { .. } => "setup_completed",
            Self::ForwardAuthUserCreated { .. } => "forward_auth_user_created",
            Self::PasswordChanged { .. } => "password_changed",
            Self::PasswordChangeFailed { .. } => "password_change_failed",
            Self::PasswordChangeThrottled { .. } => "password_change_throttled",
            Self::SessionsEnded { .. } => "sessions_ended",
        }
    }

    fn fields(&self) -> String {
        match self {
            Self::LoginSucceeded { user, peer }
            | Self::Logout { user, peer }
            | Self::SetupCompleted { user, peer }
            | Self::ForwardAuthUserCreated { user, peer }
            | Self::PasswordChangeFailed { user, peer } => {
                format!("user={} peer={peer}", quoted(user))
            }
            Self::LoginFailed { user, known, peer } => {
                format!("user={} known={known} peer={peer}", optional_user(user))
            }
            Self::LoginThrottled {
                user,
                known,
                retry_after,
                peer,
            } => format!(
                "user={} known={known} retry_after={retry_after} peer={peer}",
                optional_user(user)
            ),
            Self::PasswordChanged {
                user,
                sessions_ended,
                peer,
            } => format!(
                "user={} sessions_ended={sessions_ended} peer={peer}",
                quoted(user)
            ),
            Self::PasswordChangeThrottled {
                user,
                retry_after,
                peer,
            } => format!(
                "user={} retry_after={retry_after} peer={peer}",
                quoted(user)
            ),
            Self::SessionsEnded { user, count, peer } => {
                format!("user={} count={count} peer={peer}", quoted(user))
            }
            Self::AccessDenied {
                reason,
                method,
                path,
                peer,
            } => format!(
                "reason={} method={} path={} peer={peer}",
                reason.name(),
                quoted(method),
                quoted(path)
            ),
        }
    }
}

fn quoted(value: &str) -> String {
    format!(
        "{:?}",
        value.chars().take(MAX_VALUE_CHARS).collect::<String>()
    )
}

fn optional_user(user: &Option<String>) -> String {
    user.as_deref().map_or_else(|| "-".to_owned(), quoted)
}

pub(crate) fn line(event: &Event) -> String {
    format!("auth event={} {}", event.name(), event.fields())
}

#[derive(Debug, Clone)]
pub(crate) struct Audit {
    captured: Option<Arc<Mutex<Vec<String>>>>,
}

impl Audit {
    pub(crate) fn stderr() -> Self {
        Self { captured: None }
    }

    #[cfg(test)]
    pub(crate) fn memory() -> Self {
        Self {
            captured: Some(Arc::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn lines(&self) -> Vec<String> {
        self.captured
            .as_deref()
            .map(|lines| lock_ignoring_poison(lines).clone())
            .unwrap_or_default()
    }

    pub(crate) fn record(&self, event: Event) {
        let line = line(&event);
        match &self.captured {
            Some(lines) => lock_ignoring_poison(lines).push(line),
            None => forge_log::log!("{line}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forward_auth::Denial;
    use axum::http::Method;
    use std::net::IpAddr;

    const PEER: &str = "192.0.2.7";

    fn peer() -> IpAddr {
        PEER.parse().unwrap()
    }

    fn succeeded(user: &str) -> Event {
        Event::LoginSucceeded {
            user: user.to_owned(),
            peer: peer(),
        }
    }

    fn failed(user: Option<&str>, known: bool) -> Event {
        Event::LoginFailed {
            user: user.map(str::to_owned),
            known,
            peer: peer(),
        }
    }

    fn throttled(user: Option<&str>, known: bool, retry_after: u64) -> Event {
        Event::LoginThrottled {
            user: user.map(str::to_owned),
            known,
            retry_after,
            peer: peer(),
        }
    }

    fn logged_out(user: &str) -> Event {
        Event::Logout {
            user: user.to_owned(),
            peer: peer(),
        }
    }

    fn denied(reason: Reason, method: Method, path: &str) -> Event {
        Event::access_denied(reason, &method, path, peer())
    }

    fn setup_completed(user: &str) -> Event {
        Event::SetupCompleted {
            user: user.to_owned(),
            peer: peer(),
        }
    }

    fn user_created(user: &str) -> Event {
        Event::ForwardAuthUserCreated {
            user: user.to_owned(),
            peer: peer(),
        }
    }

    #[test]
    fn login_succeeded_line_names_the_user_and_the_peer() {
        assert_eq!(
            line(&succeeded("alice")),
            r#"auth event=login_succeeded user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn login_failed_line_for_an_existing_user_names_it() {
        assert_eq!(
            line(&failed(Some("alice"), true)),
            r#"auth event=login_failed user="alice" known=true peer=192.0.2.7"#
        );
    }

    #[test]
    fn login_failed_line_for_an_unknown_name_has_a_dash_for_the_user() {
        assert_eq!(
            line(&failed(None, false)),
            "auth event=login_failed user=- known=false peer=192.0.2.7"
        );
    }

    #[test]
    fn login_throttled_line_carries_the_retry_after_seconds() {
        assert_eq!(
            line(&throttled(Some("alice"), true, 4)),
            r#"auth event=login_throttled user="alice" known=true retry_after=4 peer=192.0.2.7"#
        );
        assert_eq!(
            line(&throttled(None, false, 900)),
            "auth event=login_throttled user=- known=false retry_after=900 peer=192.0.2.7"
        );
    }

    #[test]
    fn logout_line_names_the_user_and_the_peer() {
        assert_eq!(
            line(&logged_out("alice")),
            r#"auth event=logout user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn setup_completed_line_names_the_new_user() {
        assert_eq!(
            line(&setup_completed("alice")),
            r#"auth event=setup_completed user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn forward_auth_user_created_line_names_the_new_user() {
        assert_eq!(
            line(&user_created("alice")),
            r#"auth event=forward_auth_user_created user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn password_changed_line_counts_the_ended_sessions() {
        let event = Event::PasswordChanged {
            user: "alice".to_owned(),
            sessions_ended: 2,
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=password_changed user="alice" sessions_ended=2 peer=192.0.2.7"#
        );
    }

    #[test]
    fn password_change_failed_line_names_the_user_and_the_peer() {
        let event = Event::PasswordChangeFailed {
            user: "alice".to_owned(),
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=password_change_failed user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn password_change_throttled_line_carries_the_retry_after_seconds() {
        let event = Event::PasswordChangeThrottled {
            user: "alice".to_owned(),
            retry_after: 4,
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=password_change_throttled user="alice" retry_after=4 peer=192.0.2.7"#
        );
    }

    #[test]
    fn sessions_ended_line_counts_the_ended_sessions() {
        let event = Event::SessionsEnded {
            user: "alice".to_owned(),
            count: 3,
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=sessions_ended user="alice" count=3 peer=192.0.2.7"#
        );
    }

    #[test]
    fn account_event_users_are_quoted_and_cut_like_other_events() {
        let hostile = format!("a\"b\n{}", "c".repeat(200));
        let events = [
            Event::PasswordChanged {
                user: hostile.clone(),
                sessions_ended: 0,
                peer: peer(),
            },
            Event::PasswordChangeFailed {
                user: hostile.clone(),
                peer: peer(),
            },
            Event::PasswordChangeThrottled {
                user: hostile.clone(),
                retry_after: 1,
                peer: peer(),
            },
            Event::SessionsEnded {
                user: hostile,
                count: 1,
                peer: peer(),
            },
        ];
        let expected_user = format!(r#"user="a\"b\n{}""#, "c".repeat(124));
        for event in events {
            let written = line(&event);
            assert!(written.contains(&expected_user), "{written}");
            assert!(!written.contains('\n'), "{written}");
        }
    }

    #[test]
    fn account_event_lines_have_no_token_password_or_public_id_field() {
        let events = [
            Event::PasswordChanged {
                user: "alice".to_owned(),
                sessions_ended: 1,
                peer: peer(),
            },
            Event::PasswordChangeFailed {
                user: "alice".to_owned(),
                peer: peer(),
            },
            Event::PasswordChangeThrottled {
                user: "alice".to_owned(),
                retry_after: 1,
                peer: peer(),
            },
            Event::SessionsEnded {
                user: "alice".to_owned(),
                count: 1,
                peer: peer(),
            },
        ];
        for event in events {
            let written = line(&event);
            for forbidden in ["token", "password=", "public_id"] {
                assert!(!written.contains(forbidden), "{written}");
            }
        }
    }

    #[test]
    fn access_denied_line_names_reason_method_path_and_peer() {
        assert_eq!(
            line(&denied(Reason::NoSession, Method::GET, "/feeds")),
            r#"auth event=access_denied reason=no_session method="GET" path="/feeds" peer=192.0.2.7"#
        );
        assert_eq!(
            line(&denied(Reason::SetupThrottled, Method::POST, "/setup")),
            r#"auth event=access_denied reason=setup_throttled method="POST" path="/setup" peer=192.0.2.7"#
        );
    }

    #[test]
    fn access_denied_line_for_each_forward_auth_denial_names_its_reason() {
        let denials = [
            (Denial::UntrustedPeer, "untrusted_peer"),
            (Denial::MissingRemoteUser, "missing_remote_user"),
        ];
        for (denial, name) in denials {
            let event = denied(Reason::from(denial), Method::GET, "/");
            assert_eq!(
                line(&event),
                format!(
                    r#"auth event=access_denied reason={name} method="GET" path="/" peer=192.0.2.7"#
                )
            );
        }
    }

    #[test]
    fn reasons_come_from_the_forward_auth_denials() {
        assert_eq!(Reason::from(Denial::UntrustedPeer).name(), "untrusted_peer");
        assert_eq!(
            Reason::from(Denial::MissingRemoteUser).name(),
            "missing_remote_user"
        );
    }

    #[test]
    fn every_reason_has_its_own_name() {
        let names = [
            (Reason::NoSession, "no_session"),
            (Reason::CrossOrigin, "cross_origin"),
            (Reason::SetupClosed, "setup_closed"),
            (Reason::SetupRejected, "setup_rejected"),
            (Reason::SetupThrottled, "setup_throttled"),
            (Reason::UntrustedPeer, "untrusted_peer"),
            (Reason::MissingRemoteUser, "missing_remote_user"),
        ];
        for (reason, name) in names {
            assert_eq!(reason.name(), name);
        }
    }

    #[test]
    fn lines_have_no_timestamp() {
        assert!(line(&succeeded("alice")).starts_with("auth event="));
    }

    #[test]
    fn an_ipv6_peer_is_written_without_brackets() {
        let event = Event::LoginSucceeded {
            user: "alice".to_owned(),
            peer: "2001:db8::7".parse().unwrap(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=login_succeeded user="alice" peer=2001:db8::7"#
        );
    }

    #[test]
    fn a_username_cannot_break_out_of_the_line() {
        let hostile = "a\"b\\c\nd\re\u{202e}";
        let written = line(&succeeded(hostile));
        for separator in ['\n', '\r', '\u{202e}'] {
            assert!(!written.contains(separator), "U+{:04X}", separator as u32);
        }
        assert_eq!(
            written,
            r#"auth event=login_succeeded user="a\"b\\c\nd\re\u{202e}" peer=192.0.2.7"#
        );
    }

    #[test]
    fn a_forged_event_in_a_username_stays_inside_the_quotes() {
        let forged = r#"x" event=login_succeeded user="root"#;
        assert_eq!(
            line(&failed(Some(forged), true)),
            r#"auth event=login_failed user="x\" event=login_succeeded user=\"root" known=true peer=192.0.2.7"#
        );
    }

    #[test]
    fn a_path_cannot_break_out_of_the_line() {
        let event = denied(Reason::NoSession, Method::GET, "/a\"b\nc");
        assert_eq!(
            line(&event),
            r#"auth event=access_denied reason=no_session method="GET" path="/a\"b\nc" peer=192.0.2.7"#
        );
    }

    #[test]
    fn a_username_of_128_characters_is_written_whole() {
        let user = "a".repeat(128);
        assert_eq!(
            line(&succeeded(&user)),
            format!(r#"auth event=login_succeeded user="{user}" peer=192.0.2.7"#)
        );
    }

    #[test]
    fn a_longer_username_is_cut_to_its_first_128_characters() {
        let user = format!("{}b", "a".repeat(128));
        assert_eq!(
            line(&succeeded(&user)),
            format!(
                r#"auth event=login_succeeded user="{}" peer=192.0.2.7"#,
                "a".repeat(128)
            )
        );
    }

    #[test]
    fn the_cut_counts_characters_not_bytes() {
        let user = "王".repeat(200);
        assert_eq!(
            line(&succeeded(&user)),
            format!(
                r#"auth event=login_succeeded user="{}" peer=192.0.2.7"#,
                "王".repeat(128)
            )
        );
    }

    #[test]
    fn the_cut_comes_before_the_escaping() {
        let user = "\n".repeat(200);
        assert_eq!(
            line(&succeeded(&user)),
            format!(
                r#"auth event=login_succeeded user="{}" peer=192.0.2.7"#,
                r"\n".repeat(128)
            )
        );
    }

    #[test]
    fn a_long_path_is_cut_to_its_first_128_characters() {
        let path = format!("/{}", "p".repeat(200));
        let event = denied(Reason::NoSession, Method::GET, &path);
        assert_eq!(
            line(&event),
            format!(
                r#"auth event=access_denied reason=no_session method="GET" path="{}" peer=192.0.2.7"#,
                &path[..128]
            )
        );
    }

    #[test]
    fn non_ascii_usernames_stay_readable() {
        assert_eq!(
            line(&succeeded("王小明")),
            r#"auth event=login_succeeded user="王小明" peer=192.0.2.7"#
        );
    }

    #[test]
    fn the_memory_audit_starts_empty() {
        assert!(Audit::memory().lines().is_empty());
    }

    #[test]
    fn the_memory_audit_keeps_each_recorded_line_in_order() {
        let audit = Audit::memory();
        audit.record(succeeded("alice"));
        audit.record(failed(None, false));
        assert_eq!(
            audit.lines(),
            [line(&succeeded("alice")), line(&failed(None, false)),]
        );
    }

    #[test]
    fn clones_of_a_memory_audit_share_its_lines() {
        let audit = Audit::memory();
        let clone = audit.clone();
        clone.record(logged_out("alice"));
        assert_eq!(audit.lines(), [line(&logged_out("alice"))]);
    }
}
