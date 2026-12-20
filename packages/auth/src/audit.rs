use crate::authz::{AdminAction, Refusal};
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
    NotAdmin,
    PasswordChangeRequired,
    DisabledUser,
    UsernameCaseConflict,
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
            Self::NotAdmin => "not_admin",
            Self::PasswordChangeRequired => "password_change_required",
            Self::DisabledUser => "disabled_user",
            Self::UsernameCaseConflict => "username_case_conflict",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuditAction {
    Create,
    Reset,
    Promote,
    Demote,
    Disable,
    Enable,
}

impl AuditAction {
    fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Reset => "reset",
            Self::Promote => "promote",
            Self::Demote => "demote",
            Self::Disable => "disable",
            Self::Enable => "enable",
        }
    }
}

impl From<AdminAction> for AuditAction {
    fn from(action: AdminAction) -> Self {
        match action {
            AdminAction::Reset => Self::Reset,
            AdminAction::Promote => Self::Promote,
            AdminAction::Demote => Self::Demote,
            AdminAction::Disable => Self::Disable,
            AdminAction::Enable => Self::Enable,
        }
    }
}

fn refusal_name(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::LastAdmin => "last_admin",
        Refusal::NoOtherAdminCanSignIn => "no_admin_can_sign_in",
        Refusal::TargetIsAdmin => "target_is_admin",
        Refusal::TargetDisabled => "target_disabled",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TempRejection {
    Used,
    Expired,
}

impl TempRejection {
    fn name(self) -> &'static str {
        match self {
            Self::Used => "used",
            Self::Expired => "expired",
        }
    }
}

