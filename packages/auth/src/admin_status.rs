use crate::account::account_response;
use crate::admin::{AdminPost, Stop, Target, find_target, requested_target, user_view};
use crate::admin_page::{
    Done, SectionAlert, USERS_PATH, UserView, Verdicts, refusal_alert, user_page,
};
use crate::audit::Event;
use crate::authz::{self, AdminAction, Refusal, Verdict};
use crate::routes::{Auth, not_found, now, same_origin_post};
use crate::users::{self, AdminWrite, User};
use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use rusqlite::Connection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Promote,
    Demote,
    Disable,
    Enable,
}

impl Change {
    fn action(self) -> AdminAction {
        match self {
            Self::Promote => AdminAction::Promote,
            Self::Demote => AdminAction::Demote,
            Self::Disable => AdminAction::Disable,
            Self::Enable => AdminAction::Enable,
        }
    }

    fn done(self) -> Done {
        match self {
            Self::Promote => Done::Promoted,
            Self::Demote => Done::Demoted,
            Self::Disable => Done::Disabled,
            Self::Enable => Done::Enabled,
        }
    }

    fn apply(self, conn: &Connection, write: &AdminWrite) -> rusqlite::Result<Option<usize>> {
        match self {
            Self::Promote => users::grant_admin(conn, write).map(applied_with_no_sessions),
            Self::Demote => users::revoke_admin(conn, write).map(applied_with_no_sessions),
            Self::Disable => users::disable(conn, write, now()),
            Self::Enable => users::enable(conn, write).map(applied_with_no_sessions),
        }
    }

    fn event(self, post: &AdminPost, target: &User, sessions_ended: usize) -> Event {
        let admin = post.admin.user.username.clone();
        let user = target.username.clone();
        let peer = post.peer.ip();
        match self {
            Self::Promote => Event::AdminGranted { admin, user, peer },
            Self::Demote => Event::AdminRevoked { admin, user, peer },
            Self::Disable => Event::UserDisabled {
                admin,
                user,
                sessions_ended,
                peer,
            },
            Self::Enable => Event::UserEnabled { admin, user, peer },
        }
    }
}

fn applied_with_no_sessions(applied: bool) -> Option<usize> {
    applied.then_some(0)
}

struct Refused<'a> {
    post: &'a AdminPost,
    change: Change,
    target: &'a Target,
    refusal: Refusal,
}

impl Refused<'_> {
    fn record(&self) {
        self.post.auth.audit().record(Event::AdminActionRefused {
            admin: self.post.admin.user.username.clone(),
            action: self.change.action().into(),
            user: self.target.user.username.clone(),
            reason: self.refusal,
            peer: self.post.peer.ip(),
        });
    }

    fn respond(&self, verdicts: Verdicts) -> Response {
        self.record();
        let name = &self.target.user.username;
        let message = refusal_alert(self.refusal, name, self.post.admin.lang);
        let alert = SectionAlert {
            action: self.change.action(),
            message: &message,
        };
        let view = UserView {
            verdicts,
            alert: Some(alert),
            ..user_view(&self.post.auth, &self.post.admin, self.target)
        };
        account_response(StatusCode::BAD_REQUEST, user_page(&view))
    }
}

fn finished(post: &AdminPost, change: Change, target: &User) -> Response {
    if change == Change::Demote && target.id == post.admin.user.id {
        return Redirect::to("/").into_response();
    }
    let done = change.done().name();
    Redirect::to(&format!("{USERS_PATH}/{}?done={done}", target.id)).into_response()
}

fn decide(post: &AdminPost, change: Change, target: &Target) -> Result<(), Stop> {
    let context = target.context(&post.admin);
    match authz::verdict(change.action(), &context) {
        Verdict::Allowed => Ok(()),
        Verdict::NotOffered => Err(not_found().into()),
        Verdict::AlreadyDone => Err(finished(post, change, &target.user).into()),
        Verdict::Refused(refusal) => {
            let refused = Refused {
                post,
                change,
                target,
                refusal,
            };
            Err(refused.respond(target.verdicts(&post.admin)).into())
        }
    }
}

