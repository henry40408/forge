use crate::Viewer;
use crate::account::account_response;
use crate::admin_page::forbidden_page;
use crate::audit::{Event, Reason};
use crate::current_user::{password_change_redirect, signed_out_response};
use crate::identity::Identity;
use crate::routes::{Auth, ServerError, current_identity};
use crate::users::{OtherAdmins, User};
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use std::net::SocketAddr;
use ui::Lang;

pub struct RequireAdmin {
    pub user: User,
    pub reauth: Reauth,
    pub lang: Lang,
}

impl RequireAdmin {
    pub(crate) fn viewer(&self) -> Viewer {
        Viewer {
            can_log_out: self.reauth == Reauth::Password,
            is_admin: true,
            lang: self.lang,
        }
    }
}

impl FromRequestParts<Auth> for RequireAdmin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &Auth) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let identity = current_identity(state, &parts.headers, peer)
            .map_err(|error| ServerError::from(error).into_response())?;
        let Some(identity) = identity else {
            return Err(signed_out_response(state, parts, peer));
        };
        if identity.needs_password_change() {
            return Err(password_change_redirect(state, parts, peer));
        }
        let lang = Lang::from_headers(&parts.headers);
        if !identity.user().is_admin {
            return Err(not_admin_response(
                state,
                parts,
                peer,
                identity.viewer(lang),
            ));
        }
        Ok(Self {
            reauth: reauth_of(&identity),
            user: identity.user().clone(),
            lang,
        })
    }
}

pub(crate) fn reauth_for_mode(forward_auth: bool) -> Reauth {
    if forward_auth {
        return Reauth::Proxy;
    }
    Reauth::Password
}

fn reauth_of(identity: &Identity) -> Reauth {
    match identity {
        Identity::Session { .. } => Reauth::Password,
        Identity::ForwardAuth(_) => Reauth::Proxy,
    }
}

pub(crate) fn not_admin_response(
    state: &Auth,
    parts: &Parts,
    peer: SocketAddr,
    viewer: Viewer,
) -> Response {
    state.audit().record(Event::access_denied(
        Reason::NotAdmin,
        &parts.method,
        parts.uri.path(),
        peer.ip(),
    ));
    account_response(StatusCode::FORBIDDEN, forbidden_page(state.page, viewer))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reauth {
    Password,
    Proxy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminAction {
    Reset,
    Promote,
    Demote,
    Disable,
    Enable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    LastAdmin,
    NoOtherAdminCanSignIn,
    TargetIsAdmin,
    TargetDisabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    AlreadyDone,
    Refused(Refusal),
    NotOffered,
}

pub struct TargetContext<'a> {
    pub admin: &'a User,
    pub target: &'a User,
    pub other_admins: OtherAdmins,
    pub reauth: Reauth,
}

impl TargetContext<'_> {
    fn is_self(&self) -> bool {
        self.admin.id == self.target.id
    }

    fn other_admins_who_can_sign_in(&self) -> i64 {
        match self.reauth {
            Reauth::Password => self.other_admins.with_password,
            Reauth::Proxy => self.other_admins.total,
        }
    }
}

pub fn verdict(action: AdminAction, context: &TargetContext) -> Verdict {
    match action {
        AdminAction::Reset => reset_verdict(context),
        AdminAction::Promote => promote_verdict(context),
        AdminAction::Demote => demote_verdict(context),
        AdminAction::Disable => disable_verdict(context),
        AdminAction::Enable => enable_verdict(context),
    }
}

fn reset_verdict(context: &TargetContext) -> Verdict {
    if context.reauth == Reauth::Proxy || context.is_self() {
        return Verdict::NotOffered;
    }
    Verdict::Allowed
}

fn promote_verdict(context: &TargetContext) -> Verdict {
    if context.is_self() {
        return Verdict::NotOffered;
    }
    if context.target.is_admin {
        return Verdict::AlreadyDone;
    }
    if context.target.is_disabled() {
        return Verdict::Refused(Refusal::TargetDisabled);
    }
    Verdict::Allowed
}

fn demote_verdict(context: &TargetContext) -> Verdict {
    if !context.target.is_admin {
        return Verdict::AlreadyDone;
    }
    if context.other_admins_who_can_sign_in() > 0 {
        return Verdict::Allowed;
    }
    if context.other_admins.total == 0 {
        return Verdict::Refused(Refusal::LastAdmin);
    }
    Verdict::Refused(Refusal::NoOtherAdminCanSignIn)
}

fn disable_verdict(context: &TargetContext) -> Verdict {
    if context.is_self() {
        return Verdict::NotOffered;
    }
    if context.target.is_disabled() {
        return Verdict::AlreadyDone;
    }
    if context.target.is_admin {
        return Verdict::Refused(Refusal::TargetIsAdmin);
    }
    Verdict::Allowed
}

