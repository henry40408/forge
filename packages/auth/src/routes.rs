use crate::forward_auth;
use crate::identity::{self, Identity};
use crate::password_policy::{PasswordProblem, check_new_password};
use crate::users::{self, User};
use crate::{cookies, pages, password, sessions, setup_code};
use axum::extract::{ConnectInfo, Request, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{MethodRouter, get, post};
use axum::{Form, Router};
use rusqlite::Connection;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{AcquireError, Semaphore};
use tokio::task::{JoinError, spawn_blocking};

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const CLEAR_SITE_DATA: HeaderName = HeaderName::from_static("clear-site-data");
const DUMMY_PASSWORD: &str = "auth dummy password";
const LOGIN_FAILED: &str = "使用者名稱或密碼錯誤";
const SETUP_FAILED: &str = "無法建立使用者，請確認所有欄位與 setup code 都正確";

type FormFields = HashMap<String, String>;

#[derive(Clone)]
pub struct Auth {
    db: Arc<Mutex<Connection>>,
    setup_code: Arc<Mutex<Option<String>>>,
    trusted_proxies: Arc<Vec<IpAddr>>,
    dummy_hash: Arc<String>,
    hashing: Arc<Semaphore>,
}

impl Auth {
    pub fn new(db: Arc<Mutex<Connection>>, trusted_proxies: Vec<IpAddr>) -> rusqlite::Result<Self> {
        eprintln!("{}", mode_line(&trusted_proxies));
        let setup_code = initial_setup_code(&lock_ignoring_poison(&db), &trusted_proxies)?;
        Ok(Self::with_setup_code(db, trusted_proxies, setup_code))
    }

    fn with_setup_code(
        db: Arc<Mutex<Connection>>,
        trusted_proxies: Vec<IpAddr>,
        setup_code: Option<String>,
    ) -> Self {
        Self {
            db,
            setup_code: Arc::new(Mutex::new(setup_code)),
            trusted_proxies: Arc::new(trusted_proxies),
            dummy_hash: Arc::new(password::hash(DUMMY_PASSWORD)),
            hashing: Arc::new(Semaphore::new(hashing_permits())),
        }
    }

    pub fn protect(&self, app: Router) -> Router {
        app.merge(self.router())
            .layer(middleware::from_fn_with_state(
                self.clone(),
                forward_auth::gate,
            ))
    }

    fn router(&self) -> Router {
        if self.forward_auth_enabled() {
            return Router::new();
        }
        Router::new()
            .route(
                "/setup",
                get(setup_form).merge(same_origin_post(setup_submit)),
            )
            .route(
                "/login",
                get(login_form).merge(same_origin_post(login_submit)),
            )
            .route("/logout", same_origin_post(logout))
            .with_state(self.clone())
    }

    pub(crate) fn forward_auth_enabled(&self) -> bool {
        !self.trusted_proxies.is_empty()
    }

    pub(crate) fn trusted_proxies(&self) -> &[IpAddr] {
        &self.trusted_proxies
    }

    fn lock_db(&self) -> MutexGuard<'_, Connection> {
        lock_ignoring_poison(&self.db)
    }

    fn setup_code_is_set(&self) -> bool {
        lock_ignoring_poison(&self.setup_code).is_some()
    }

    fn setup_code_matches(&self, input: &str) -> bool {
        let guard = lock_ignoring_poison(&self.setup_code);
        guard
            .as_deref()
            .is_some_and(|expected| setup_code::matches(expected, input))
    }
}

pub(crate) fn mode_line(trusted_proxies: &[IpAddr]) -> String {
    if trusted_proxies.is_empty() {
        return "auth mode: password".to_owned();
    }
    let addresses: Vec<String> = trusted_proxies.iter().map(IpAddr::to_string).collect();
    format!(
        "auth mode: forward-auth (trusted proxies: {})",
        addresses.join(", ")
    )
}

fn initial_setup_code(
    conn: &Connection,
    trusted_proxies: &[IpAddr],
) -> rusqlite::Result<Option<String>> {
    if !trusted_proxies.is_empty() {
        return Ok(None);
    }
    if users::count(conn)? != 0 {
        return Ok(None);
    }
    let code = setup_code::generate();
    eprintln!("setup code: {code}");
    Ok(Some(code))
}

fn same_origin_post<H, T>(handler: H) -> MethodRouter<Auth>
where
    H: Handler<T, Auth>,
    T: 'static,
{
    post(handler).route_layer(middleware::from_fn(require_same_origin))
}

pub(crate) struct ServerError;

impl From<rusqlite::Error> for ServerError {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("database error: {error}");
        Self
    }
}

impl From<JoinError> for ServerError {
    fn from(error: JoinError) -> Self {
        eprintln!("background task error: {error}");
        Self
    }
}

impl From<AcquireError> for ServerError {
    fn from(error: AcquireError) -> Self {
        eprintln!("hashing semaphore error: {error}");
        Self
    }
}

fn hashing_permits() -> usize {
    thread::available_parallelism().map_or(1, |count| count.get())
}

fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, "internal server error").into_response()
    }
}

