use crate::account::account_response;
use crate::admin_page::{
    Done, NAME_REQUIRED, NAME_TAKEN, NewUserView, PageContext, SectionAlert, TempKind,
    TempPasswordView, UserView, UsersView, Verdicts, new_user_page, temp_password_page, user_page,
    users_page,
};
use crate::audit::{AuditAction, Event};
use crate::authz::{self, AdminAction, Reauth, RequireAdmin, TargetContext, Verdict};
use crate::reauth::{Confirmation, ReauthRequest, confirm};
use crate::routes::{
    Auth, FormFields, ServerError, field, hash_password, not_found, now, same_origin_post,
};
use crate::temp_password;
use crate::throttle::throttle_key;
use crate::users::{self, AdminWrite, NewTempUser, OtherAdmins, TempPassword, User};
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Form, Router};
use rusqlite::Connection;
use std::net::SocketAddr;
use ui::Text;

pub(crate) struct Stop(Response);

impl IntoResponse for Stop {
    fn into_response(self) -> Response {
        self.0
    }
}

impl From<Response> for Stop {
    fn from(response: Response) -> Self {
        Self(response)
    }
}

impl From<ServerError> for Stop {
    fn from(error: ServerError) -> Self {
        Self(error.into_response())
    }
}

impl From<rusqlite::Error> for Stop {
    fn from(error: rusqlite::Error) -> Self {
        ServerError::from(error).into()
    }
}

pub(crate) struct AdminPost {
    pub auth: Auth,
    pub admin: RequireAdmin,
    pub peer: SocketAddr,
    pub parts: Parts,
    pub fields: FormFields,
}

impl FromRequest<Auth> for AdminPost {
    type Rejection = Response;

    async fn from_request(request: Request, auth: &Auth) -> Result<Self, Self::Rejection> {
        let (mut parts, body) = request.into_parts();
        let admin = RequireAdmin::from_request_parts(&mut parts, auth).await?;
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(&mut parts, auth)
            .await
            .map_err(IntoResponse::into_response)?;
        let request = Request::from_parts(parts.clone(), body);
        let Form(fields) = Form::<FormFields>::from_request(request, auth)
            .await
            .map_err(IntoResponse::into_response)?;
        Ok(Self {
            auth: auth.clone(),
            admin,
            peer,
            parts,
            fields,
        })
    }
}

impl AdminPost {
    pub(crate) fn write_for(&self, target: &User) -> AdminWrite {
        AdminWrite {
            actor: self.admin.user.id,
            target: target.id,
            forward_auth: self.auth.forward_auth_enabled(),
        }
    }

    pub(crate) fn lost_admin(&self, conn: &Connection) -> rusqlite::Result<Option<Response>> {
        let Some(actor) = users::find_by_id(conn, self.admin.user.id)? else {
            return Ok(Some(not_found()));
        };
        if authz::can_act(&actor, self.admin.reauth) {
            return Ok(None);
        }
        let can_log_out = self.admin.viewer().can_log_out;
        let viewer = authz::viewer_of(&actor, can_log_out, self.admin.lang);
        Ok(Some(authz::not_admin_response(
            &self.auth,
            &self.parts,
            self.peer,
            viewer,
        )))
    }

    pub(crate) async fn confirm_target(
        &self,
        action: AdminAction,
        target: &Target,
    ) -> Result<(), Stop> {
        let request = ReauthRequest {
            admin: &self.admin,
            action: action.into(),
            target: Some(&target.user.username),
            fields: &self.fields,
            peer: self.peer,
        };
        let Confirmation::Rejected(rejection) = confirm(&self.auth, &request).await? else {
            return Ok(());
        };
        let alert = SectionAlert {
            action,
            message: &rejection.alert,
        };
        let view = UserView {
            alert: Some(alert),
            ..user_view(&self.auth, &self.admin, target)
        };
        Err(rejection.respond(user_page(&view)).into())
    }

    async fn confirm_create(&self, name: &str) -> Result<(), Stop> {
        let request = ReauthRequest {
            admin: &self.admin,
            action: AuditAction::Create,
            target: None,
            fields: &self.fields,
            peer: self.peer,
        };
        let Confirmation::Rejected(rejection) = confirm(&self.auth, &request).await? else {
            return Ok(());
        };
        let page = new_user_page(&NewUserView {
            page: page_context(&self.auth, &self.admin),
            name,
            alert: Some(&rejection.alert),
        });
        Err(rejection.respond(page).into())
    }
}

pub(crate) struct Target {
    pub user: User,
    others: OtherAdmins,
}

impl Target {
    pub(crate) fn context<'a>(&'a self, admin: &'a RequireAdmin) -> TargetContext<'a> {
        TargetContext {
            admin: &admin.user,
            target: &self.user,
            other_admins: self.others,
            reauth: admin.reauth,
        }
    }

    pub(crate) fn verdicts(&self, admin: &RequireAdmin) -> Verdicts {
        Verdicts::of(&self.context(admin))
    }
}

pub(crate) fn find_target(conn: &Connection, id: i64) -> rusqlite::Result<Option<Target>> {
    let Some(user) = users::find_by_id(conn, id)? else {
        return Ok(None);
    };
    let others = users::other_admins(conn, id)?;
    Ok(Some(Target { user, others }))
}

pub(crate) fn requested_target(auth: &Auth, id: &str) -> Result<Target, Stop> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(not_found().into());
    };
    let found = find_target(&auth.lock_db(), id)?;
    found.ok_or_else(|| not_found().into())
}

pub(crate) fn page_context(auth: &Auth, admin: &RequireAdmin) -> PageContext {
    PageContext {
        shell: auth.page,
        viewer: admin.viewer(),
        reauth: admin.reauth,
    }
}

pub(crate) fn user_view<'a>(
    auth: &Auth,
    admin: &'a RequireAdmin,
    target: &'a Target,
) -> UserView<'a> {
    UserView {
        page: page_context(auth, admin),
        admin: &admin.user,
        target: &target.user,
        verdicts: target.verdicts(admin),
        status: None,
        alert: None,
        now: now(),
    }
}

fn done_in(query: Option<&str>) -> Option<Done> {
    query?
        .split('&')
        .find_map(|pair| pair.strip_prefix("done="))
        .and_then(Done::from_name)
}