fn enable_verdict(context: &TargetContext) -> Verdict {
    if context.is_self() {
        return Verdict::NotOffered;
    }
    if !context.target.is_disabled() {
        return Verdict::AlreadyDone;
    }
    Verdict::Allowed
}

pub fn is_admin(user: &User) -> bool {
    user.is_admin
}

pub(crate) fn can_act(user: &User, reauth: Reauth) -> bool {
    is_admin(user) && (reauth == Reauth::Proxy || !user.must_change_password)
}

pub(crate) fn viewer_of(user: &User, can_log_out: bool, lang: Lang) -> Viewer {
    Viewer {
        can_log_out,
        is_admin: is_admin(user),
        lang,
    }
}

pub fn can_create_users(reauth: Reauth) -> bool {
    reauth == Reauth::Password
}

pub fn can_manage_users(viewer: Viewer) -> bool {
    viewer.is_admin
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMIN_ID: i64 = 1;
    const OTHER_ID: i64 = 2;

    fn user(id: i64) -> User {
        User {
            id,
            username: format!("user{id}"),
            password_hash: Some("hash".to_owned()),
            is_admin: false,
            must_change_password: false,
            temp_password_expires_at: None,
            disabled_at: None,
        }
    }

    fn admin_user(id: i64) -> User {
        User {
            is_admin: true,
            ..user(id)
        }
    }

    fn disabled_user(id: i64) -> User {
        User {
            disabled_at: Some(5),
            ..user(id)
        }
    }

    fn passwordless_user(id: i64) -> User {
        User {
            password_hash: None,
            ..user(id)
        }
    }

    fn others(total: i64, with_password: i64) -> OtherAdmins {
        OtherAdmins {
            total,
            with_password,
        }
    }

    fn decide(
        action: AdminAction,
        target: &User,
        other_admins: OtherAdmins,
        reauth: Reauth,
    ) -> Verdict {
        let admin = admin_user(ADMIN_ID);
        verdict(
            action,
            &TargetContext {
                admin: &admin,
                target,
                other_admins,
                reauth,
            },
        )
    }

    fn decide_for_self(action: AdminAction, other_admins: OtherAdmins, reauth: Reauth) -> Verdict {
        decide(action, &admin_user(ADMIN_ID), other_admins, reauth)
    }

    const MODES: [Reauth; 2] = [Reauth::Password, Reauth::Proxy];
    const COUNTS: [(i64, i64); 3] = [(0, 0), (1, 0), (1, 1)];

    fn every_count(check: impl Fn(OtherAdmins, Reauth)) {
        for reauth in MODES {
            for (total, with_password) in COUNTS {
                check(others(total, with_password), reauth);
            }
        }
    }

    #[test]
    fn reset_is_offered_for_every_other_user_in_password_mode_only() {
        let targets = [
            user(OTHER_ID),
            admin_user(OTHER_ID),
            disabled_user(OTHER_ID),
            passwordless_user(OTHER_ID),
        ];
        every_count(|other_admins, reauth| {
            let expected = match reauth {
                Reauth::Password => Verdict::Allowed,
                Reauth::Proxy => Verdict::NotOffered,
            };
            for target in &targets {
                assert_eq!(
                    decide(AdminAction::Reset, target, other_admins, reauth),
                    expected
                );
            }
        });
    }

    #[test]
    fn reset_is_never_offered_for_oneself() {
        every_count(|other_admins, reauth| {
            assert_eq!(
                decide_for_self(AdminAction::Reset, other_admins, reauth),
                Verdict::NotOffered
            );
        });
    }

    #[test]
    fn promote_allows_an_enabled_non_admin() {
        let targets = [user(OTHER_ID), passwordless_user(OTHER_ID)];
        every_count(|other_admins, reauth| {
            for target in &targets {
                assert_eq!(
                    decide(AdminAction::Promote, target, other_admins, reauth),
                    Verdict::Allowed
                );
            }
        });
    }

    #[test]
    fn promote_refuses_a_disabled_target_and_is_done_for_an_admin() {
        every_count(|other_admins, reauth| {
            assert_eq!(
                decide(
                    AdminAction::Promote,
                    &disabled_user(OTHER_ID),
                    other_admins,
                    reauth
                ),
                Verdict::Refused(Refusal::TargetDisabled)
            );
            assert_eq!(
                decide(
                    AdminAction::Promote,
                    &admin_user(OTHER_ID),
                    other_admins,
                    reauth
                ),
                Verdict::AlreadyDone
            );
        });
    }

    #[test]
    fn promote_is_never_offered_for_oneself() {
        every_count(|other_admins, reauth| {
            assert_eq!(
                decide_for_self(AdminAction::Promote, other_admins, reauth),
                Verdict::NotOffered
            );
        });
    }

    #[test]
    fn demote_is_already_done_for_a_non_admin() {
        let targets = [
            user(OTHER_ID),
            disabled_user(OTHER_ID),
            passwordless_user(OTHER_ID),
        ];
        every_count(|other_admins, reauth| {
            for target in &targets {
                assert_eq!(
                    decide(AdminAction::Demote, target, other_admins, reauth),
                    Verdict::AlreadyDone
                );
            }
        });
    }

    #[test]
    fn demote_refuses_the_last_admin_in_both_modes() {
        for reauth in MODES {
            assert_eq!(
                decide_for_self(AdminAction::Demote, others(0, 0), reauth),
                Verdict::Refused(Refusal::LastAdmin)
            );
            assert_eq!(
                decide(
                    AdminAction::Demote,
                    &admin_user(OTHER_ID),
                    others(0, 0),
                    reauth
                ),
                Verdict::Refused(Refusal::LastAdmin)
            );
        }
    }

    #[test]
    fn demote_counts_only_other_admins_with_a_password_in_password_mode() {
        let target = admin_user(OTHER_ID);
        assert_eq!(
            decide(AdminAction::Demote, &target, others(1, 0), Reauth::Password),
            Verdict::Refused(Refusal::NoOtherAdminCanSignIn)
        );
        assert_eq!(
            decide(AdminAction::Demote, &target, others(1, 1), Reauth::Password),
            Verdict::Allowed
        );
    }

    #[test]
    fn demote_counts_every_other_admin_under_forward_auth() {
        let target = admin_user(OTHER_ID);
        assert_eq!(
            decide(AdminAction::Demote, &target, others(1, 0), Reauth::Proxy),
            Verdict::Allowed
        );
        assert_eq!(
            decide(AdminAction::Demote, &target, others(1, 1), Reauth::Proxy),
            Verdict::Allowed
        );
    }

    #[test]
    fn demote_allows_oneself_while_another_admin_can_sign_in() {
        assert_eq!(
            decide_for_self(AdminAction::Demote, others(1, 1), Reauth::Password),
            Verdict::Allowed
        );
        assert_eq!(
            decide_for_self(AdminAction::Demote, others(1, 0), Reauth::Password),
            Verdict::Refused(Refusal::NoOtherAdminCanSignIn)
        );
        assert_eq!(
            decide_for_self(AdminAction::Demote, others(1, 0), Reauth::Proxy),
            Verdict::Allowed
        );
    }

    #[test]
    fn disable_allows_an_enabled_non_admin() {
        let targets = [user(OTHER_ID), passwordless_user(OTHER_ID)];
        every_count(|other_admins, reauth| {
            for target in &targets {
                assert_eq!(
                    decide(AdminAction::Disable, target, other_admins, reauth),
                    Verdict::Allowed
                );
            }
        });
    }

    #[test]
    fn disable_refuses_an_admin_and_is_done_for_a_disabled_user() {
        every_count(|other_admins, reauth| {
            assert_eq!(
                decide(
                    AdminAction::Disable,
                    &admin_user(OTHER_ID),
                    other_admins,
                    reauth
                ),
                Verdict::Refused(Refusal::TargetIsAdmin)
            );
            assert_eq!(
                decide(
                    AdminAction::Disable,
                    &disabled_user(OTHER_ID),
                    other_admins,
                    reauth
                ),
                Verdict::AlreadyDone
            );
        });
    }

    #[test]
    fn disable_and_enable_are_never_offered_for_oneself() {
        every_count(|other_admins, reauth| {
            for action in [AdminAction::Disable, AdminAction::Enable] {
                assert_eq!(
                    decide_for_self(action, other_admins, reauth),
                    Verdict::NotOffered
                );
            }
        });
    }

    #[test]
    fn enable_allows_a_disabled_user_and_is_done_for_an_enabled_one() {
        every_count(|other_admins, reauth| {
            assert_eq!(
                decide(
                    AdminAction::Enable,
                    &disabled_user(OTHER_ID),
                    other_admins,
                    reauth
                ),
                Verdict::Allowed
            );
            for target in [user(OTHER_ID), admin_user(OTHER_ID)] {
                assert_eq!(
                    decide(AdminAction::Enable, &target, other_admins, reauth),
                    Verdict::AlreadyDone
                );
            }
        });
    }

    #[test]
    fn only_password_mode_can_create_users() {
        assert!(can_create_users(Reauth::Password));
        assert!(!can_create_users(Reauth::Proxy));
    }

    #[test]
    fn only_admin_viewers_can_manage_users() {
        for can_log_out in [true, false] {
            assert!(can_manage_users(Viewer {
                can_log_out,
                is_admin: true,
                lang: Lang::ZhHant,
            }));
            assert!(!can_manage_users(Viewer {
                can_log_out,
                is_admin: false,
                lang: Lang::ZhHant,
            }));
        }
    }
}