fn write_refused(
    post: &AdminPost,
    change: Change,
    target_id: i64,
    conn: &Connection,
) -> rusqlite::Result<Response> {
    if let Some(forbidden) = post.lost_admin(conn)? {
        return Ok(forbidden);
    }
    let Some(fresh) = find_target(conn, target_id)? else {
        return Ok(not_found());
    };
    let action = change.action();
    Ok(match authz::verdict(action, &fresh.context(&post.admin)) {
        Verdict::AlreadyDone => finished(post, change, &fresh.user),
        Verdict::Refused(refusal) => {
            let refused = Refused {
                post,
                change,
                target: &fresh,
                refusal,
            };
            let offered = fresh.verdicts(&post.admin).with(action, Verdict::Allowed);
            refused.respond(offered)
        }
        _ => not_found(),
    })
}

fn write(post: &AdminPost, change: Change, target: &Target) -> Result<usize, Stop> {
    let conn = post.auth.lock_db();
    let applied = change.apply(&conn, &post.write_for(&target.user))?;
    let Some(sessions_ended) = applied else {
        return Err(write_refused(post, change, target.user.id, &conn)?.into());
    };
    Ok(sessions_ended)
}

async fn perform(post: &AdminPost, id: &str, change: Change) -> Result<Response, Stop> {
    let target = requested_target(&post.auth, id)?;
    decide(post, change, &target)?;
    post.confirm_target(change.action(), &target).await?;
    let sessions_ended = write(post, change, &target)?;
    let event = change.event(post, &target.user, sessions_ended);
    post.auth.audit().record(event);
    Ok(finished(post, change, &target.user))
}

async fn promote(Path(id): Path<String>, post: AdminPost) -> Result<Response, Stop> {
    perform(&post, &id, Change::Promote).await
}

async fn demote(Path(id): Path<String>, post: AdminPost) -> Result<Response, Stop> {
    perform(&post, &id, Change::Demote).await
}

async fn disable(Path(id): Path<String>, post: AdminPost) -> Result<Response, Stop> {
    perform(&post, &id, Change::Disable).await
}

async fn enable(Path(id): Path<String>, post: AdminPost) -> Result<Response, Stop> {
    perform(&post, &id, Change::Enable).await
}

pub(crate) fn router() -> Router<Auth> {
    Router::new()
        .route("/account/users/{id}/promote", same_origin_post(promote))
        .route("/account/users/{id}/demote", same_origin_post(demote))
        .route("/account/users/{id}/disable", same_origin_post(disable))
        .route("/account/users/{id}/enable", same_origin_post(enable))
}

#[cfg(test)]
mod tests {
    use crate::admin::tests::{
        LOGIN_FAILED, LOSSES, PEER, PROXY, WAIT_ONE_SECOND, WRONG_PASSWORD, action_path,
        add_admin_without_password, app_with_alice_and, assert_forbidden_page,
        assert_section_alert, audit_line, changed_during_reauth, confirmed, disable_in_database,
        form_action, forward_auth_post, get_as, mistaken, not_admin_line, post_as, user_of,
        user_path,
    };
    use crate::admin_page::{USERS_PATH, WRONG_ADMIN_PASSWORD};
    use crate::routes::tests::{
        Reply, TestApp, VALID_PASSWORD, assert_account_response, assert_audit, assert_audited,
        assert_redirect, assert_throttled, bare_post_request, forward_auth_get, is_signed_in,
        is_signed_out, login_as, post_request, with_cookie,
    };
    use axum::http::StatusCode;
    use axum::http::request::Builder;
    use std::time::Duration;

    const ACTIONS: [&str; 4] = ["promote", "demote", "disable", "enable"];
    const UNKNOWN_IDS: [&str; 4] = ["999", "abc", "-1", "99999999999999999999"];
    const LAST_ADMIN: &str = "只剩一個 admin，不能取消。";
    const NO_ADMIN_CAN_SIGN_IN: &str = "其他 admin 都不能登入，不能取消。";
    const CAROL_IS_ADMIN: &str = "不能停用 admin。要停用 carol，請先取消 admin 身分。";
    const BOB_IS_ADMIN: &str = "不能停用 admin。要停用 bob，請先取消 admin 身分。";
    const BOB_IS_DISABLED: &str = "要把 bob 設為 admin，請先恢復 bob。";

    struct Case {
        action: &'static str,
        target: &'static str,
        heading: &'static str,
        done: &'static str,
        status: &'static str,
        logged: &'static str,
    }