impl From<Denial> for Reason {
    fn from(denial: Denial) -> Self {
        match denial {
            Denial::UntrustedPeer => Self::UntrustedPeer,
            Denial::MissingRemoteUser => Self::MissingRemoteUser,
            Denial::DisabledUser => Self::DisabledUser,
            Denial::UsernameCaseConflict => Self::UsernameCaseConflict,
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
    UserCreated {
        admin: String,
        user: String,
        peer: IpAddr,
    },
    TempPasswordIssued {
        admin: String,
        user: String,
        sessions_ended: usize,
        peer: IpAddr,
    },
    AdminGranted {
        admin: String,
        user: String,
        peer: IpAddr,
    },
    AdminRevoked {
        admin: String,
        user: String,
        peer: IpAddr,
    },
    UserDisabled {
        admin: String,
        user: String,
        sessions_ended: usize,
        peer: IpAddr,
    },
    UserEnabled {
        admin: String,
        user: String,
        peer: IpAddr,
    },
    AdminActionRefused {
        admin: String,
        action: AuditAction,
        user: String,
        reason: Refusal,
        peer: IpAddr,
    },
    AdminReauthFailed {
        admin: String,
        action: AuditAction,
        user: Option<String>,
        peer: IpAddr,
    },
    AdminReauthThrottled {
        admin: String,
        action: AuditAction,
        user: Option<String>,
        retry_after: u64,
        peer: IpAddr,
    },
    LoginRefused {
        user: String,
        peer: IpAddr,
    },
    TempPasswordRejected {
        user: String,
        reason: TempRejection,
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
            Self::UserCreated { .. } => "user_created",
            Self::TempPasswordIssued { .. } => "temp_password_issued",
            Self::AdminGranted { .. } => "admin_granted",
            Self::AdminRevoked { .. } => "admin_revoked",
            Self::UserDisabled { .. } => "user_disabled",
            Self::UserEnabled { .. } => "user_enabled",
            Self::AdminActionRefused { .. } => "admin_action_refused",
            Self::AdminReauthFailed { .. } => "admin_reauth_failed",
            Self::AdminReauthThrottled { .. } => "admin_reauth_throttled",
            Self::LoginRefused { .. } => "login_refused",
            Self::TempPasswordRejected { .. } => "temp_password_rejected",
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
            Self::UserCreated { admin, user, peer }
            | Self::AdminGranted { admin, user, peer }
            | Self::AdminRevoked { admin, user, peer }
            | Self::UserEnabled { admin, user, peer } => {
                format!("admin={} user={} peer={peer}", quoted(admin), quoted(user))
            }
            Self::TempPasswordIssued {
                admin,
                user,
                sessions_ended,
                peer,
            }
            | Self::UserDisabled {
                admin,
                user,
                sessions_ended,
                peer,
            } => format!(
                "admin={} user={} sessions_ended={sessions_ended} peer={peer}",
                quoted(admin),
                quoted(user)
            ),
            Self::AdminActionRefused {
                admin,
                action,
                user,
                reason,
                peer,
            } => format!(
                "admin={} action={} user={} reason={} peer={peer}",
                quoted(admin),
                action.name(),
                quoted(user),
                refusal_name(*reason)
            ),
            Self::AdminReauthFailed {
                admin,
                action,
                user,
                peer,
            } => format!(
                "admin={} action={} user={} peer={peer}",
                quoted(admin),
                action.name(),
                optional_user(user)
            ),
            Self::AdminReauthThrottled {
                admin,
                action,
                user,
                retry_after,
                peer,
            } => format!(
                "admin={} action={} user={} retry_after={retry_after} peer={peer}",
                quoted(admin),
                action.name(),
                optional_user(user)
            ),
            Self::LoginRefused { user, peer } => {
                format!("user={} reason=disabled peer={peer}", quoted(user))
            }
            Self::TempPasswordRejected { user, reason, peer } => {
                format!("user={} reason={} peer={peer}", quoted(user), reason.name())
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
            (Reason::NotAdmin, "not_admin"),
            (Reason::PasswordChangeRequired, "password_change_required"),
            (Reason::DisabledUser, "disabled_user"),
            (Reason::UsernameCaseConflict, "username_case_conflict"),
        ];
        for (reason, name) in names {
            assert_eq!(reason.name(), name);
        }
    }

    fn admin_events(admin: &str, user: &str) -> Vec<Event> {
        let (admin, user) = (admin.to_owned(), user.to_owned());
        vec![
            Event::UserCreated {
                admin: admin.clone(),
                user: user.clone(),
                peer: peer(),
            },
            Event::TempPasswordIssued {
                admin: admin.clone(),
                user: user.clone(),
                sessions_ended: 2,
                peer: peer(),
            },
            Event::AdminGranted {
                admin: admin.clone(),
                user: user.clone(),
                peer: peer(),
            },
            Event::AdminRevoked {
                admin: admin.clone(),
                user: user.clone(),
                peer: peer(),
            },
            Event::UserDisabled {
                admin: admin.clone(),
                user: user.clone(),
                sessions_ended: 2,
                peer: peer(),
            },
            Event::UserEnabled {
                admin: admin.clone(),
                user: user.clone(),
                peer: peer(),
            },
            Event::AdminActionRefused {
                admin: admin.clone(),
                action: AuditAction::Demote,
                user: user.clone(),
                reason: Refusal::LastAdmin,
                peer: peer(),
            },
            Event::AdminReauthFailed {
                admin: admin.clone(),
                action: AuditAction::Create,
                user: Some(user.clone()),
                peer: peer(),
            },
            Event::AdminReauthThrottled {
                admin,
                action: AuditAction::Create,
                user: Some(user),
                retry_after: 4,
                peer: peer(),
            },
        ]
    }

    #[test]
    fn user_created_line_names_the_admin_and_the_new_user() {
        let event = Event::UserCreated {
            admin: "alice".to_owned(),
            user: "bob".to_owned(),
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=user_created admin="alice" user="bob" peer=192.0.2.7"#
        );
    }

    #[test]
    fn temp_password_issued_line_counts_the_ended_sessions() {
        let event = Event::TempPasswordIssued {
            admin: "alice".to_owned(),
            user: "bob".to_owned(),
            sessions_ended: 3,
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=temp_password_issued admin="alice" user="bob" sessions_ended=3 peer=192.0.2.7"#
        );
    }

    #[test]
    fn admin_granted_and_revoked_lines_name_the_admin_and_the_user() {
        let granted = Event::AdminGranted {
            admin: "alice".to_owned(),
            user: "bob".to_owned(),
            peer: peer(),
        };
        let revoked = Event::AdminRevoked {
            admin: "alice".to_owned(),
            user: "alice".to_owned(),
            peer: peer(),
        };
        assert_eq!(
            line(&granted),
            r#"auth event=admin_granted admin="alice" user="bob" peer=192.0.2.7"#
        );
        assert_eq!(
            line(&revoked),
            r#"auth event=admin_revoked admin="alice" user="alice" peer=192.0.2.7"#
        );
    }

    #[test]
    fn user_disabled_line_counts_the_ended_sessions_and_user_enabled_does_not() {
        let disabled = Event::UserDisabled {
            admin: "alice".to_owned(),
            user: "bob".to_owned(),
            sessions_ended: 2,
            peer: peer(),
        };
        let enabled = Event::UserEnabled {
            admin: "alice".to_owned(),
            user: "bob".to_owned(),
            peer: peer(),
        };
        assert_eq!(
            line(&disabled),
            r#"auth event=user_disabled admin="alice" user="bob" sessions_ended=2 peer=192.0.2.7"#
        );
        assert_eq!(
            line(&enabled),
            r#"auth event=user_enabled admin="alice" user="bob" peer=192.0.2.7"#
        );
    }

    #[test]
    fn admin_action_refused_line_names_the_action_and_each_reason() {
        let reasons = [
            (Refusal::LastAdmin, "last_admin"),
            (Refusal::NoOtherAdminCanSignIn, "no_admin_can_sign_in"),
            (Refusal::TargetIsAdmin, "target_is_admin"),
            (Refusal::TargetDisabled, "target_disabled"),
        ];
        for (reason, name) in reasons {
            let event = Event::AdminActionRefused {
                admin: "alice".to_owned(),
                action: AuditAction::Disable,
                user: "bob".to_owned(),
                reason,
                peer: peer(),
            };
            assert_eq!(
                line(&event),
                format!(
                    r#"auth event=admin_action_refused admin="alice" action=disable user="bob" reason={name} peer=192.0.2.7"#
                )
            );
        }
    }

    #[test]
    fn admin_reauth_failed_line_names_the_action_and_the_user_or_a_dash() {
        let with_user = Event::AdminReauthFailed {
            admin: "alice".to_owned(),
            action: AuditAction::Reset,
            user: Some("bob".to_owned()),
            peer: peer(),
        };
        let without_user = Event::AdminReauthFailed {
            admin: "alice".to_owned(),
            action: AuditAction::Create,
            user: None,
            peer: peer(),
        };
        assert_eq!(
            line(&with_user),
            r#"auth event=admin_reauth_failed admin="alice" action=reset user="bob" peer=192.0.2.7"#
        );
        assert_eq!(
            line(&without_user),
            r#"auth event=admin_reauth_failed admin="alice" action=create user=- peer=192.0.2.7"#
        );
    }

    #[test]
    fn admin_reauth_throttled_line_carries_the_retry_after_seconds() {
        let event = Event::AdminReauthThrottled {
            admin: "alice".to_owned(),
            action: AuditAction::Promote,
            user: Some("bob".to_owned()),
            retry_after: 8,
            peer: peer(),
        };
        let without_user = Event::AdminReauthThrottled {
            admin: "alice".to_owned(),
            action: AuditAction::Create,
            user: None,
            retry_after: 900,
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=admin_reauth_throttled admin="alice" action=promote user="bob" retry_after=8 peer=192.0.2.7"#
        );
        assert_eq!(
            line(&without_user),
            r#"auth event=admin_reauth_throttled admin="alice" action=create user=- retry_after=900 peer=192.0.2.7"#
        );
    }

    #[test]
    fn every_action_has_its_own_name() {
        let names = [
            (AuditAction::Create, "create"),
            (AuditAction::Reset, "reset"),
            (AuditAction::Promote, "promote"),
            (AuditAction::Demote, "demote"),
            (AuditAction::Disable, "disable"),
            (AuditAction::Enable, "enable"),
        ];
        for (action, name) in names {
            assert_eq!(action.name(), name);
        }
    }

    #[test]
    fn audit_actions_come_from_the_admin_actions() {
        let pairs = [
            (AdminAction::Reset, AuditAction::Reset),
            (AdminAction::Promote, AuditAction::Promote),
            (AdminAction::Demote, AuditAction::Demote),
            (AdminAction::Disable, AuditAction::Disable),
            (AdminAction::Enable, AuditAction::Enable),
        ];
        for (admin_action, audit_action) in pairs {
            assert_eq!(AuditAction::from(admin_action), audit_action);
        }
    }

    #[test]
    fn login_refused_line_names_the_disabled_reason() {
        let event = Event::LoginRefused {
            user: "bob".to_owned(),
            peer: peer(),
        };
        assert_eq!(
            line(&event),
            r#"auth event=login_refused user="bob" reason=disabled peer=192.0.2.7"#
        );
    }

    #[test]
    fn temp_password_rejected_line_names_used_and_expired() {
        for (reason, name) in [
            (TempRejection::Used, "used"),
            (TempRejection::Expired, "expired"),
        ] {
            let event = Event::TempPasswordRejected {
                user: "bob".to_owned(),
                reason,
                peer: peer(),
            };
            assert_eq!(
                line(&event),
                format!(
                    r#"auth event=temp_password_rejected user="bob" reason={name} peer=192.0.2.7"#
                )
            );
        }
    }

    #[test]
    fn access_denied_line_names_the_admin_and_disabled_user_reasons() {
        let reasons = [
            (Reason::NotAdmin, "not_admin"),
            (Reason::PasswordChangeRequired, "password_change_required"),
            (Reason::DisabledUser, "disabled_user"),
            (Reason::UsernameCaseConflict, "username_case_conflict"),
        ];
        for (reason, name) in reasons {
            assert_eq!(
                line(&denied(reason, Method::GET, "/account/users")),
                format!(
                    r#"auth event=access_denied reason={name} method="GET" path="/account/users" peer=192.0.2.7"#
                )
            );
        }
    }

    #[test]
    fn admin_event_names_are_quoted_and_cut_like_other_events() {
        let hostile = format!("a\"b\n{}", "c".repeat(200));
        let expected = format!(r#""a\"b\n{}""#, "c".repeat(124));
        for event in admin_events(&hostile, &hostile) {
            let written = line(&event);
            assert!(written.contains(&format!("admin={expected}")), "{written}");
            assert!(written.contains(&format!("user={expected}")), "{written}");
            assert!(!written.contains('\n'), "{written}");
        }
    }

    #[test]
    fn admin_event_lines_have_no_password_temp_hash_or_token_field() {
        for event in admin_events("alice", "bob") {
            let written = line(&event);
            for forbidden in ["password=", "temp=", "temp_password=", "hash=", "token="] {
                assert!(!written.contains(forbidden), "{written}");
            }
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