#[cfg(test)]
mod extractor_tests {
    use super::*;
    use crate::routes::tests::{
        TestApp, VALID_PASSWORD, app_with_alice, assert_redirect, forward_auth_get, get_request,
        with_cookie,
    };
    use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY};

    const PROBE: &str = "/admin-probe";

    fn app_with_alice_and_bob() -> TestApp {
        let app = app_with_alice();
        app.add_user_with_password("bob", VALID_PASSWORD);
        app
    }

    #[tokio::test]
    async fn a_visitor_without_a_session_is_sent_to_login() {
        let app = app_with_alice();
        let reply = app.send(get_request(PROBE), "").await;
        assert_redirect(&reply, "/login");
        assert!(
            app.audit_lines()
                .iter()
                .any(|line| line.contains("reason=no_session"))
        );
    }

    #[tokio::test]
    async fn an_admin_session_reaches_the_handler() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let reply = app.send(with_cookie(get_request(PROBE), &cookie), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, "<p>alice</p>");
        assert!(app.audit_lines().is_empty());
    }

    #[tokio::test]
    async fn an_ordinary_user_gets_the_forbidden_page_and_a_log_line() {
        let app = app_with_alice_and_bob();
        let cookie = app.session_cookie_for("bob");
        let reply = app.send(with_cookie(get_request(PROBE), &cookie), "").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        ui::assert_contract(&reply.body);
        assert!(reply.body.contains("<h1>沒有權限</h1>"));
        assert!(reply.body.contains("只有 admin 可以管理使用者。"));
        assert!(!reply.body.contains("/account/users"));
        assert_eq!(reply.header(CONTENT_SECURITY_POLICY), Some(ui::PAGE_CSP));
        assert_eq!(reply.header(CACHE_CONTROL), Some("no-store"));
        assert_eq!(
            app.audit_lines(),
            [
                r#"auth event=access_denied reason=not_admin method="GET" path="/admin-probe" peer=192.0.2.7"#
            ]
        );
    }

    #[tokio::test]
    async fn an_admin_demoted_after_signing_in_is_forbidden_on_the_next_request() {
        let app = app_with_alice_and_bob();
        let cookie = app.session_cookie_for("alice");
        app.make_ordinary("alice");
        let reply = app.send(with_cookie(get_request(PROBE), &cookie), "").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn an_admin_who_must_change_the_password_is_sent_to_set_password() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        app.require_password_change("alice");
        let reply = app.send(with_cookie(get_request(PROBE), &cookie), "").await;
        assert_redirect(&reply, "/account/set-password");
        assert_eq!(
            app.audit_lines(),
            [
                r#"auth event=access_denied reason=password_change_required method="GET" path="/admin-probe" peer=192.0.2.7"#
            ]
        );
    }

    #[tokio::test]
    async fn a_forward_auth_admin_reaches_the_handler() {
        let app = TestApp::forward_auth();
        let reply = forward_auth_get(&app, PROBE, "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, "<p>alice</p>");
    }

    #[tokio::test]
    async fn a_forward_auth_user_who_is_not_admin_is_forbidden() {
        let app = TestApp::forward_auth();
        forward_auth_get(&app, PROBE, "alice").await;
        let reply = forward_auth_get(&app, PROBE, "bob").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert!(reply.body.contains("<h1>沒有權限</h1>"));
        assert!(
            app.audit_lines()
                .iter()
                .any(|line| line.contains("reason=not_admin"))
        );
    }

    fn admin_with(reauth: Reauth) -> RequireAdmin {
        RequireAdmin {
            user: User {
                id: 1,
                username: "alice".to_owned(),
                password_hash: None,
                is_admin: true,
                must_change_password: false,
                temp_password_expires_at: None,
                disabled_at: None,
            },
            reauth,
            lang: Lang::ZhHant,
        }
    }

    #[test]
    fn the_viewer_of_an_admin_can_log_out_only_with_a_password_session() {
        let password = admin_with(Reauth::Password).viewer();
        let proxy = admin_with(Reauth::Proxy).viewer();
        assert_eq!(
            password,
            Viewer {
                can_log_out: true,
                is_admin: true,
                lang: Lang::ZhHant,
            }
        );
        assert_eq!(
            proxy,
            Viewer {
                can_log_out: false,
                is_admin: true,
                lang: Lang::ZhHant,
            }
        );
    }
}