pub async fn require_same_origin(request: Request, next: Next) -> Response {
    if is_same_origin(request.headers()) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

fn is_same_origin(headers: &HeaderMap) -> bool {
    if headers.contains_key(SEC_FETCH_SITE) {
        return headers
            .get_all(SEC_FETCH_SITE)
            .iter()
            .all(is_same_origin_value);
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return false;
    };
    origin_matches_host(origin, headers)
}

fn is_same_origin_value(value: &HeaderValue) -> bool {
    matches!(value.as_bytes(), b"same-origin" | b"none")
}

fn origin_matches_host(origin: &HeaderValue, headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
    else {
        return false;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let Some(origin_host) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    origin_host.eq_ignore_ascii_case(host)
}

struct Credentials {
    username: String,
    password: String,
}

enum SetupRejection {
    Invalid,
    WeakPassword(PasswordProblem),
}

impl SetupRejection {
    fn message(&self) -> &'static str {
        match self {
            Self::Invalid => SETUP_FAILED,
            Self::WeakPassword(problem) => problem.message(),
        }
    }
}

fn now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before 1970");
    elapsed.as_secs() as i64
}

fn field<'a>(fields: &'a FormFields, name: &str) -> &'a str {
    fields.get(name).map_or("", String::as_str)
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

fn signed_in(token: &str) -> Response {
    (
        [(header::SET_COOKIE, cookies::set_session(token))],
        Redirect::to("/"),
    )
        .into_response()
}

pub(crate) fn current_identity(
    state: &Auth,
    headers: &HeaderMap,
    peer: SocketAddr,
) -> rusqlite::Result<Option<Identity>> {
    let conn = state.lock_db();
    identity::resolve(&identity::Lookup {
        conn: &conn,
        headers,
        peer: peer.ip(),
        trusted_proxies: &state.trusted_proxies,
        now: now(),
    })
}

pub(crate) fn signed_out_destination(state: &Auth) -> rusqlite::Result<&'static str> {
    if users::count(&state.lock_db())? == 0 {
        return Ok("/setup");
    }
    Ok("/login")
}

fn setup_is_open(state: &Auth) -> rusqlite::Result<bool> {
    if !state.setup_code_is_set() {
        return Ok(false);
    }
    Ok(users::count(&state.lock_db())? == 0)
}

fn setup_credentials(state: &Auth, fields: &FormFields) -> Result<Credentials, SetupRejection> {
    let username = field(fields, "username").trim();
    let password = field(fields, "password");
    let passwords_match = password == field(fields, "password_confirmation");
    let code_matches = state.setup_code_matches(field(fields, "setup_code"));
    if username.is_empty() || password.is_empty() || !passwords_match || !code_matches {
        return Err(SetupRejection::Invalid);
    }
    check_new_password(password, username).map_err(SetupRejection::WeakPassword)?;
    Ok(Credentials {
        username: username.to_owned(),
        password: password.to_owned(),
    })
}

fn create_first_session(
    state: &Auth,
    username: &str,
    password_hash: &str,
) -> rusqlite::Result<Option<String>> {
    let conn = state.lock_db();
    if !users::create_first_with_password(&conn, username, password_hash)? {
        return Ok(None);
    }
    sessions::create(&conn, conn.last_insert_rowid(), now()).map(Some)
}

fn start_session(state: &Auth, user_id: i64) -> rusqlite::Result<String> {
    sessions::create(&state.lock_db(), user_id, now())
}

fn end_session(state: &Auth, headers: &HeaderMap) -> rusqlite::Result<()> {
    let conn = state.lock_db();
    let Some(Identity::Session { token, .. }) = identity::session_identity(&conn, headers, now())?
    else {
        return Ok(());
    };
    sessions::delete(&conn, &token)
}

fn find_user(state: &Auth, username: &str) -> rusqlite::Result<Option<User>> {
    users::find_by_username(&state.lock_db(), username)
}

async fn run_hashing<T, F>(state: &Auth, work: F) -> Result<T, ServerError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let permit = state.hashing.clone().acquire_owned().await?;
    Ok(spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?)
}

async fn hash_password(state: &Auth, password: String) -> Result<String, ServerError> {
    run_hashing(state, move || password::hash(&password)).await
}

async fn verify_password(
    state: &Auth,
    password: String,
    hash: String,
) -> Result<bool, ServerError> {
    run_hashing(state, move || password::verify(&password, &hash)).await
}

async fn authenticate(state: &Auth, credentials: Credentials) -> Result<Option<User>, ServerError> {
    let user = find_user(state, &credentials.username)?;
    let candidate = user.and_then(|user| Some((user.password_hash.clone()?, user)));
    let Some((hash, user)) = candidate else {
        verify_password(state, credentials.password, state.dummy_hash.to_string()).await?;
        return Ok(None);
    };
    let verified = verify_password(state, credentials.password, hash).await?;
    Ok(verified.then_some(user))
}

async fn setup_form(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    if !setup_is_open(&state)? {
        return Ok(not_found());
    }
    Ok(pages::secured(pages::setup_page(None, "")))
}

async fn setup_submit(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    if !setup_is_open(&state)? {
        return Ok(not_found());
    }
    let credentials = match setup_credentials(&state, &fields) {
        Ok(credentials) => credentials,
        Err(rejection) => {
            let username = field(&fields, "username").trim();
            let page = pages::secured(pages::setup_page(Some(rejection.message()), username));
            return Ok((StatusCode::BAD_REQUEST, page).into_response());
        }
    };
    let password_hash = hash_password(&state, credentials.password).await?;
    let Some(token) = create_first_session(&state, &credentials.username, &password_hash)? else {
        return Ok(not_found());
    };
    identity::clear_setup_code(&state.setup_code);
    Ok(signed_in(&token))
}