    fn case_of(action: &str) -> Case {
        match action {
            "promote" => Case {
                action: "promote",
                target: "bob",
                heading: "設為 admin",
                done: "promoted",
                status: "已把 bob 設為 admin。",
                logged: r#"admin_granted admin="alice" user="bob""#,
            },
            "demote" => Case {
                action: "demote",
                target: "carol",
                heading: "取消 admin 身分",
                done: "demoted",
                status: "已取消 carol 的 admin 身分。",
                logged: r#"admin_revoked admin="alice" user="carol""#,
            },
            "disable" => Case {
                action: "disable",
                target: "bob",
                heading: "停用使用者",
                done: "disabled",
                status: "已停用 bob，bob 的所有裝置都已登出。",
                logged: r#"user_disabled admin="alice" user="bob" sessions_ended=0"#,
            },
            "enable" => Case {
                action: "enable",
                target: "bob",
                heading: "恢復使用者",
                done: "enabled",
                status: "已恢復 bob，bob 可以再登入。",
                logged: r#"user_enabled admin="alice" user="bob""#,
            },
            other => panic!("unknown action {other}"),
        }
    }

    struct Scenario {
        app: TestApp,
        cookie: String,
        case: Case,
    }

    impl Scenario {
        fn new(action: &str) -> Self {
            let app = app_with_alice_and(&["bob", "carol"]);
            match action {
                "demote" => app.make_admin("carol"),
                "enable" => disable_in_database(&app, "bob"),
                _ => {}
            }
            let cookie = app.session_cookie_for("alice");
            Self {
                app,
                cookie,
                case: case_of(action),
            }
        }

        fn uri(&self) -> String {
            action_path(&self.app, self.case.target, self.case.action)
        }

        fn location(&self) -> String {
            location(&self.app, self.case.target, self.case.done)
        }

        fn success_line(&self) -> String {
            audit_line(self.case.logged, PEER)
        }

        fn refusal_line(&self, reason: &str) -> String {
            refusal_line(self.case.action, self.case.target, reason)
        }

        fn state(&self) -> (bool, bool) {
            let user = user_of(&self.app, self.case.target);
            (user.is_admin, user.is_disabled())
        }

        async fn submit(&self, body: &str) -> Reply {
            post_as(&self.app, &self.cookie, &self.uri(), body).await
        }

        fn stalled_request(&self) -> Builder {
            with_cookie(post_request(&self.uri()), &self.cookie)
        }
    }

    fn location(app: &TestApp, name: &str, done: &str) -> String {
        format!("{}?done={done}", user_path(app, name))
    }

    fn refusal_line(action: &str, target: &str, reason: &str) -> String {
        audit_line(
            &format!(
                r#"admin_action_refused admin="alice" action={action} user="{target}" reason={reason}"#
            ),
            PEER,
        )
    }

    fn done_elsewhere(app: &TestApp, action: &str) {
        match action {
            "promote" => app.make_admin("bob"),
            "demote" => app.make_ordinary("carol"),
            "disable" => disable_in_database(app, "bob"),
            "enable" => app.set_user_flag("bob", "disabled_at = NULL"),
            other => panic!("unknown action {other}"),
        }
    }

    async fn assert_routes_are_mounted(app: &TestApp, cookie: &str) {
        let uri = action_path(app, "bob", "demote");
        let reply = post_as(app, cookie, &uri, &confirmed("")).await;
        assert_redirect(&reply, &location(app, "bob", "demoted"));
    }

    async fn forward_auth_app() -> TestApp {
        let app = TestApp::forward_auth();
        for name in ["alice", "bob", "carol"] {
            forward_auth_get(&app, "/", name).await;
        }
        app
    }

    async fn act_through_proxy(app: &TestApp, name: &str, action: &str) -> Reply {
        let uri = action_path(app, name, action);
        forward_auth_post(app, "alice", &uri).await
    }

