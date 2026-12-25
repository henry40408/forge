use crate::account::account_response;
use crate::admin_page::WRONG_ADMIN_PASSWORD;
use crate::audit::{AuditAction, Event};
use crate::authz::{Reauth, RequireAdmin};
use crate::routes::{
    Auth, FormFields, Outcome, ServerError, authenticate, field, retry_seconds, wait_message,
};
use crate::throttle::{Room, throttle_key};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, Response};
use std::net::SocketAddr;
use std::time::Duration;

pub struct ReauthRequest<'a> {
    pub admin: &'a RequireAdmin,
    pub action: AuditAction,
    pub target: Option<&'a str>,
    pub fields: &'a FormFields,
    pub peer: SocketAddr,
}

pub(crate) struct Rejection {
    pub status: StatusCode,
    pub alert: String,
    retry_after: Option<u64>,
}

impl Rejection {
    pub(crate) fn respond(&self, page: Html<String>) -> Response {
        let mut response = account_response(self.status, page);
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

pub(crate) enum Confirmation {
    Confirmed,
    Rejected(Rejection),
}

pub(crate) async fn confirm(
    auth: &Auth,
    request: &ReauthRequest<'_>,
) -> Result<Confirmation, ServerError> {
    if request.admin.reauth == Reauth::Proxy {
        return Ok(Confirmation::Confirmed);
    }
    let key = throttle_key(&request.admin.user.username);
    if let Err(wait) = auth.login_throttle.claim(key, Room::Reserved, auth.now()) {
        return Ok(Confirmation::Rejected(throttled(auth, request, wait)));
    }
    let password = field(request.fields, "admin_password").to_owned();
    let user = Some(request.admin.user.clone());
    if let Outcome::Succeeded(_) = authenticate(auth, user, password).await? {
        auth.login_throttle.forgive(key);
        return Ok(Confirmation::Confirmed);
    }
    Ok(Confirmation::Rejected(wrong_password(auth, request)))
}

fn throttled(auth: &Auth, request: &ReauthRequest<'_>, wait: Duration) -> Rejection {
    let seconds = retry_seconds(wait);
    auth.audit().record(Event::AdminReauthThrottled {
        admin: request.admin.user.username.clone(),
        action: request.action,
        user: request.target.map(str::to_owned),
        retry_after: seconds,
        peer: request.peer.ip(),
    });
    Rejection {
        status: StatusCode::TOO_MANY_REQUESTS,
        alert: wait_message(seconds, request.admin.lang),
        retry_after: Some(seconds),
    }
}

fn wrong_password(auth: &Auth, request: &ReauthRequest<'_>) -> Rejection {
    auth.audit().record(Event::AdminReauthFailed {
        admin: request.admin.user.username.clone(),
        action: request.action,
        user: request.target.map(str::to_owned),
        peer: request.peer.ip(),
    });
    Rejection {
        status: StatusCode::BAD_REQUEST,
        alert: WRONG_ADMIN_PASSWORD.get(request.admin.lang).to_owned(),
        retry_after: None,
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::tests::{
        TestApp, VALID_PASSWORD, app_with_alice, assert_audit, assert_throttled,
        from_trusted_proxy, login_as, post_request, with_cookie, with_remote_user,
    };
    use axum::http::StatusCode;
    use axum::http::header::CACHE_CONTROL;

    const PROBE: &str = "/admin-probe/reauth";

    fn password_body(password: &str) -> String {
        format!("admin_password={password}")
    }

    #[tokio::test]
    async fn the_right_password_confirms_without_a_log_line() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let request = with_cookie(post_request(PROBE), &cookie);
        let reply = app.send(request, &password_body(VALID_PASSWORD)).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, "confirmed");
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn the_right_password_leaves_no_wait_on_the_next_confirmation() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        for _ in 0..2 {
            let request = with_cookie(post_request(PROBE), &cookie);
            let reply = app.send(request, &password_body(VALID_PASSWORD)).await;
            assert_eq!(reply.status, StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_400_with_the_alert_and_a_log_line() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let request = with_cookie(post_request(PROBE), &cookie);
        let reply = app.send(request, &password_body("wrong-password")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_eq!(reply.body, "你的密碼錯誤");
        assert_eq!(reply.header(CACHE_CONTROL), Some("no-store"));
        assert_audit(
            &app,
            &[
                r#"auth event=admin_reauth_failed admin="alice" action=promote user="bob" peer=192.0.2.7"#,
            ],
        );
    }

    #[tokio::test]
    async fn a_missing_password_counts_as_wrong() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let reply = app
            .send(with_cookie(post_request(PROBE), &cookie), "")
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn after_a_wrong_password_the_next_confirmation_waits() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let wrong = with_cookie(post_request(PROBE), &cookie);
        app.send(wrong, &password_body("wrong-password")).await;
        let retry = with_cookie(post_request(PROBE), &cookie);
        let reply = app.send(retry, &password_body(VALID_PASSWORD)).await;
        assert_throttled(&reply, "1");
        assert_eq!(reply.body, "嘗試次數過多，請在 1 秒後再試");
        assert!(app.audit_lines().last().unwrap().ends_with(
            r#"auth event=admin_reauth_throttled admin="alice" action=promote user="bob" retry_after=1 peer=192.0.2.7"#
        ));
    }

    #[tokio::test]
    async fn the_wait_is_shared_with_the_login_of_the_same_user() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let wrong = with_cookie(post_request(PROBE), &cookie);
        app.send(wrong, &password_body("wrong-password")).await;
        let login = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_eq!(login.status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn a_failed_login_delays_the_confirmation_of_the_same_user() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        login_as(&app, "alice", "wrong-password").await;
        let request = with_cookie(post_request(PROBE), &cookie);
        let reply = app.send(request, &password_body(VALID_PASSWORD)).await;
        assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn a_forward_auth_admin_is_confirmed_without_a_password() {
        let app = TestApp::forward_auth();
        let request = with_remote_user(from_trusted_proxy(post_request(PROBE)), "alice");
        let reply = app.send(request, "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, "confirmed");
        assert_audit(
            &app,
            &[r#"auth event=forward_auth_user_created user="alice" peer=10.0.0.1"#],
        );
    }

    #[tokio::test]
    async fn a_user_who_is_not_admin_is_refused_before_the_password_is_read() {
        let app = app_with_alice();
        app.add_user_with_password("bob", VALID_PASSWORD);
        let cookie = app.session_cookie_for("bob");
        let request = with_cookie(post_request(PROBE), &cookie);
        let reply = app.send(request, &password_body(VALID_PASSWORD)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }
}