async fn login_form(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    Ok(pages::secured(pages::login_page(None)))
}

async fn login_submit(
    State(state): State<Auth>,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    let credentials = Credentials {
        username: field(&fields, "username").trim().to_owned(),
        password: field(&fields, "password").to_owned(),
    };
    let Some(user) = authenticate(&state, credentials).await? else {
        let page = pages::secured(pages::login_page(Some(LOGIN_FAILED)));
        return Ok((StatusCode::UNAUTHORIZED, page).into_response());
    };
    let token = start_session(&state, user.id)?;
    Ok(signed_in(&token))
}

async fn logout(State(state): State<Auth>, headers: HeaderMap) -> Result<Response, ServerError> {
    end_session(&state, &headers)?;
    Ok((
        [(header::SET_COOKIE, cookies::clear_session())],
        [(CLEAR_SITE_DATA, "\"storage\", \"cache\"")],
        Redirect::to("/login"),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::password_policy::PasswordProblem;
    use crate::{CurrentUser, MIGRATIONS, PAGE_CSP};
    use axum::body::{Body, to_bytes};
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::Request;
    use axum::http::header::{
        CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HOST, LOCATION, ORIGIN,
        SET_COOKIE,
    };
    use axum::http::request::Builder;
    use axum::response::Html;
    use tower::ServiceExt;

    const TRUSTED_PEER: &str = "10.0.0.1:4000";
    const OTHER_PEER: &str = "192.0.2.7:4000";
    const SETUP_CODE: &str = "ABCD2345";
    const VALID_PASSWORD: &str = "correct-horse-battery";
    const FORM: &str = "application/x-www-form-urlencoded";
    const SESSION_PREFIX: &str = "__Host-session=";

    struct Reply {
        status: StatusCode,
        headers: HeaderMap,
        body: String,
    }

    impl Reply {
        fn header(&self, name: HeaderName) -> Option<&str> {
            self.headers.get(name)?.to_str().ok()
        }

        fn location(&self) -> Option<&str> {
            self.header(LOCATION)
        }

        fn set_cookie(&self) -> Option<&str> {
            self.header(SET_COOKIE)
        }

        fn session_cookie(&self) -> String {
            let set_cookie = self.set_cookie().expect("reply has no Set-Cookie");
            let pair = set_cookie.split(';').next().unwrap();
            assert!(pair.starts_with(SESSION_PREFIX), "unexpected cookie {pair}");
            pair.to_owned()
        }
    }

    fn test_db() -> Arc<Mutex<Connection>> {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        Arc::new(Mutex::new(conn))
    }

    async fn test_home(current: CurrentUser) -> Html<String> {
        let logout_form = if current.can_log_out {
            r#"<form method="post" action="/logout"></form>"#
        } else {
            ""
        };
        Html(format!("<p>{}</p>{logout_form}", current.username))
    }

    fn test_router(auth: &Auth) -> Router {
        auth.protect(
            Router::new()
                .route("/", get(test_home))
                .with_state(auth.clone()),
        )
    }

    fn open_router(auth: &Auth) -> Router {
        auth.protect(Router::new().route("/open", get(|| async { "open" })))
    }

    fn trusted_proxy_ip() -> IpAddr {
        TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip()
    }

    struct TestApp {
        state: Auth,
        router: Router,
    }

    impl TestApp {
        fn new(setup_code: Option<&str>) -> Self {
            Self::with_proxies(Vec::new(), setup_code)
        }

        fn forward_auth() -> Self {
            Self::with_proxies(vec![trusted_proxy_ip()], None)
        }

        fn with_proxies(trusted: Vec<IpAddr>, setup_code: Option<&str>) -> Self {
            let state = Auth::with_setup_code(test_db(), trusted, setup_code.map(str::to_owned));
            Self {
                router: test_router(&state),
                state,
            }
        }

        fn awaiting_setup() -> Self {
            Self::new(Some(SETUP_CODE))
        }

        async fn send(&self, builder: Builder, body: &str) -> Reply {
            let request = builder.body(Body::from(body.to_owned())).unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let bytes = to_bytes(body, usize::MAX).await.unwrap();
            Reply {
                status: parts.status,
                headers: parts.headers,
                body: String::from_utf8(bytes.to_vec()).unwrap(),
            }
        }

        fn count(&self, table: &str) -> i64 {
            self.state
                .lock_db()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        }

        fn user_count(&self) -> i64 {
            self.count("users")
        }

        fn session_count(&self) -> i64 {
            self.count("sessions")
        }

        fn add_user_with_password(&self, username: &str, password: &str) {
            let hash = password::hash(password);
            let conn = self.state.lock_db();
            let user = users::find_or_create_passwordless(&conn, username).unwrap();
            conn.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                rusqlite::params![hash, user.id],
            )
            .unwrap();
        }

        fn add_passwordless_user(&self, username: &str) {
            users::find_or_create_passwordless(&self.state.lock_db(), username).unwrap();
        }

        fn session_cookie_for(&self, username: &str) -> String {
            let conn = self.state.lock_db();
            let user = users::find_or_create_passwordless(&conn, username).unwrap();
            let token = sessions::create(&conn, user.id, now()).unwrap();
            format!("{SESSION_PREFIX}{token}")
        }

        fn password_hash_of(&self, username: &str) -> Option<String> {
            let user = find_user(&self.state, username).unwrap().unwrap();
            user.password_hash
        }
    }

    fn connect_info(peer: &str) -> ConnectInfo<SocketAddr> {
        ConnectInfo(peer.parse().unwrap())
    }

    fn get_request(uri: &str) -> Builder {
        Request::builder()
            .method("GET")
            .uri(uri)
            .extension(connect_info(OTHER_PEER))
    }

    fn post_request(uri: &str) -> Builder {
        bare_post_request(uri).header("sec-fetch-site", "same-origin")
    }

    fn bare_post_request(uri: &str) -> Builder {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(CONTENT_TYPE, FORM)
            .extension(connect_info(OTHER_PEER))
    }

    fn from_trusted_proxy(builder: Builder) -> Builder {
        builder.extension(connect_info(TRUSTED_PEER))
    }

    fn with_cookie(builder: Builder, cookie: &str) -> Builder {
        builder.header(COOKIE, cookie)
    }

    fn with_remote_user(builder: Builder, username: &str) -> Builder {
        builder.header("remote-user", username)
    }

    fn with_remote_user_values(builder: Builder, values: &[&[u8]]) -> Builder {
        values.iter().fold(builder, |builder, value| {
            builder.header("remote-user", HeaderValue::from_bytes(value).unwrap())
        })
    }

    fn setup_body(username: &str, password: &str, confirmation: &str, code: &str) -> String {
        format!(
            "username={username}&password={password}&password_confirmation={confirmation}&setup_code={code}"
        )
    }

    fn login_body(username: &str, password: &str) -> String {
        format!("username={username}&password={password}")
    }

    async fn forward_auth_get(app: &TestApp, uri: &str, username: &str) -> Reply {
        let builder = with_remote_user(from_trusted_proxy(get_request(uri)), username);
        app.send(builder, "").await
    }

    async fn setup_as(app: &TestApp, username: &str) -> Reply {
        let body = setup_body(username, VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE);
        app.send(post_request("/setup"), &body).await
    }

    fn assert_redirect(reply: &Reply, location: &str) {
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(reply.location(), Some(location));
    }

    fn assert_rejected(reply: &Reply, context: &str) {
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{context}");
        assert!(reply.body.is_empty(), "{context}");
        assert!(
            reply.headers.keys().all(|name| name == CONTENT_LENGTH),
            "{context}"
        );
    }

    #[tokio::test]
    async fn home_redirects_to_setup_when_there_are_no_users() {
        let app = TestApp::awaiting_setup();
        let reply = app.send(get_request("/"), "").await;
        assert_redirect(&reply, "/setup");
    }

    #[tokio::test]
    async fn home_redirects_to_login_when_users_exist() {
        let app = TestApp::awaiting_setup();
        app.session_cookie_for("alice");
        let reply = app.send(get_request("/"), "").await;
        assert_redirect(&reply, "/login");
    }

    #[tokio::test]
    async fn home_redirects_to_login_for_unknown_session_cookie() {
        let app = TestApp::new(None);
        app.session_cookie_for("alice");
        let builder = with_cookie(get_request("/"), "__Host-session=nonsense");
        let reply = app.send(builder, "").await;
        assert_redirect(&reply, "/login");
    }

    #[tokio::test]
    async fn home_shows_username_and_logout_form_for_session() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        let reply = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("alice"));
        assert!(reply.body.contains("/logout"));
    }

    fn assert_secured_page(reply: &Reply) {
        assert_eq!(reply.header(CONTENT_SECURITY_POLICY), Some(PAGE_CSP));
        let link = format!(r#"<link rel="stylesheet" href="{}">"#, ui::style_href());
        assert!(reply.body.contains(&link));
        assert!(!reply.body.contains("<script"));
        assert!(!reply.body.contains("<style"));
        assert!(!reply.body.contains("style="));
        ui::assert_contract(&reply.body);
    }

    #[tokio::test]
    async fn setup_form_is_shown_while_no_users_exist() {
        let app = TestApp::awaiting_setup();
        let reply = app.send(get_request("/setup"), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains(r#"name="setup_code""#));
        assert_secured_page(&reply);
    }

    #[tokio::test]
    async fn setup_error_rerender_is_secured() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, "different", SETUP_CODE);
        let reply = app.send(post_request("/setup"), &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(reply.body.contains(SETUP_FAILED));
        assert_secured_page(&reply);
    }

    #[tokio::test]
    async fn setup_submit_is_still_guarded_by_same_origin() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE);
        let builder = bare_post_request("/setup").header("sec-fetch-site", "cross-site");
        let reply = app.send(builder, &body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_is_not_found_without_setup_code() {
        let app = TestApp::new(None);
        let form = app.send(get_request("/setup"), "").await;
        let submit = setup_as(&app, "alice").await;
        assert_eq!(form.status, StatusCode::NOT_FOUND);
        assert_eq!(submit.status, StatusCode::NOT_FOUND);
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_creates_first_user_and_signs_in() {
        let app = TestApp::awaiting_setup();
        let reply = setup_as(&app, "alice").await;
        assert_redirect(&reply, "/");
        let token = &reply.session_cookie()[SESSION_PREFIX.len()..];
        assert_eq!(
            reply.set_cookie(),
            Some(cookies::set_session(token).as_str())
        );
        assert_eq!(app.user_count(), 1);
        assert_eq!(app.session_count(), 1);
        let hash = app.password_hash_of("alice").unwrap();
        assert!(password::verify(VALID_PASSWORD, &hash));
        let cookie = reply.session_cookie();
        let home = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_eq!(home.status, StatusCode::OK);
        assert!(home.body.contains("alice"));
    }

    #[tokio::test]
    async fn setup_is_closed_after_first_user() {
        let app = TestApp::awaiting_setup();
        setup_as(&app, "alice").await;
        let form = app.send(get_request("/setup"), "").await;
        let submit = setup_as(&app, "bob").await;
        assert_eq!(form.status, StatusCode::NOT_FOUND);
        assert_eq!(submit.status, StatusCode::NOT_FOUND);
        assert_eq!(app.user_count(), 1);
        assert!(!app.state.setup_code_is_set());
    }

    #[tokio::test]
    async fn setup_accepts_lowercase_code_and_trims_username() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("%20alice%20", VALID_PASSWORD, VALID_PASSWORD, "abcd2345");
        let reply = app.send(post_request("/setup"), &body).await;
        assert_redirect(&reply, "/");
        assert!(app.password_hash_of("alice").is_some());
    }

    #[tokio::test]
    async fn setup_with_wrong_code_creates_no_user() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, "ZZZZ2222");
        let reply = app.send(post_request("/setup"), &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(reply.body.contains(SETUP_FAILED));
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
        let retry = setup_as(&app, "alice").await;
        assert_redirect(&retry, "/");
    }

    #[tokio::test]
    async fn setup_with_mismatched_passwords_creates_no_user() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, "different", SETUP_CODE);
        let reply = app.send(post_request("/setup"), &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(reply.body.contains(SETUP_FAILED));
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_with_empty_fields_creates_no_user() {
        let app = TestApp::awaiting_setup();
        let bodies = [
            setup_body("", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
            setup_body("%20%20", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
            setup_body("alice", "", "", SETUP_CODE),
            setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, ""),
            "username=alice".to_owned(),
            String::new(),
        ];
        for body in bodies {
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
            assert!(reply.body.contains(SETUP_FAILED));
        }
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_with_a_weak_password_names_the_broken_rule_and_creates_no_user() {
        let app = TestApp::awaiting_setup();
        let cases = [
            ("alice", "abc1234", PasswordProblem::TooShort),
            ("alice", "xALICEx-horse", PasswordProblem::ContainsUsername),
            (
                "%20alice%20",
                "xALICEx-horse",
                PasswordProblem::ContainsUsername,
            ),
            ("alice", "iloveyou", PasswordProblem::Common),
        ];
        for (username, password, problem) in cases {
            let body = setup_body(username, password, password, SETUP_CODE);
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{password}");
            assert!(reply.body.contains(problem.message()), "{password}");
            assert!(!reply.body.contains(password), "{password}");
            assert!(!reply.body.contains(SETUP_CODE), "{password}");
            assert!(reply.set_cookie().is_none(), "{password}");
            assert_secured_page(&reply);
        }
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
        assert!(app.state.setup_code_is_set());
        let retry = setup_as(&app, "alice").await;
        assert_redirect(&retry, "/");
    }

    #[tokio::test]
    async fn setup_failures_before_the_password_rules_keep_the_generic_message() {
        let app = TestApp::awaiting_setup();
        let policy_problems = [
            PasswordProblem::TooShort,
            PasswordProblem::ContainsUsername,
            PasswordProblem::Common,
        ];
        let bodies = [
            setup_body("alice", "password", "password", "ZZZZ2222"),
            setup_body("alice", "password", "different", SETUP_CODE),
            setup_body("", "password", "password", SETUP_CODE),
        ];
        for body in bodies {
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
            assert!(reply.body.contains(SETUP_FAILED), "body: {body}");
            for problem in &policy_problems {
                assert!(!reply.body.contains(problem.message()), "body: {body}");
            }
        }
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_rejections_keep_the_escaped_username_in_the_form() {
        let app = TestApp::awaiting_setup();
        let bodies = [
            setup_body("a%22b%3C", "abc1234", "abc1234", SETUP_CODE),
            setup_body("a%22b%3C", VALID_PASSWORD, "different", SETUP_CODE),
        ];
        for body in bodies {
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
            assert!(
                reply.body.contains(r#"value="a&quot;b&lt;""#),
                "body: {body}"
            );
        }
    }

    #[tokio::test]
    async fn setup_stores_the_password_without_changing_its_case() {
        let app = TestApp::awaiting_setup();
        let password = "Correct-Horse-Battery";
        let body = setup_body("alice", password, password, SETUP_CODE);
        let reply = app.send(post_request("/setup"), &body).await;
        assert_redirect(&reply, "/");
        let lowercase = login_body("alice", &password.to_lowercase());
        let wrong_case = app.send(post_request("/login"), &lowercase).await;
        assert_eq!(wrong_case.status, StatusCode::UNAUTHORIZED);
        let exact = app
            .send(post_request("/login"), &login_body("alice", password))
            .await;
        assert_redirect(&exact, "/");
    }

    #[tokio::test]
    async fn login_form_is_shown_to_visitors() {
        let app = TestApp::new(None);
        let reply = app.send(get_request("/login"), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains(r#"action="/login""#));
        assert_secured_page(&reply);
    }

    #[tokio::test]
    async fn login_error_rerender_is_secured() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let reply = app
            .send(post_request("/login"), &login_body("alice", "wrong"))
            .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains(LOGIN_FAILED));
        assert_secured_page(&reply);
    }

    #[tokio::test]
    async fn login_form_redirects_when_signed_in() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        let reply = app
            .send(with_cookie(get_request("/login"), &cookie), "")
            .await;
        assert_redirect(&reply, "/");
    }

    #[tokio::test]
    async fn login_with_correct_password_signs_in() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let body = login_body("%20alice%20", VALID_PASSWORD);
        let reply = app.send(post_request("/login"), &body).await;
        assert_redirect(&reply, "/");
        assert_eq!(app.session_count(), 1);
        let cookie = reply.session_cookie();
        let home = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_eq!(home.status, StatusCode::OK);
        assert!(home.body.contains("alice"));
    }

    #[tokio::test]
    async fn login_failures_look_identical() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", "secret");
        app.add_passwordless_user("bob");
        let attempts = [
            login_body("alice", "wrong"),
            login_body("nobody", "secret"),
            login_body("bob", "secret"),
            login_body("", ""),
            String::new(),
        ];
        let mut replies = Vec::new();
        for attempt in &attempts {
            replies.push(app.send(post_request("/login"), attempt).await);
        }
        for reply in &replies {
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
            assert_eq!(reply.body, replies[0].body);
            assert!(reply.body.contains(LOGIN_FAILED));
            assert!(reply.set_cookie().is_none());
        }
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn logout_invalidates_the_session() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let login = app
            .send(post_request("/login"), &login_body("alice", VALID_PASSWORD))
            .await;
        let cookie = login.session_cookie();
        let reply = app
            .send(with_cookie(post_request("/logout"), &cookie), "")
            .await;
        assert_redirect(&reply, "/login");
        assert_eq!(reply.set_cookie(), Some(cookies::clear_session().as_str()));
        assert_eq!(
            reply.header(CLEAR_SITE_DATA),
            Some("\"storage\", \"cache\"")
        );
        assert_eq!(app.session_count(), 0);
        let home = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_redirect(&home, "/login");
    }

    #[tokio::test]
    async fn logout_without_session_redirects_and_clears_cookie() {
        let app = TestApp::new(None);
        let reply = app.send(post_request("/logout"), "").await;
        assert_redirect(&reply, "/login");
        assert_eq!(reply.set_cookie(), Some(cookies::clear_session().as_str()));
        assert_eq!(
            reply.header(CLEAR_SITE_DATA),
            Some("\"storage\", \"cache\"")
        );
    }

    #[tokio::test]
    async fn only_logout_sends_clear_site_data() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let login = app
            .send(post_request("/login"), &login_body("alice", VALID_PASSWORD))
            .await;
        assert_eq!(login.header(CLEAR_SITE_DATA), None);
        let form = app.send(get_request("/login"), "").await;
        assert_eq!(form.header(CLEAR_SITE_DATA), None);
    }

    #[tokio::test]
    async fn logout_keeps_other_sessions() {
        let app = TestApp::new(None);
        let first = app.session_cookie_for("alice");
        let second = app.session_cookie_for("alice");
        app.send(with_cookie(post_request("/logout"), &first), "")
            .await;
        let home = app.send(with_cookie(get_request("/"), &second), "").await;
        assert_eq!(home.status, StatusCode::OK);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn forward_auth_creates_passwordless_user_without_logout_form() {
        let app = TestApp::forward_auth();
        let reply = forward_auth_get(&app, "/", "  alice ").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("alice"));
        assert!(!reply.body.contains("/logout"));
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.user_count(), 1);
        assert_eq!(app.session_count(), 0);
        assert_eq!(app.password_hash_of("alice"), None);
    }

    #[tokio::test]
    async fn forward_auth_reuses_existing_user() {
        let app = TestApp::forward_auth();
        app.add_user_with_password("alice", "secret");
        let reply = forward_auth_get(&app, "/", "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(app.user_count(), 1);
        assert!(app.password_hash_of("alice").is_some());
    }

    #[tokio::test]
    async fn forward_auth_takes_priority_over_session_cookie() {
        let app = TestApp::forward_auth();
        let cookie = app.session_cookie_for("alice");
        let builder = with_cookie(from_trusted_proxy(get_request("/")), &cookie);
        let reply = app.send(with_remote_user(builder, "bob"), "").await;
        assert!(reply.body.contains("bob"));
        assert!(!reply.body.contains("/logout"));
    }

    #[tokio::test]
    async fn forward_auth_accepts_ipv4_mapped_ipv6_peer() {
        let app = TestApp::forward_auth();
        let request = get_request("/").extension(connect_info("[::ffff:10.0.0.1]:4000"));
        let reply = app.send(with_remote_user(request, "alice"), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("alice"));
    }

    #[tokio::test]
    async fn forward_auth_does_not_mount_password_routes() {
        let app = TestApp::forward_auth();
        for uri in ["/login", "/setup"] {
            let reply = forward_auth_get(&app, uri, "alice").await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "GET {uri}");
        }
        for uri in ["/login", "/setup", "/logout"] {
            let builder = with_remote_user(from_trusted_proxy(post_request(uri)), "alice");
            let reply = app.send(builder, "").await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "POST {uri}");
            assert!(reply.set_cookie().is_none(), "POST {uri}");
        }
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn forward_auth_rejects_untrusted_peer_on_every_route() {
        let app = TestApp::forward_auth();
        for uri in ["/", "/login", "/setup", "/logout", "/nowhere"] {
            let builder = with_remote_user(get_request(uri), "alice");
            assert_rejected(&app.send(builder, "").await, &format!("GET {uri}"));
        }
        for uri in ["/login", "/setup", "/logout", "/nowhere"] {
            let builder = with_remote_user(post_request(uri), "alice");
            assert_rejected(&app.send(builder, "").await, &format!("POST {uri}"));
        }
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn forward_auth_rejects_trusted_peer_without_a_usable_remote_user() {
        let app = TestApp::forward_auth();
        let unusable: [&[&[u8]]; 6] = [
            &[],
            &[b""],
            &[b"   "],
            &[b"alice", b"bob"],
            &[b"alice", b"alice"],
            &[&[0xff, 0xfe]],
        ];
        for values in unusable {
            let builder = with_remote_user_values(from_trusted_proxy(get_request("/")), values);
            let reply = app.send(builder, "").await;
            assert_rejected(&reply, &format!("{values:?}"));
        }
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn forward_auth_rejects_session_cookie_without_remote_user() {
        let app = TestApp::forward_auth();
        let cookie = app.session_cookie_for("alice");
        let home = with_cookie(from_trusted_proxy(get_request("/")), &cookie);
        let logout = with_cookie(from_trusted_proxy(post_request("/logout")), &cookie);
        assert_rejected(&app.send(home, "").await, "GET /");
        assert_rejected(&app.send(logout, "").await, "POST /logout");
        assert_eq!(app.user_count(), 1);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn forward_auth_rejects_untrusted_login_with_correct_password() {
        let app = TestApp::forward_auth();
        app.add_user_with_password("alice", "secret");
        let body = login_body("alice", "secret");
        let reply = app.send(post_request("/login"), &body).await;
        assert_rejected(&reply, "POST /login");
        assert_eq!(app.user_count(), 1);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn forward_auth_rejects_untrusted_setup_with_a_valid_setup_code() {
        let app = TestApp::with_proxies(vec![trusted_proxy_ip()], Some(SETUP_CODE));
        let reply = setup_as(&app, "alice").await;
        assert_rejected(&reply, "POST /setup");
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn password_mode_ignores_remote_user_from_any_peer() {
        let app = TestApp::awaiting_setup();
        for peer in [OTHER_PEER, TRUSTED_PEER] {
            let request = get_request("/").extension(connect_info(peer));
            let reply = app.send(with_remote_user(request, "alice"), "").await;
            assert_redirect(&reply, "/setup");
        }
        assert_eq!(app.user_count(), 0);
        assert!(app.state.setup_code_is_set());
    }

    #[tokio::test]
    async fn password_mode_remote_user_cannot_impersonate_existing_user() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", "secret");
        for peer in [OTHER_PEER, TRUSTED_PEER] {
            let request = get_request("/").extension(connect_info(peer));
            let reply = app.send(with_remote_user(request, "alice"), "").await;
            assert_redirect(&reply, "/login");
        }
        assert_eq!(app.user_count(), 1);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn cross_site_posts_are_forbidden_without_side_effects() {
        let app = TestApp::awaiting_setup();
        for site in ["cross-site", "same-site", ""] {
            let bodies = [
                (
                    "/setup",
                    setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
                ),
                ("/login", login_body("alice", "secret")),
                ("/logout", String::new()),
            ];
            for (uri, body) in bodies {
                let builder = bare_post_request(uri).header("sec-fetch-site", site);
                let reply = app.send(builder, &body).await;
                assert_eq!(reply.status, StatusCode::FORBIDDEN, "{uri} from {site:?}");
            }
        }
        assert_eq!(app.user_count(), 0);
        assert!(app.state.setup_code_is_set());
    }

    #[tokio::test]
    async fn cross_site_post_is_rejected_before_the_body_is_read() {
        let app = TestApp::new(None);
        let builder = Request::builder()
            .method("POST")
            .uri("/login")
            .header("sec-fetch-site", "cross-site")
            .extension(connect_info(OTHER_PEER));
        let reply = app.send(builder, "not a form").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn same_origin_and_none_are_allowed() {
        let app = TestApp::new(None);
        for site in ["same-origin", "none"] {
            let builder = bare_post_request("/logout").header("sec-fetch-site", site);
            let reply = app.send(builder, "").await;
            assert_redirect(&reply, "/login");
        }
    }

    #[tokio::test]
    async fn post_without_fetch_metadata_or_origin_is_forbidden() {
        let app = TestApp::new(None);
        for uri in ["/login", "/logout"] {
            let reply = app.send(bare_post_request(uri), "").await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{uri}");
        }
    }

    #[tokio::test]
    async fn origin_mismatching_host_is_forbidden_without_fetch_metadata() {
        let app = TestApp::new(None);
        for origin in ["https://evil.example", "http://evil.example", "null"] {
            let builder = bare_post_request("/logout")
                .header(HOST, "app.test")
                .header(ORIGIN, origin);
            let reply = app.send(builder, "").await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "origin {origin}");
        }
    }

    #[tokio::test]
    async fn origin_matching_host_ignores_case() {
        let app = TestApp::new(None);
        let builder = bare_post_request("/logout")
            .header(HOST, "Example.com:3000")
            .header(ORIGIN, "http://example.com:3000");
        let reply = app.send(builder, "").await;
        assert_redirect(&reply, "/login");
    }

    #[tokio::test]
    async fn origin_matching_host_is_allowed_without_fetch_metadata() {
        let app = TestApp::new(None);
        for origin in ["http://app.test", "https://app.test"] {
            let builder = bare_post_request("/logout")
                .header(HOST, "app.test")
                .header(ORIGIN, origin);
            let reply = app.send(builder, "").await;
            assert_redirect(&reply, "/login");
        }
    }

    #[tokio::test]
    async fn any_cross_site_value_among_several_headers_is_forbidden() {
        let app = TestApp::new(None);
        let builder = bare_post_request("/logout")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-site", "cross-site");
        let reply = app.send(builder, "").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn cross_site_get_is_allowed() {
        let app = TestApp::new(None);
        let builder = get_request("/login").header("sec-fetch-site", "cross-site");
        let reply = app.send(builder, "").await;
        assert_eq!(reply.status, StatusCode::OK);
    }

    #[tokio::test]
    async fn unknown_routes_and_methods_are_rejected() {
        let app = TestApp::new(None);
        let missing = app.send(get_request("/nowhere"), "").await;
        let wrong_method = app.send(get_request("/logout"), "").await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
        assert_eq!(wrong_method.status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn hashing_permit_is_held_while_work_runs() {
        let state = Auth {
            hashing: Arc::new(Semaphore::new(1)),
            ..Auth::with_setup_code(test_db(), Vec::new(), None)
        };
        let hashing = state.hashing.clone();
        let permits_during_work = run_hashing(&state, move || hashing.available_permits())
            .await
            .ok()
            .expect("hashing work failed");
        assert_eq!(permits_during_work, 0);
        assert_eq!(state.hashing.available_permits(), 1);
    }

    #[tokio::test]
    async fn database_failure_returns_plain_500() {
        let app = TestApp::new(None);
        app.state
            .lock_db()
            .execute_batch("DROP TABLE sessions; DROP TABLE users;")
            .unwrap();
        let reply = app.send(get_request("/login"), "").await;
        assert_eq!(reply.status, StatusCode::OK);
        let home = app.send(get_request("/"), "").await;
        assert_eq!(home.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(home.body, "internal server error");
    }

    #[test]
    fn new_generates_setup_code_when_no_users_exist() {
        let auth = Auth::new(test_db(), Vec::new()).unwrap();
        assert!(auth.setup_code_is_set());
    }

    #[test]
    fn new_in_forward_auth_mode_never_generates_a_setup_code() {
        let auth = Auth::new(test_db(), vec![trusted_proxy_ip()]).unwrap();
        assert!(!auth.setup_code_is_set());
    }

    #[test]
    fn new_has_no_setup_code_when_users_exist() {
        let db = test_db();
        users::find_or_create_passwordless(&lock_ignoring_poison(&db), "alice").unwrap();
        let auth = Auth::new(db, Vec::new()).unwrap();
        assert!(!auth.setup_code_is_set());
    }

    #[tokio::test]
    async fn mock_connect_info_is_accepted_by_current_user() {
        let app = TestApp::new(None);
        let router = app
            .router
            .clone()
            .layer(MockConnectInfo(OTHER_PEER.parse::<SocketAddr>().unwrap()));
        let request = Request::builder().uri("/").body(Body::empty()).unwrap();
        let response = router.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(LOCATION).unwrap(), "/setup");
    }

    #[tokio::test]
    async fn missing_connect_info_is_a_server_error() {
        let app = TestApp::new(None);
        let request = Request::builder().uri("/").body(Body::empty()).unwrap();
        let response = app.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn forward_auth_without_connect_info_is_a_server_error() {
        let app = TestApp::forward_auth();
        let request = Request::builder().uri("/open").body(Body::empty()).unwrap();
        let response = open_router(&app.state).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn password_mode_without_connect_info_passes_through() {
        let app = TestApp::new(None);
        let request = Request::builder().uri("/open").body(Body::empty()).unwrap();
        let response = open_router(&app.state).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn mode_line_names_password_mode_without_trusted_proxies() {
        assert_eq!(mode_line(&[]), "auth mode: password");
    }

    #[test]
    fn mode_line_names_forward_auth_mode_with_one_trusted_proxy() {
        assert_eq!(
            mode_line(&[trusted_proxy_ip()]),
            "auth mode: forward-auth (trusted proxies: 10.0.0.1)"
        );
    }

    #[test]
    fn mode_line_lists_trusted_proxies_in_config_order() {
        let proxies: [IpAddr; 2] = ["10.0.0.1", "::1"].map(|text| text.parse().unwrap());
        let reversed = [proxies[1], proxies[0]];
        assert_eq!(
            mode_line(&proxies),
            "auth mode: forward-auth (trusted proxies: 10.0.0.1, ::1)"
        );
        assert_eq!(
            mode_line(&reversed),
            "auth mode: forward-auth (trusted proxies: ::1, 10.0.0.1)"
        );
    }
}