async fn list(admin: RequireAdmin, State(auth): State<Auth>) -> Result<Response, ServerError> {
    let listed = users::list(&auth.lock_db())?;
    let view = UsersView {
        page: page_context(&auth, &admin),
        users: &listed,
        admin_id: admin.user.id,
        now: now(),
    };
    Ok(account_response(StatusCode::OK, users_page(&view)))
}

async fn new_user(admin: RequireAdmin, State(auth): State<Auth>) -> Response {
    let view = NewUserView {
        page: page_context(&auth, &admin),
        name: "",
        alert: None,
    };
    account_response(StatusCode::OK, new_user_page(&view))
}

async fn show_user(
    admin: RequireAdmin,
    State(auth): State<Auth>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Response, Stop> {
    let target = requested_target(&auth, &id)?;
    let view = UserView {
        status: done_in(uri.query()),
        ..user_view(&auth, &admin, &target)
    };
    Ok(account_response(StatusCode::OK, user_page(&view)))
}

fn new_user_response(post: &AdminPost, name: &str, alert: &str) -> Response {
    let view = NewUserView {
        page: page_context(&post.auth, &post.admin),
        name,
        alert: Some(alert),
    };
    account_response(StatusCode::BAD_REQUEST, new_user_page(&view))
}

fn name_problem(auth: &Auth, name: &str) -> rusqlite::Result<Option<Text>> {
    if name.is_empty() {
        return Ok(Some(NAME_REQUIRED));
    }
    let conn = auth.lock_db();
    let taken = users::find_by_username(&conn, name)?.is_some()
        || users::name_has_case_variant(&conn, name)?;
    Ok(taken.then_some(NAME_TAKEN))
}

async fn issue_temp(auth: &Auth, username: &str) -> Result<(String, TempPassword), ServerError> {
    let plain = temp_password::generate(username);
    let hash = hash_password(auth, plain.clone()).await?;
    let expires_at = temp_password::expires_at(now());
    Ok((plain, TempPassword { hash, expires_at }))
}

fn insert_user(post: &AdminPost, name: &str, temp: TempPassword) -> Result<(), Stop> {
    let new = NewTempUser {
        actor: post.admin.user.id,
        username: name,
        temp,
    };
    let conn = post.auth.lock_db();
    if users::create_with_temp_password(&conn, &new)? {
        return Ok(());
    }
    Err(create_failed(post, &conn, name)?.into())
}

fn create_failed(post: &AdminPost, conn: &Connection, name: &str) -> rusqlite::Result<Response> {
    if let Some(forbidden) = post.lost_admin(conn)? {
        return Ok(forbidden);
    }
    Ok(new_user_response(
        post,
        name,
        NAME_TAKEN.get(post.admin.lang),
    ))
}

async fn create(post: AdminPost) -> Result<Response, Stop> {
    let name = field(&post.fields, "username").trim().to_owned();
    if let Some(problem) = name_problem(&post.auth, &name)? {
        let alert = problem.get(post.admin.lang);
        return Ok(new_user_response(&post, &name, alert));
    }
    post.confirm_create(&name).await?;
    let (plain, temp) = issue_temp(&post.auth, &name).await?;
    let expires_at = temp.expires_at;
    insert_user(&post, &name, temp)?;
    post.auth.audit().record(Event::UserCreated {
        admin: post.admin.user.username.clone(),
        user: name.clone(),
        peer: post.peer.ip(),
    });
    let view = TempPasswordView {
        page: page_context(&post.auth, &post.admin),
        kind: TempKind::Created,
        name: &name,
        temp: &plain,
        expires_at,
    };
    Ok(account_response(StatusCode::OK, temp_password_page(&view)))
}

fn require_resettable(post: &AdminPost, target: &Target) -> Result<(), Stop> {
    let verdict = authz::verdict(AdminAction::Reset, &target.context(&post.admin));
    if verdict != Verdict::Allowed {
        return Err(not_found().into());
    }
    Ok(())
}

fn store_temp(post: &AdminPost, target: &Target, temp: &TempPassword) -> Result<usize, Stop> {
    let conn = post.auth.lock_db();
    let write = post.write_for(&target.user);
    let Some(ended) = users::issue_temp_password(&conn, &write, temp)? else {
        return Err(post.lost_admin(&conn)?.unwrap_or_else(not_found).into());
    };
    Ok(ended)
}

async fn reset(Path(id): Path<String>, post: AdminPost) -> Result<Response, Stop> {
    let target = requested_target(&post.auth, &id)?;
    require_resettable(&post, &target)?;
    post.confirm_target(AdminAction::Reset, &target).await?;
    let name = &target.user.username;
    let (plain, temp) = issue_temp(&post.auth, name).await?;
    let ended = store_temp(&post, &target, &temp)?;
    post.auth.login_throttle.forgive(throttle_key(name));
    post.auth.audit().record(Event::TempPasswordIssued {
        admin: post.admin.user.username.clone(),
        user: name.clone(),
        sessions_ended: ended,
        peer: post.peer.ip(),
    });
    let kind = if target.user.has_password() {
        TempKind::Reset
    } else {
        TempKind::ResetPasswordless
    };
    let view = TempPasswordView {
        page: page_context(&post.auth, &post.admin),
        kind,
        name,
        temp: &plain,
        expires_at: temp.expires_at,
    };
    Ok(account_response(StatusCode::OK, temp_password_page(&view)))
}

async fn absent() -> StatusCode {
    StatusCode::NOT_FOUND
}

pub(crate) fn router(reauth: Reauth) -> Router<Auth> {
    let router = Router::new().route("/account/users/{id}", get(show_user));
    if !authz::can_create_users(reauth) {
        return router.route("/account/users", get(list).fallback(absent));
    }
    router
        .route("/account/users", get(list).merge(same_origin_post(create)))
        .route("/account/users/new", get(new_user))
        .route("/account/users/{id}/password", same_origin_post(reset))
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::admin_page::{NAME_REQUIRED, NAME_TAKEN, USERS_PATH, WRONG_ADMIN_PASSWORD};
    use crate::routes::now;
    use crate::routes::tests::{
        Reply, TestApp, VALID_PASSWORD, app_with_alice, assert_account_response, assert_alert,
        assert_audit, assert_audit_has_no_secrets, assert_audited, assert_redirect,
        assert_throttled, bare_post_request, forward_auth_get, from_trusted_proxy, get_request,
        is_signed_in, is_signed_out, let_requests_run, login_as, post_request, with_cookie,
        with_remote_user,
    };
    use crate::users::{self, User};
    use axum::http::StatusCode;
    use axum::http::header::CACHE_CONTROL;
    use axum::http::request::Builder;
    use std::time::Duration;

    pub(crate) const WRONG_PASSWORD: &str = "wrong-password";
    pub(crate) const LOGIN_FAILED: &str = "使用者名稱或密碼錯誤";
    pub(crate) const WAIT_ONE_SECOND: &str = "嘗試次數過多，請在 1 秒後再試";
    pub(crate) const PEER: &str = "192.0.2.7";
    pub(crate) const PROXY: &str = "10.0.0.1";
    const TEMP_REJECTED: &str = "臨時密碼已失效，請 admin 重新產生。";
    const FORBIDDEN_TITLE: &str = "沒有權限";
    const ALICE_PASSWORD: &str =
        "password_hash = (SELECT password_hash FROM users WHERE username = 'alice')";
    const HOUR: i64 = 3_600;
    const DAY: i64 = 24 * HOUR;

    pub(crate) const LOSSES: [fn(&TestApp); 2] = [demote_alice, force_change_on_alice];

    fn demote_alice(app: &TestApp) {
        app.make_ordinary("alice");
    }

    fn force_change_on_alice(app: &TestApp) {
        app.require_password_change("alice");
    }

    pub(crate) fn app_with_alice_and(others: &[&str]) -> TestApp {
        let app = app_with_alice();
        for name in others {
            app.add_passwordless_user(name);
            app.set_user_flag(name, ALICE_PASSWORD);
        }
        assert!(user_of(&app, "alice").is_admin);
        app
    }

    pub(crate) fn user_of(app: &TestApp, name: &str) -> User {
        users::find_by_username(&app.state.lock_db(), name)
            .unwrap()
            .unwrap()
    }

    pub(crate) fn user_path(app: &TestApp, name: &str) -> String {
        format!("{USERS_PATH}/{}", app.user_id_of(name))
    }

    pub(crate) fn action_path(app: &TestApp, name: &str, action: &str) -> String {
        format!("{}/{action}", user_path(app, name))
    }

    pub(crate) fn form_action(app: &TestApp, name: &str, action: &str) -> String {
        format!(r#"action="{}""#, action_path(app, name, action))
    }

    pub(crate) fn request_to(method: &str, uri: &str) -> Builder {
        if method == "GET" {
            return get_request(uri);
        }
        post_request(uri)
    }

    pub(crate) fn with_admin_password(fields: &str, password: &str) -> String {
        if fields.is_empty() {
            return format!("admin_password={password}");
        }
        format!("{fields}&admin_password={password}")
    }

    pub(crate) fn confirmed(fields: &str) -> String {
        with_admin_password(fields, VALID_PASSWORD)
    }

    pub(crate) fn mistaken(fields: &str) -> String {
        with_admin_password(fields, WRONG_PASSWORD)
    }

    pub(crate) async fn post_as(app: &TestApp, cookie: &str, uri: &str, body: &str) -> Reply {
        app.send(with_cookie(post_request(uri), cookie), body).await
    }

    pub(crate) async fn get_as(app: &TestApp, cookie: &str, uri: &str) -> Reply {
        app.send(with_cookie(get_request(uri), cookie), "").await
    }

    pub(crate) async fn forward_auth_post(app: &TestApp, username: &str, uri: &str) -> Reply {
        let builder = with_remote_user(from_trusted_proxy(post_request(uri)), username);
        app.send(builder, "").await
    }

    pub(crate) fn disable_in_database(app: &TestApp, name: &str) {
        app.set_user_flag(name, &format!("disabled_at = {}", now()));
    }

    pub(crate) fn add_admin_without_password(app: &TestApp, name: &str) {
        app.add_passwordless_user(name);
        app.make_admin(name);
    }

    pub(crate) fn audit_line(event: &str, peer: &str) -> String {
        format!("auth event={event} peer={peer}")
    }

    pub(crate) fn not_admin_line(method: &str, path: &str, peer: &str) -> String {
        audit_line(
            &format!(r#"access_denied reason=not_admin method="{method}" path="{path}""#),
            peer,
        )
    }

    pub(crate) fn temp_password_in(reply: &Reply) -> String {
        let start = reply.body.find("<code>").expect("no temp password") + "<code>".len();
        let length = reply.body[start..]
            .find("</code>")
            .expect("temp password is not closed");
        reply.body[start..start + length].to_owned()
    }

    pub(crate) fn assert_temp_password(temp: &str) {
        assert_eq!(temp.len(), 16, "{temp}");
        let alphabet = |byte: u8| matches!(byte, b'a'..=b'z' | b'2'..=b'7');
        assert!(temp.bytes().all(alphabet), "{temp}");
    }

    pub(crate) fn assert_section_alert(reply: &Reply, heading: &str, message: &str) {
        let section = format!(r#"<h2>{heading}</h2><div><p role="alert">{message}</p>"#);
        assert!(reply.body.contains(&section), "{heading}: {message}");
    }

    pub(crate) fn assert_forbidden_page(reply: &Reply) {
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_account_response(reply);
        assert!(reply.body.contains(FORBIDDEN_TITLE));
    }

    pub(crate) async fn changed_during_reauth(
        app: &TestApp,
        request: Builder,
        body: &str,
        change: impl FnOnce(),
    ) -> Reply {
        let held = app.hold_hashing().await;
        let pending = app.spawn_send(request, body);
        let_requests_run().await;
        assert!(
            !pending.is_finished(),
            "the request did not wait for the password check"
        );
        change();
        drop(held);
        pending.await.unwrap()
    }

    fn routes_of(app: &TestApp, target: &str) -> Vec<(&'static str, String)> {
        let user = user_path(app, target);
        vec![
            ("GET", USERS_PATH.to_owned()),
            ("GET", format!("{USERS_PATH}/new")),
            ("POST", USERS_PATH.to_owned()),
            ("GET", user.clone()),
            ("POST", format!("{user}/password")),
        ]
    }

    async fn create_as(app: &TestApp, cookie: &str, name: &str) -> Reply {
        post_as(
            app,
            cookie,
            USERS_PATH,
            &confirmed(&format!("username={name}")),
        )
        .await
    }

    async fn reset_as(app: &TestApp, cookie: &str, name: &str) -> Reply {
        let uri = action_path(app, name, "password");
        post_as(app, cookie, &uri, &confirmed("")).await
    }

    fn row_of<'a>(reply: &'a Reply, name: &str) -> &'a str {
        let marker = format!("<strong>{name}</strong>");
        reply
            .body
            .split("<li>")
            .find(|row| row.contains(&marker))
            .unwrap_or_else(|| panic!("{name} is not listed"))
    }

    fn assert_no_user_form(reply: &Reply) {
        assert!(!reply.body.contains(r#"action="/account/users/"#));
    }

    async fn forward_auth_app() -> TestApp {
        let app = TestApp::forward_auth();
        forward_auth_get(&app, "/", "alice").await;
        forward_auth_get(&app, "/", "bob").await;
        app
    }

    #[tokio::test]
    async fn a_user_who_is_not_admin_gets_403_on_every_route() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("bob");
        let hash = app.password_hash_of("alice");
        for (method, uri) in routes_of(&app, "alice") {
            let builder = with_cookie(request_to(method, &uri), &cookie);
            let reply = app.send(builder, &confirmed("username=dave")).await;
            assert_forbidden_page(&reply);
            assert_audited(&app, &not_admin_line(method, &uri, PEER));
        }
        assert_eq!(app.user_count(), 2);
        assert_eq!(app.password_hash_of("alice"), hash);
    }

    #[tokio::test]
    async fn signed_out_requests_go_to_login_on_every_route() {
        let app = app_with_alice_and(&["bob"]);
        for (method, uri) in routes_of(&app, "bob") {
            let body = confirmed("username=dave");
            let reply = app.send(request_to(method, &uri), &body).await;
            assert_redirect(&reply, "/login");
        }
        assert_eq!(app.user_count(), 2);
    }

    #[tokio::test]
    async fn a_cross_site_post_is_refused_and_changes_nothing() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let hash = app.password_hash_of("bob");
        let uris = [USERS_PATH.to_owned(), action_path(&app, "bob", "password")];
        for uri in uris {
            for site in [None, Some("cross-site"), Some("same-site")] {
                let builder = match site {
                    Some(site) => bare_post_request(&uri).header("sec-fetch-site", site),
                    None => bare_post_request(&uri),
                };
                let body = confirmed("username=dave");
                let reply = app.send(with_cookie(builder, &cookie), &body).await;
                assert_eq!(reply.status, StatusCode::FORBIDDEN, "{uri} {site:?}");
            }
        }
        assert_eq!(app.user_count(), 2);
        assert_eq!(app.password_hash_of("bob"), hash);
    }

    #[tokio::test]
    async fn the_list_shows_every_user_in_name_order_with_role_and_password_status() {
        let app = app_with_alice_and(&["dave", "bob", "carol", "frank", "grace"]);
        app.add_passwordless_user("erin");
        app.make_admin("carol");
        disable_in_database(&app, "dave");
        let temp = "must_change_password = 1, temp_password_expires_at";
        app.set_user_flag("bob", &format!("{temp} = {}", now() + HOUR));
        app.set_user_flag("frank", &format!("{temp} = {}", now() - HOUR));
        app.set_user_flag("grace", "must_change_password = 1");
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, USERS_PATH).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        let names = ["alice", "bob", "carol", "dave", "erin", "frank", "grace"];
        let offsets: Vec<usize> = names
            .iter()
            .map(|name| {
                reply
                    .body
                    .find(&format!("<strong>{name}</strong>"))
                    .unwrap()
            })
            .collect();
        assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
        for name in names {
            let link = format!(
                r#"<a href="{USERS_PATH}/{}"><strong>{name}</strong></a>"#,
                app.user_id_of(name)
            );
            assert!(reply.body.contains(&link), "{name}");
        }
        assert!(row_of(&reply, "alice").contains(r#"<span class="meta">admin · 你</span>"#));
        assert!(row_of(&reply, "carol").contains(r#"<span class="meta">admin</span>"#));
        assert!(row_of(&reply, "dave").contains(r#"<span class="meta">已停用</span>"#));
        assert!(row_of(&reply, "erin").contains(r#"<div class="meta">沒有密碼</div>"#));
        assert!(row_of(&reply, "bob").contains("臨時密碼有效至"));
        assert!(row_of(&reply, "frank").contains("臨時密碼已失效"));
        assert!(row_of(&reply, "grace").contains("等待設定新密碼"));
        let create = format!(r#"<a href="{USERS_PATH}/new">新增使用者</a>"#);
        assert!(reply.body.contains(&create));
    }

    #[tokio::test]
    async fn the_create_form_asks_for_a_name_and_the_admin_password() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &format!("{USERS_PATH}/new")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("<h1>新增使用者</h1>"));
        assert!(
            reply
                .body
                .contains(r#"<form method="post" action="/account/users">"#)
        );
        assert!(reply.body.contains(r#"name="username""#));
        assert!(reply.body.contains(r#"name="admin_password""#));
        assert!(!reply.body.contains("value="));
    }

    #[tokio::test]
    async fn the_page_of_an_ordinary_user_offers_reset_promote_and_disable() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "bob")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("<h1>bob</h1>"));
        assert!(reply.body.contains(r#"<p class="meta">一般使用者</p>"#));
        for (action, heading) in [
            ("password", "重設密碼"),
            ("promote", "設為 admin"),
            ("disable", "停用使用者"),
        ] {
            assert!(reply.body.contains(&form_action(&app, "bob", action)));
            assert!(reply.body.contains(&format!("<h2>{heading}</h2>")));
        }
        for action in ["demote", "enable"] {
            assert!(!reply.body.contains(&form_action(&app, "bob", action)));
        }
        assert_eq!(reply.body.matches(r#"name="admin_password""#).count(), 3);
    }

    #[tokio::test]
    async fn the_page_of_another_admin_offers_reset_and_demote_and_refuses_disable() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "carol")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains(r#"<p class="meta">admin</p>"#));
        for action in ["password", "demote"] {
            assert!(reply.body.contains(&form_action(&app, "carol", action)));
        }
        for action in ["promote", "disable", "enable"] {
            assert!(!reply.body.contains(&form_action(&app, "carol", action)));
        }
        assert!(
            reply
                .body
                .contains("<p>不能停用 admin。要停用 carol，請先取消 admin 身分。</p>")
        );
    }

    #[tokio::test]
    async fn the_page_of_the_only_admin_refuses_the_demote_and_offers_nothing_else() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "alice")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains(r#"<p class="meta">admin · 你</p>"#));
        assert!(
            reply
                .body
                .contains(r#"要更改自己的密碼，請到<a href="/account">帳號</a>。"#)
        );
        assert!(
            reply
                .body
                .contains("<p>你是唯一的 admin。只剩一個 admin 時，不能取消。</p>")
        );
        assert_no_user_form(&reply);
        for heading in ["重設密碼", "設為 admin", "停用使用者", "恢復使用者"] {
            assert!(!reply.body.contains(&format!("<h2>{heading}</h2>")));
        }
    }

    #[tokio::test]
    async fn an_admin_whose_peers_cannot_sign_in_cannot_be_demoted_by_self() {
        let app = app_with_alice_and(&[]);
        add_admin_without_password(&app, "carol");
        let cookie = app.session_cookie_for("alice");
        let own = get_as(&app, &cookie, &user_path(&app, "alice")).await;
        let text = "<p>其他 admin 都沒有密碼，不能登入。你是唯一能登入的 admin，不能取消。</p>";
        assert!(own.body.contains(text));
        assert_no_user_form(&own);
        let other = get_as(&app, &cookie, &user_path(&app, "carol")).await;
        assert!(other.body.contains(&form_action(&app, "carol", "demote")));
        assert!(
            other
                .body
                .contains("<p>carol 沒有密碼。產生臨時密碼後，carol 才能用密碼登入。</p>")
        );
    }

    #[tokio::test]
    async fn the_own_page_of_an_admin_with_another_admin_offers_the_demote() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "alice")).await;
        assert!(
            reply
                .body
                .contains("<p>取消後，你將不能再管理使用者，並回到首頁。</p>")
        );
        assert!(reply.body.contains(&form_action(&app, "alice", "demote")));
        for action in ["password", "promote", "disable", "enable"] {
            assert!(!reply.body.contains(&form_action(&app, "alice", action)));
        }
    }

    #[tokio::test]
    async fn the_page_of_a_disabled_user_offers_enable_and_refuses_promote() {
        let app = app_with_alice_and(&["bob"]);
        disable_in_database(&app, "bob");
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "bob")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("已停用"));
        for action in ["password", "enable"] {
            assert!(reply.body.contains(&form_action(&app, "bob", action)));
        }
        for action in ["promote", "demote", "disable"] {
            assert!(!reply.body.contains(&form_action(&app, "bob", action)));
        }
        assert!(reply.body.contains("重設不會恢復 bob。"));
        assert!(
            reply
                .body
                .contains("<p>要把 bob 設為 admin，請先恢復 bob。</p>")
        );
        assert!(reply.body.contains("bob 在 <time"));
    }

    #[tokio::test]
    async fn the_page_of_a_passwordless_user_says_it_has_no_password() {
        let app = app_with_alice_and(&[]);
        app.add_passwordless_user("dave");
        let cookie = app.session_cookie_for("alice");
        let reply = get_as(&app, &cookie, &user_path(&app, "dave")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(
            reply
                .body
                .contains(r#"<p class="meta">一般使用者 · 沒有密碼</p>"#)
        );
        let text = "<p>dave 沒有密碼。產生臨時密碼後，dave 才能用密碼登入。</p>";
        assert!(reply.body.contains(text));
    }

    #[tokio::test]
    async fn the_done_query_adds_the_status_of_the_action() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let uri = user_path(&app, "bob");
        let statuses = [
            ("promoted", "已把 bob 設為 admin。"),
            ("demoted", "已取消 bob 的 admin 身分。"),
            ("disabled", "已停用 bob，bob 的所有裝置都已登出。"),
            ("enabled", "已恢復 bob，bob 可以再登入。"),
        ];
        for (done, message) in statuses {
            let reply = get_as(&app, &cookie, &format!("{uri}?done={done}")).await;
            assert_eq!(reply.status, StatusCode::OK);
            let status = format!(r#"<p role="status">{message}</p>"#);
            assert!(reply.body.contains(&status), "{done}");
        }
        let unknown = get_as(&app, &cookie, &format!("{uri}?done=deleted")).await;
        assert_eq!(unknown.status, StatusCode::OK);
        assert!(!unknown.body.contains(r#"role="status""#));
        let plain = get_as(&app, &cookie, &uri).await;
        assert!(!plain.body.contains(r#"role="status""#));
    }

    #[tokio::test]
    async fn an_unknown_id_is_a_404_on_the_user_page_and_on_reset() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let known = get_as(&app, &cookie, &user_path(&app, "bob")).await;
        assert_eq!(known.status, StatusCode::OK);
        for id in ["999", "abc", "-1", "99999999999999999999"] {
            let page = get_as(&app, &cookie, &format!("{USERS_PATH}/{id}")).await;
            assert_eq!(page.status, StatusCode::NOT_FOUND, "{id}");
            let uri = format!("{USERS_PATH}/{id}/password");
            let reset = post_as(&app, &cookie, &uri, &confirmed("")).await;
            assert_eq!(reset.status, StatusCode::NOT_FOUND, "{id}");
        }
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn names_are_escaped_on_the_list_the_user_page_and_the_reset_page() {
        let app = app_with_alice_and(&[]);
        app.add_passwordless_user("<b>x</b>");
        let cookie = app.session_cookie_for("alice");
        let list = get_as(&app, &cookie, USERS_PATH).await;
        let page = get_as(&app, &cookie, &user_path(&app, "<b>x</b>")).await;
        let reset = reset_as(&app, &cookie, "<b>x</b>").await;
        for reply in [list, page, reset] {
            assert_eq!(reply.status, StatusCode::OK);
            assert!(reply.body.contains("&lt;b&gt;x&lt;/b&gt;"));
            assert!(!reply.body.contains("<b>x</b>"));
        }
    }

    #[tokio::test]
    async fn create_shows_the_temp_password_once_and_forbids_caching_it() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let reply = create_as(&app, &cookie, "bob").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert_eq!(reply.header(CACHE_CONTROL), Some("no-store"));
        assert!(reply.set_cookie().is_none());
        assert!(reply.body.contains("<h1>已新增使用者</h1>"));
        assert!(reply.body.contains("已新增 bob。"));
        assert_eq!(reply.body.matches("<code>").count(), 1);
        let temp = temp_password_in(&reply);
        assert_temp_password(&temp);
        for uri in [USERS_PATH.to_owned(), user_path(&app, "bob")] {
            let later = get_as(&app, &cookie, &uri).await;
            assert!(!later.body.contains(&temp), "{uri}");
        }
        let created = audit_line(r#"user_created admin="alice" user="bob""#, PEER);
        assert_audit(&app, &[created.as_str()]);
    }

    #[tokio::test]
    async fn create_stores_a_hashed_temp_that_forces_a_change_and_lasts_a_day() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let temp = temp_password_in(&create_as(&app, &cookie, "bob").await);
        let bob = user_of(&app, "bob");
        assert!(!bob.is_admin);
        assert!(!bob.is_disabled());
        assert!(bob.must_change_password);
        let hash = bob.password_hash.unwrap();
        assert!(!hash.contains(&temp));
        let expires_at = bob.temp_password_expires_at.unwrap();
        assert!((expires_at - (now() + DAY)).abs() <= 5, "{expires_at}");
    }

    #[tokio::test]
    async fn the_temp_password_of_a_new_user_signs_in_once() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let temp = temp_password_in(&create_as(&app, &cookie, "bob").await);
        let first = login_as(&app, "bob", &temp).await;
        assert_redirect(&first, "/");
        let second = login_as(&app, "bob", &temp).await;
        assert_eq!(second.status, StatusCode::UNAUTHORIZED);
        assert_alert(&second, TEMP_REJECTED);
    }

    #[tokio::test]
    async fn create_trims_the_name() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let reply = create_as(&app, &cookie, "+bob+").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("已新增 bob。"));
        assert_eq!(user_of(&app, "bob").username, "bob");
        assert_eq!(app.user_count(), 2);
    }

    #[tokio::test]
    async fn an_empty_name_is_a_400_and_creates_nothing() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        for fields in ["username=", "username=+++", ""] {
            let reply = post_as(&app, &cookie, USERS_PATH, &confirmed(fields)).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{fields:?}");
            assert_account_response(&reply);
            assert_alert(&reply, NAME_REQUIRED.zh);
            assert!(reply.body.contains("<h1>新增使用者</h1>"));
        }
        assert_eq!(app.user_count(), 1);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn a_taken_name_is_a_400_that_keeps_what_was_typed() {
        let app = app_with_alice_and(&["bob"]);
        disable_in_database(&app, "bob");
        let cookie = app.session_cookie_for("alice");
        for name in ["alice", "Alice", "ALICE", "bob", "BOB"] {
            let reply = create_as(&app, &cookie, name).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{name}");
            assert_account_response(&reply);
            assert_alert(&reply, NAME_TAKEN.zh);
            assert!(reply.body.contains(&format!(r#"value="{name}""#)), "{name}");
        }
        assert_eq!(app.user_count(), 2);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn a_wrong_admin_password_on_create_is_a_400_then_a_429_shared_with_login() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let uri = USERS_PATH;
        let wrong = post_as(&app, &cookie, uri, &mistaken("username=bob")).await;
        assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
        assert_account_response(&wrong);
        assert_alert(&wrong, WRONG_ADMIN_PASSWORD.zh);
        assert!(wrong.body.contains(r#"value="bob""#));
        assert!(!wrong.body.contains(WRONG_PASSWORD));
        assert_eq!(app.user_count(), 1);
        let failed = app.audit_lines();
        assert_eq!(failed.len(), 1);
        let prefix = r#"auth event=admin_reauth_failed admin="alice" action=create "#;
        assert!(failed[0].starts_with(prefix), "{}", failed[0]);
        assert!(failed[0].ends_with("peer=192.0.2.7"), "{}", failed[0]);
        let retry = post_as(&app, &cookie, uri, &confirmed("username=bob")).await;
        assert_throttled(&retry, "1");
        assert_account_response(&retry);
        assert_alert(&retry, WAIT_ONE_SECOND);
        assert!(retry.body.contains(r#"value="bob""#));
        assert_eq!(app.user_count(), 1);
        let throttled = app.audit_lines().pop().unwrap();
        let prefix = r#"auth event=admin_reauth_throttled admin="alice" action=create "#;
        assert!(throttled.starts_with(prefix), "{throttled}");
        assert!(
            throttled.ends_with("retry_after=1 peer=192.0.2.7"),
            "{throttled}"
        );
        let login = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_throttled(&login, "1");
    }

    #[tokio::test]
    async fn after_the_wait_create_works_and_the_wait_is_forgiven() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        post_as(&app, &cookie, USERS_PATH, &mistaken("username=bob")).await;
        app.advance(Duration::from_secs(1));
        let first = create_as(&app, &cookie, "bob").await;
        assert_eq!(first.status, StatusCode::OK);
        let second = create_as(&app, &cookie, "carol").await;
        assert_eq!(second.status, StatusCode::OK);
        assert_eq!(app.user_count(), 3);
    }

    #[tokio::test]
    async fn a_missing_admin_password_on_create_counts_as_wrong() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let reply = post_as(&app, &cookie, USERS_PATH, "username=bob").await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, WRONG_ADMIN_PASSWORD.zh);
        assert_eq!(app.user_count(), 1);
    }

    #[tokio::test]
    async fn a_name_taken_while_the_password_is_checked_is_a_400() {
        let app = app_with_alice_and(&[]);
        let cookie = app.session_cookie_for("alice");
        let request = with_cookie(post_request(USERS_PATH), &cookie);
        let body = confirmed("username=bob");
        let reply =
            changed_during_reauth(&app, request, &body, || app.add_passwordless_user("Bob")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, NAME_TAKEN.zh);
        assert!(reply.body.contains(r#"value="bob""#));
        assert_eq!(app.user_count(), 2);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn an_actor_who_loses_the_role_while_the_password_is_checked_creates_nothing() {
        for lose in LOSSES {
            let app = app_with_alice_and(&["carol"]);
            app.make_admin("carol");
            let cookie = app.session_cookie_for("alice");
            let request = with_cookie(post_request(USERS_PATH), &cookie);
            let body = confirmed("username=bob");
            let reply = changed_during_reauth(&app, request, &body, || lose(&app)).await;
            assert_forbidden_page(&reply);
            assert_eq!(app.user_count(), 2);
            assert_audited(&app, &not_admin_line("POST", USERS_PATH, PEER));
        }
    }

    #[tokio::test]
    async fn reset_shows_the_temp_password_once_and_forbids_caching_it() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let reply = reset_as(&app, &cookie, "bob").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert_eq!(reply.header(CACHE_CONTROL), Some("no-store"));
        assert!(reply.set_cookie().is_none());
        assert!(reply.body.contains("<h1>已重設密碼</h1>"));
        assert!(
            reply
                .body
                .contains("已重設 bob 的密碼，bob 的所有裝置都已登出。")
        );
        assert_eq!(reply.body.matches("<code>").count(), 1);
        let temp = temp_password_in(&reply);
        assert_temp_password(&temp);
        let later = get_as(&app, &cookie, &user_path(&app, "bob")).await;
        assert!(!later.body.contains(&temp));
    }

    #[tokio::test]
    async fn reset_signs_the_target_out_everywhere_and_logs_the_count() {
        let app = app_with_alice_and(&["bob", "carol"]);
        let cookie = app.session_cookie_for("alice");
        let first = app.session_cookie_for("bob");
        let second = app.session_cookie_for("bob");
        let carol = app.session_cookie_for("carol");
        let reply = reset_as(&app, &cookie, "bob").await;
        assert_eq!(reply.status, StatusCode::OK);
        let line = audit_line(
            r#"temp_password_issued admin="alice" user="bob" sessions_ended=2"#,
            PEER,
        );
        assert_audit(&app, &[line.as_str()]);
        assert!(is_signed_out(&app, &first).await);
        assert!(is_signed_out(&app, &second).await);
        assert!(is_signed_in(&app, &carol).await);
        assert!(is_signed_in(&app, &cookie).await);
    }

    #[tokio::test]
    async fn reset_gives_a_temp_that_signs_in_once() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let temp = temp_password_in(&reset_as(&app, &cookie, "bob").await);
        let first = login_as(&app, "bob", &temp).await;
        assert_redirect(&first, "/");
        let second = login_as(&app, "bob", &temp).await;
        assert_eq!(second.status, StatusCode::UNAUTHORIZED);
        assert_alert(&second, TEMP_REJECTED);
    }

    #[tokio::test]
    async fn reset_stops_the_old_password() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        reset_as(&app, &cookie, "bob").await;
        let reply = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains(LOGIN_FAILED));
        assert!(reply.set_cookie().is_none());
    }

    #[tokio::test]
    async fn reset_forces_a_change_and_gives_the_temp_a_day() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let before = app.password_hash_of("bob");
        reset_as(&app, &cookie, "bob").await;
        let bob = user_of(&app, "bob");
        assert!(bob.must_change_password);
        assert!(bob.password_hash.is_some());
        assert_ne!(bob.password_hash, before);
        let expires_at = bob.temp_password_expires_at.unwrap();
        assert!((expires_at - (now() + DAY)).abs() <= 5, "{expires_at}");
    }

    #[tokio::test]
    async fn reset_clears_the_login_wait_of_the_target() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        login_as(&app, "bob", WRONG_PASSWORD).await;
        let waiting = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_throttled(&waiting, "1");
        let temp = temp_password_in(&reset_as(&app, &cookie, "bob").await);
        let reply = login_as(&app, "bob", &temp).await;
        assert_redirect(&reply, "/");
    }

    #[tokio::test]
    async fn reset_of_a_passwordless_user_makes_a_temp_that_signs_in() {
        let app = app_with_alice_and(&[]);
        app.add_passwordless_user("dave");
        let cookie = app.session_cookie_for("alice");
        let reply = reset_as(&app, &cookie, "dave").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("<h1>已重設密碼</h1>"));
        assert!(reply.body.contains("已為 dave 產生臨時密碼。"));
        assert!(!reply.body.contains("所有裝置都已登出"));
        let temp = temp_password_in(&reply);
        assert_temp_password(&temp);
        let line = audit_line(
            r#"temp_password_issued admin="alice" user="dave" sessions_ended=0"#,
            PEER,
        );
        assert_audited(&app, &line);
        let login = login_as(&app, "dave", &temp).await;
        assert_redirect(&login, "/");
    }

    #[tokio::test]
    async fn reset_of_a_disabled_user_works_and_leaves_the_user_disabled() {
        let app = app_with_alice_and(&["bob"]);
        disable_in_database(&app, "bob");
        let disabled_at = user_of(&app, "bob").disabled_at;
        let cookie = app.session_cookie_for("alice");
        let reply = reset_as(&app, &cookie, "bob").await;
        assert_eq!(reply.status, StatusCode::OK);
        let temp = temp_password_in(&reply);
        assert_eq!(user_of(&app, "bob").disabled_at, disabled_at);
        let login = login_as(&app, "bob", &temp).await;
        assert_eq!(login.status, StatusCode::UNAUTHORIZED);
        assert!(login.body.contains(LOGIN_FAILED));
        assert!(login.set_cookie().is_none());
        let refused = audit_line(r#"login_refused user="bob" reason=disabled"#, PEER);
        assert_audited(&app, &refused);
        let page = get_as(&app, &cookie, &user_path(&app, "bob")).await;
        assert!(page.body.contains("重設不會恢復 bob。"));
        assert!(page.body.contains(&form_action(&app, "bob", "enable")));
    }

    #[tokio::test]
    async fn reset_of_another_admin_works_and_keeps_the_role() {
        let app = app_with_alice_and(&["carol"]);
        app.make_admin("carol");
        let cookie = app.session_cookie_for("alice");
        let carol = app.session_cookie_for("carol");
        let reply = reset_as(&app, &cookie, "carol").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(user_of(&app, "carol").is_admin);
        assert!(is_signed_out(&app, &carol).await);
    }

    #[tokio::test]
    async fn an_admin_cannot_reset_self() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let hash = app.password_hash_of("alice");
        let other = reset_as(&app, &cookie, "bob").await;
        assert_eq!(other.status, StatusCode::OK);
        let reply = reset_as(&app, &cookie, "alice").await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_eq!(app.password_hash_of("alice"), hash);
        assert!(is_signed_in(&app, &cookie).await);
        assert_eq!(app.audit_lines().len(), 1);
    }

    #[tokio::test]
    async fn a_wrong_admin_password_on_reset_is_a_400_in_the_section_then_a_429() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let bob = app.session_cookie_for("bob");
        let hash = app.password_hash_of("bob");
        let uri = action_path(&app, "bob", "password");
        let wrong = post_as(&app, &cookie, &uri, &mistaken("")).await;
        assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
        assert_account_response(&wrong);
        assert!(wrong.body.contains("<h1>bob</h1>"));
        assert_section_alert(&wrong, "重設密碼", WRONG_ADMIN_PASSWORD.zh);
        assert!(!wrong.body.contains(WRONG_PASSWORD));
        let failed = audit_line(
            r#"admin_reauth_failed admin="alice" action=reset user="bob""#,
            PEER,
        );
        assert_audit(&app, &[failed.as_str()]);
        let retry = post_as(&app, &cookie, &uri, &confirmed("")).await;
        assert_throttled(&retry, "1");
        assert_section_alert(&retry, "重設密碼", WAIT_ONE_SECOND);
        let throttled = audit_line(
            r#"admin_reauth_throttled admin="alice" action=reset user="bob" retry_after=1"#,
            PEER,
        );
        assert_eq!(app.audit_lines().last(), Some(&throttled));
        let login = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_throttled(&login, "1");
        assert_eq!(app.password_hash_of("bob"), hash);
        assert!(is_signed_in(&app, &bob).await);
    }

    #[tokio::test]
    async fn an_actor_who_loses_the_role_while_the_password_is_checked_resets_nothing() {
        for lose in LOSSES {
            let app = app_with_alice_and(&["bob", "carol"]);
            app.make_admin("carol");
            let cookie = app.session_cookie_for("alice");
            let bob = app.session_cookie_for("bob");
            let hash = app.password_hash_of("bob");
            let uri = action_path(&app, "bob", "password");
            let request = with_cookie(post_request(&uri), &cookie);
            let reply = changed_during_reauth(&app, request, &confirmed(""), || lose(&app)).await;
            assert_forbidden_page(&reply);
            assert_eq!(app.password_hash_of("bob"), hash);
            assert!(is_signed_in(&app, &bob).await);
            assert_audited(&app, &not_admin_line("POST", &uri, PEER));
        }
    }

    #[tokio::test]
    async fn the_audit_lines_of_create_and_reset_hold_no_password_temp_or_hash() {
        let app = app_with_alice_and(&["bob"]);
        let cookie = app.session_cookie_for("alice");
        let created = temp_password_in(&create_as(&app, &cookie, "carol").await);
        let reset = temp_password_in(&reset_as(&app, &cookie, "bob").await);
        post_as(&app, &cookie, USERS_PATH, &mistaken("username=dave")).await;
        let hashes = [
            app.password_hash_of("alice").unwrap(),
            app.password_hash_of("bob").unwrap(),
            app.password_hash_of("carol").unwrap(),
        ];
        let secrets = [
            created.as_str(),
            reset.as_str(),
            VALID_PASSWORD,
            WRONG_PASSWORD,
            hashes[0].as_str(),
            hashes[1].as_str(),
            hashes[2].as_str(),
        ];
        assert_audit_has_no_secrets(&app, &secrets);
        assert!(app.audit_lines().len() >= 3);
    }

    #[tokio::test]
    async fn forward_auth_lists_users_without_create_or_password_status() {
        let app = forward_auth_app().await;
        app.add_passwordless_user("carol");
        let reply = forward_auth_get(&app, USERS_PATH, "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("<strong>bob</strong>"));
        assert!(row_of(&reply, "alice").contains("admin · 你"));
        assert!(!reply.body.contains("沒有密碼"));
        assert!(!reply.body.contains("新增使用者"));
        assert!(!reply.body.contains("/account/users/new"));
    }

    #[tokio::test]
    async fn forward_auth_user_page_has_no_password_field_and_no_reset() {
        let app = forward_auth_app().await;
        let uri = user_path(&app, "bob");
        let reply = forward_auth_get(&app, &uri, "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains("<h1>bob</h1>"));
        assert!(reply.body.contains("確認身分由 proxy 負責。"));
        assert!(!reply.body.contains("admin_password"));
        assert!(!reply.body.contains("<h2>重設密碼</h2>"));
        assert!(!reply.body.contains(&form_action(&app, "bob", "password")));
        for action in ["promote", "disable"] {
            assert!(reply.body.contains(&form_action(&app, "bob", action)));
        }
    }

    #[tokio::test]
    async fn forward_auth_has_no_create_or_reset_route() {
        let app = forward_auth_app().await;
        let list = forward_auth_get(&app, USERS_PATH, "alice").await;
        assert_eq!(list.status, StatusCode::OK);
        let new_form = forward_auth_get(&app, &format!("{USERS_PATH}/new"), "alice").await;
        assert_eq!(new_form.status, StatusCode::NOT_FOUND);
        let create = forward_auth_post(&app, "alice", USERS_PATH).await;
        assert_eq!(create.status, StatusCode::NOT_FOUND);
        let reset = action_path(&app, "bob", "password");
        let reply = forward_auth_post(&app, "alice", &reset).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_eq!(app.user_count(), 2);
        assert!(
            app.audit_lines()
                .iter()
                .all(|line| !line.contains("temp_password"))
        );
    }

    #[tokio::test]
    async fn forward_auth_user_who_is_not_admin_gets_403_on_the_list_and_the_user_page() {
        let app = forward_auth_app().await;
        let page = user_path(&app, "alice");
        for uri in [USERS_PATH, page.as_str()] {
            let reply = forward_auth_get(&app, uri, "bob").await;
            assert_forbidden_page(&reply);
            assert_audited(&app, &not_admin_line("GET", uri, PROXY));
        }
    }
}