    async fn assert_four_actions_work_through_the_proxy(app: &TestApp) {
        let promote = act_through_proxy(app, "bob", "promote").await;
        assert_redirect(&promote, &location(app, "bob", "promoted"));
        assert!(user_of(app, "bob").is_admin);
        let demote = act_through_proxy(app, "bob", "demote").await;
        assert_redirect(&demote, &location(app, "bob", "demoted"));
        assert!(!user_of(app, "bob").is_admin);
        let disable = act_through_proxy(app, "carol", "disable").await;
        assert_redirect(&disable, &location(app, "carol", "disabled"));
        assert!(user_of(app, "carol").is_disabled());
        let enable = act_through_proxy(app, "carol", "enable").await;
        assert_redirect(&enable, &location(app, "carol", "enabled"));
        assert!(!user_of(app, "carol").is_disabled());
        let logged = [
            r#"admin_granted admin="alice" user="bob""#,
            r#"admin_revoked admin="alice" user="bob""#,
            r#"user_disabled admin="alice" user="carol" sessions_ended=0"#,
            r#"user_enabled admin="alice" user="carol""#,
        ];
        for event in logged {
            assert_audited(app, &audit_line(event, PROXY));
        }
    }

    #[tokio::test]
    async fn a_user_who_is_not_admin_gets_403_on_every_route() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("bob");
        for action in ACTIONS {
            let uri = action_path(&app, "bob", action);
            let reply = post_as(&app, &cookie, &uri, &confirmed("")).await;
            assert_forbidden_page(&reply);
            assert_audited(&app, &not_admin_line("POST", &uri, PEER));
        }
        let bob = user_of(&app, "bob");
        assert!(!bob.is_admin);
        assert!(!bob.is_disabled());
        assert!(user_of(&app, "alice").is_admin);
    }

    #[tokio::test]
    async fn signed_out_requests_go_to_login_on_every_route() {
        let app = app_with_alice_and(&["bob"]);
        for action in ACTIONS {
            let uri = action_path(&app, "bob", action);
            let reply = app.send(post_request(&uri), &confirmed("")).await;
            assert_redirect(&reply, "/login");
        }
        assert!(!user_of(&app, "bob").is_admin);
    }

    #[tokio::test]
    async fn a_cross_site_post_is_refused_and_changes_nothing() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let before = scenario.state();
            for site in [None, Some("cross-site"), Some("same-site")] {
                let builder = match site {
                    Some(site) => bare_post_request(&scenario.uri()).header("sec-fetch-site", site),
                    None => bare_post_request(&scenario.uri()),
                };
                let builder = with_cookie(builder, &scenario.cookie);
                let reply = scenario.app.send(builder, &confirmed("")).await;
                assert_eq!(reply.status, StatusCode::FORBIDDEN, "{action} {site:?}");
            }
            assert_eq!(scenario.state(), before, "{action}");
        }
    }

    #[tokio::test]
    async fn an_unknown_target_is_a_404_on_every_route() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        assert_routes_are_mounted(&app, &cookie).await;
        for action in ACTIONS {
            for id in UNKNOWN_IDS {
                let uri = format!("{USERS_PATH}/{id}/{action}");
                let reply = post_as(&app, &cookie, &uri, &confirmed("")).await;
                assert_eq!(reply.status, StatusCode::NOT_FOUND, "{action} {id}");
            }
        }
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn an_admin_cannot_promote_disable_or_enable_self() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        assert_routes_are_mounted(&app, &cookie).await;
        for action in ["promote", "disable", "enable"] {
            let uri = action_path(&app, "alice", action);
            let reply = post_as(&app, &cookie, &uri, &confirmed("")).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{action}");
        }
        let alice = user_of(&app, "alice");
        assert!(alice.is_admin);
        assert!(!alice.is_disabled());
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn every_action_redirects_to_the_target_with_its_status_and_logs_one_line() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let before = scenario.state();
            let reply = scenario.submit(&confirmed("")).await;
            assert_redirect(&reply, &scenario.location());
            assert_ne!(scenario.state(), before, "{action}");
            assert_audit(&scenario.app, &[scenario.success_line().as_str()]);
            let page = get_as(&scenario.app, &scenario.cookie, &scenario.location()).await;
            assert_eq!(page.status, StatusCode::OK, "{action}");
            let status = format!(r#"<p role="status">{}</p>"#, scenario.case.status);
            assert!(page.body.contains(&status), "{action}");
        }
    }

    #[tokio::test]
    async fn a_repeated_action_is_a_303_and_logs_nothing() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let first = scenario.submit(&confirmed("")).await;
            assert_redirect(&first, &scenario.location());
            let logged = scenario.app.audit_lines();
            let state = scenario.state();
            let again = scenario.submit(&confirmed("")).await;
            assert_redirect(&again, &scenario.location());
            assert_eq!(scenario.app.audit_lines(), logged, "{action}");
            assert_eq!(scenario.state(), state, "{action}");
        }
    }

    #[tokio::test]
    async fn a_wrong_admin_password_is_a_400_in_the_section_then_a_429_shared_with_login() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let app = &scenario.app;
            let before = scenario.state();
            let wrong = scenario.submit(&mistaken("")).await;
            assert_eq!(wrong.status, StatusCode::BAD_REQUEST, "{action}");
            assert_account_response(&wrong);
            assert_section_alert(&wrong, scenario.case.heading, WRONG_ADMIN_PASSWORD.zh);
            assert!(!wrong.body.contains(WRONG_PASSWORD));
            let failed = audit_line(
                &format!(
                    r#"admin_reauth_failed admin="alice" action={action} user="{}""#,
                    scenario.case.target
                ),
                PEER,
            );
            assert_audit(app, &[failed.as_str()]);
            let retry = scenario.submit(&confirmed("")).await;
            assert_throttled(&retry, "1");
            assert_section_alert(&retry, scenario.case.heading, WAIT_ONE_SECOND);
            let throttled = audit_line(
                &format!(
                    r#"admin_reauth_throttled admin="alice" action={action} user="{}" retry_after=1"#,
                    scenario.case.target
                ),
                PEER,
            );
            assert_eq!(app.audit_lines().last(), Some(&throttled), "{action}");
            let login = login_as(app, "alice", VALID_PASSWORD).await;
            assert_throttled(&login, "1");
            assert_eq!(scenario.state(), before, "{action}");
        }
    }

    #[tokio::test]
    async fn the_right_password_after_the_wait_runs_the_action() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            scenario.submit(&mistaken("")).await;
            scenario.app.advance(Duration::from_secs(1));
            let reply = scenario.submit(&confirmed("")).await;
            assert_redirect(&reply, &scenario.location());
        }
    }

    #[tokio::test]
    async fn a_missing_admin_password_counts_as_wrong() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let before = scenario.state();
            let reply = scenario.submit("").await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{action}");
            assert_section_alert(&reply, scenario.case.heading, WRONG_ADMIN_PASSWORD.zh);
            assert_eq!(scenario.state(), before, "{action}");
        }
    }

    #[tokio::test]
    async fn promote_makes_the_target_an_admin_who_then_sees_the_users_link() {
        let app = app_with_alice_and(&["bob"]);
        let alice = app.session_cookie_for("alice");
        let bob = app.session_cookie_for("bob");
        let link = r#"<a href="/account/users""#;
        assert!(!get_as(&app, &bob, "/account").await.body.contains(link));
        let before = get_as(&app, &bob, USERS_PATH).await;
        assert_eq!(before.status, StatusCode::FORBIDDEN);
        let uri = action_path(&app, "bob", "promote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_redirect(&reply, &location(&app, "bob", "promoted"));
        assert!(get_as(&app, &bob, "/account").await.body.contains(link));
        let after = get_as(&app, &bob, USERS_PATH).await;
        assert_eq!(after.status, StatusCode::OK);
        assert!(user_of(&app, "bob").is_admin);
        let granted = audit_line(r#"admin_granted admin="alice" user="bob""#, PEER);
        assert_audited(&app, &granted);
    }

    #[tokio::test]
    async fn demote_of_another_admin_takes_the_role_and_keeps_the_session() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let alice = app.session_cookie_for("alice");
        let carol = app.session_cookie_for("carol");
        let before = get_as(&app, &carol, USERS_PATH).await;
        assert_eq!(before.status, StatusCode::OK);
        let uri = action_path(&app, "carol", "demote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_redirect(&reply, &location(&app, "carol", "demoted"));
        let after = get_as(&app, &carol, USERS_PATH).await;
        assert_eq!(after.status, StatusCode::FORBIDDEN);
        assert!(is_signed_in(&app, &carol).await);
        assert!(!user_of(&app, "carol").is_admin);
        assert!(user_of(&app, "alice").is_admin);
        let revoked = audit_line(r#"admin_revoked admin="alice" user="carol""#, PEER);
        assert_audited(&app, &revoked);
    }

    #[tokio::test]
    async fn self_demote_with_another_admin_returns_to_the_home_page_without_the_role() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "alice", "demote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_redirect(&reply, "/");
        let after = get_as(&app, &alice, USERS_PATH).await;
        assert_eq!(after.status, StatusCode::FORBIDDEN);
        assert!(is_signed_in(&app, &alice).await);
        assert!(user_of(&app, "carol").is_admin);
        let revoked = audit_line(r#"admin_revoked admin="alice" user="alice""#, PEER);
        assert_audited(&app, &revoked);
    }

    #[tokio::test]
    async fn the_last_admin_cannot_be_demoted() {
        let app = app_with_alice_and(&["bob"]);
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "alice", "demote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "取消 admin 身分", LAST_ADMIN);
        assert!(!reply.body.contains(&form_action(&app, "alice", "demote")));
        assert!(user_of(&app, "alice").is_admin);
        let refused = refusal_line("demote", "alice", "last_admin");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn a_refusal_is_answered_before_the_password_is_asked() {
        let app = app_with_alice_and(&["bob"]);
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "alice", "demote");
        let reply = post_as(&app, &alice, &uri, "").await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_section_alert(&reply, "取消 admin 身分", LAST_ADMIN);
        let refused = refusal_line("demote", "alice", "last_admin");
        assert_audit(&app, &[refused.as_str()]);
        let promote = action_path(&app, "bob", "promote");
        let next = post_as(&app, &alice, &promote, &confirmed("")).await;
        assert_redirect(&next, &location(&app, "bob", "promoted"));
    }

    #[tokio::test]
    async fn an_admin_cannot_demote_self_when_no_other_admin_has_a_password() {
        let app = app_with_alice_and(&[]);
        add_admin_without_password(&app, "carol");
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "alice", "demote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "取消 admin 身分", NO_ADMIN_CAN_SIGN_IN);
        assert!(user_of(&app, "alice").is_admin);
        let refused = refusal_line("demote", "alice", "no_admin_can_sign_in");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn an_admin_with_a_temp_password_counts_as_able_to_sign_in() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        app.require_password_change("carol");
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "alice", "demote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_redirect(&reply, "/");
        assert!(!user_of(&app, "alice").is_admin);
    }

    #[tokio::test]
    async fn disable_signs_the_target_out_everywhere_keeps_the_data_and_refuses_login() {
        let app = app_with_alice_and(&["bob", "carol"]);
        let alice = app.session_cookie_for("alice");
        let carol = app.session_cookie_for("carol");
        let first = app.session_cookie_for("bob");
        let second = app.session_cookie_for("bob");
        let hash = app.password_hash_of("bob");
        let uri = action_path(&app, "bob", "disable");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_redirect(&reply, &location(&app, "bob", "disabled"));
        let disabled = audit_line(
            r#"user_disabled admin="alice" user="bob" sessions_ended=2"#,
            PEER,
        );
        assert_audit(&app, &[disabled.as_str()]);
        assert!(is_signed_out(&app, &first).await);
        assert!(is_signed_out(&app, &second).await);
        assert!(is_signed_in(&app, &carol).await);
        assert!(is_signed_in(&app, &alice).await);
        assert_eq!(app.user_count(), 3);
        assert!(user_of(&app, "bob").disabled_at.is_some());
        assert_eq!(app.password_hash_of("bob"), hash);
        let login = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_eq!(login.status, StatusCode::UNAUTHORIZED);
        assert!(login.body.contains(LOGIN_FAILED));
        assert!(login.set_cookie().is_none());
    }

    #[tokio::test]
    async fn an_admin_cannot_be_disabled() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let alice = app.session_cookie_for("alice");
        let carol = app.session_cookie_for("carol");
        let uri = action_path(&app, "carol", "disable");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "停用使用者", CAROL_IS_ADMIN);
        assert!(!reply.body.contains(&form_action(&app, "carol", "disable")));
        assert!(!user_of(&app, "carol").is_disabled());
        assert!(is_signed_in(&app, &carol).await);
        let refused = refusal_line("disable", "carol", "target_is_admin");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn a_disabled_user_cannot_be_promoted() {
        let app = app_with_alice_and(&["bob"]);
        disable_in_database(&app, "bob");
        let alice = app.session_cookie_for("alice");
        let uri = action_path(&app, "bob", "promote");
        let reply = post_as(&app, &alice, &uri, &confirmed("")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "設為 admin", BOB_IS_DISABLED);
        assert!(!reply.body.contains(&form_action(&app, "bob", "promote")));
        let bob = user_of(&app, "bob");
        assert!(!bob.is_admin);
        assert!(bob.is_disabled());
        let refused = refusal_line("promote", "bob", "target_disabled");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn enable_lets_the_user_sign_in_again_but_not_with_old_sessions() {
        let app = app_with_alice_and(&["bob"]);
        let alice = app.session_cookie_for("alice");
        let old = app.session_cookie_for("bob");
        let disable = action_path(&app, "bob", "disable");
        post_as(&app, &alice, &disable, &confirmed("")).await;
        let enable = action_path(&app, "bob", "enable");
        let reply = post_as(&app, &alice, &enable, &confirmed("")).await;
        assert_redirect(&reply, &location(&app, "bob", "enabled"));
        assert!(!user_of(&app, "bob").is_disabled());
        let enabled = audit_line(r#"user_enabled admin="alice" user="bob""#, PEER);
        assert_eq!(app.audit_lines().last(), Some(&enabled));
        assert!(is_signed_out(&app, &old).await);
        let login = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_redirect(&login, "/");
    }

    #[tokio::test]
    async fn an_actor_who_loses_the_role_while_the_password_is_checked_changes_nothing() {
        for action in ACTIONS {
            for lose in LOSSES {
                let scenario = Scenario::new(action);
                let before = scenario.state();
                let request = scenario.stalled_request();
                let reply = changed_during_reauth(&scenario.app, request, &confirmed(""), || {
                    lose(&scenario.app)
                })
                .await;
                assert_forbidden_page(&reply);
                assert_eq!(scenario.state(), before, "{action}");
                let denied = not_admin_line("POST", &scenario.uri(), PEER);
                assert_audited(&scenario.app, &denied);
                assert!(
                    !scenario
                        .app
                        .audit_lines()
                        .contains(&scenario.success_line())
                );
            }
        }
    }

    #[tokio::test]
    async fn a_demote_that_loses_the_race_for_the_last_admin_keeps_its_form_and_shows_the_alert() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let alice = app.session_cookie_for("alice");
        let request = with_cookie(post_request(&action_path(&app, "alice", "demote")), &alice);
        let reply =
            changed_during_reauth(&app, request, &confirmed(""), || app.make_ordinary("carol"))
                .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "取消 admin 身分", LAST_ADMIN);
        assert!(reply.body.contains(&form_action(&app, "alice", "demote")));
        assert!(user_of(&app, "alice").is_admin);
        let refused = refusal_line("demote", "alice", "last_admin");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn a_demote_that_loses_the_race_for_the_last_admin_who_can_sign_in_shows_the_alert() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let alice = app.session_cookie_for("alice");
        let request = with_cookie(post_request(&action_path(&app, "alice", "demote")), &alice);
        let reply = changed_during_reauth(&app, request, &confirmed(""), || {
            app.set_user_flag("carol", "password_hash = NULL")
        })
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_section_alert(&reply, "取消 admin 身分", NO_ADMIN_CAN_SIGN_IN);
        assert!(reply.body.contains(&form_action(&app, "alice", "demote")));
        assert!(user_of(&app, "alice").is_admin);
        let refused = refusal_line("demote", "alice", "no_admin_can_sign_in");
        assert_audit(&app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn a_promote_of_a_user_disabled_meanwhile_is_a_400_that_keeps_its_form() {
        let scenario = Scenario::new("promote");
        let request = scenario.stalled_request();
        let reply = changed_during_reauth(&scenario.app, request, &confirmed(""), || {
            disable_in_database(&scenario.app, "bob")
        })
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_section_alert(&reply, "設為 admin", BOB_IS_DISABLED);
        assert!(
            reply
                .body
                .contains(&form_action(&scenario.app, "bob", "promote"))
        );
        assert!(!user_of(&scenario.app, "bob").is_admin);
        let refused = scenario.refusal_line("target_disabled");
        assert_audit(&scenario.app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn a_disable_of_a_user_promoted_meanwhile_is_a_400_that_keeps_its_form() {
        let scenario = Scenario::new("disable");
        let request = scenario.stalled_request();
        let reply = changed_during_reauth(&scenario.app, request, &confirmed(""), || {
            scenario.app.make_admin("bob")
        })
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_section_alert(&reply, "停用使用者", BOB_IS_ADMIN);
        assert!(
            reply
                .body
                .contains(&form_action(&scenario.app, "bob", "disable"))
        );
        assert!(!user_of(&scenario.app, "bob").is_disabled());
        let refused = scenario.refusal_line("target_is_admin");
        assert_audit(&scenario.app, &[refused.as_str()]);
    }

    #[tokio::test]
    async fn an_action_done_by_another_admin_meanwhile_is_a_303_and_logs_nothing() {
        for action in ACTIONS {
            let scenario = Scenario::new(action);
            let request = scenario.stalled_request();
            let reply = changed_during_reauth(&scenario.app, request, &confirmed(""), || {
                done_elsewhere(&scenario.app, action)
            })
            .await;
            assert_redirect(&reply, &scenario.location());
            assert_audit(&scenario.app, &[]);
        }
    }

    #[tokio::test]
    async fn forward_auth_runs_all_four_actions_without_a_password() {
        let app = forward_auth_app().await;
        assert_four_actions_work_through_the_proxy(&app).await;
    }

    #[tokio::test]
    async fn forward_auth_admin_with_a_pending_forced_change_runs_all_four_actions() {
        let app = forward_auth_app().await;
        app.require_password_change("alice");
        assert_four_actions_work_through_the_proxy(&app).await;
    }

    #[tokio::test]
    async fn forward_auth_disable_locks_the_user_out_at_the_gate_until_enable() {
        let app = forward_auth_app().await;
        let reply = act_through_proxy(&app, "carol", "disable").await;
        assert_redirect(&reply, &location(&app, "carol", "disabled"));
        let page = forward_auth_get(&app, &location(&app, "carol", "disabled"), "alice").await;
        assert!(page.body.contains(r#"<p role="status">已停用 carol。</p>"#));
        let locked_out = forward_auth_get(&app, "/", "carol").await;
        assert_eq!(locked_out.status, StatusCode::FORBIDDEN);
        assert!(locked_out.body.contains("帳號已停用"));
        act_through_proxy(&app, "carol", "enable").await;
        let back = forward_auth_get(&app, "/", "carol").await;
        assert_eq!(back.status, StatusCode::OK);
    }

    #[tokio::test]
    async fn forward_auth_self_demote_with_another_admin_who_has_no_password_returns_home() {
        let app = forward_auth_app().await;
        app.make_admin("carol");
        let reply = act_through_proxy(&app, "alice", "demote").await;
        assert_redirect(&reply, "/");
        assert!(!user_of(&app, "alice").is_admin);
        let revoked = audit_line(r#"admin_revoked admin="alice" user="alice""#, PROXY);
        assert_audited(&app, &revoked);
        let after = forward_auth_get(&app, USERS_PATH, "alice").await;
        assert_eq!(after.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn forward_auth_last_admin_cannot_be_demoted() {
        let app = forward_auth_app().await;
        let reply = act_through_proxy(&app, "alice", "demote").await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_account_response(&reply);
        assert_section_alert(&reply, "取消 admin 身分", LAST_ADMIN);
        assert!(!reply.body.contains("admin_password"));
        assert!(user_of(&app, "alice").is_admin);
        let refused = audit_line(
            r#"admin_action_refused admin="alice" action=demote user="alice" reason=last_admin"#,
            PROXY,
        );
        assert_audited(&app, &refused);
    }

    #[tokio::test]
    async fn forward_auth_user_who_is_not_admin_gets_403_on_every_route() {
        let app = forward_auth_app().await;
        for action in ACTIONS {
            let uri = action_path(&app, "bob", action);
            let reply = forward_auth_post(&app, "bob", &uri).await;
            assert_forbidden_page(&reply);
            assert_audited(&app, &not_admin_line("POST", &uri, PROXY));
        }
        assert!(!user_of(&app, "bob").is_admin);
        assert!(!user_of(&app, "bob").is_disabled());
    }
}
