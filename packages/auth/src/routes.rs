use crate::account;
use crate::audit::{Audit, Event, Reason, TempRejection};
use crate::authz;
use crate::forward_auth;
use crate::identity::{self, Identity};
use crate::password_policy::{PasswordProblem, check_new_password};
use crate::sessions::NewSession;
use crate::throttle::{CAPACITY, Room, Throttle, throttle_key};
use crate::users::{self, User};
use crate::{PageShell, cookies, device, pages, password, sessions, setup_code};
use crate::{admin, admin_status};
use axum::extract::{ConnectInfo, Request, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{MethodRouter, get, post};
use axum::{Form, Router};
use rusqlite::Connection;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{AcquireError, Semaphore};
use tokio::task::{JoinError, spawn_blocking};
use ui::{Lang, Text};

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const CLEAR_SITE_DATA: HeaderName = HeaderName::from_static("clear-site-data");
const DUMMY_PASSWORD: &str = "auth dummy password";
const LOGIN_FAILED: Text = Text {
    en: "Wrong username or password",
    zh: "使用者名稱或密碼錯誤",
};
const TEMP_PASSWORD_REJECTED: Text = Text {
    en: "The temporary password no longer works. Ask an admin for a new one.",
    zh: "臨時密碼已失效，請 admin 重新產生。",
};
const SETUP_FAILED: Text = Text {
    en: "Could not create the user. Check every field and the setup code.",
    zh: "無法建立使用者，請確認所有欄位與 setup code 都正確",
};
const SETUP_PATH: &str = "/setup";
const SETUP_KEY: u64 = 0;

pub(crate) type FormFields = HashMap<String, String>;
type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Clone)]
pub struct Auth {
    db: Arc<Mutex<Connection>>,
    setup_code: Arc<Mutex<Option<String>>>,
    trusted_proxies: Arc<Vec<IpAddr>>,
    dummy_hash: Arc<String>,
    hashing: Arc<Semaphore>,
    pub(crate) login_throttle: Arc<Throttle>,
    setup_throttle: Arc<Throttle>,
    clock: Clock,
    audit: Audit,
    pub(crate) page: PageShell,
}

impl Auth {
    pub fn new(
        db: Arc<Mutex<Connection>>,
        trusted_proxies: Vec<IpAddr>,
        page: PageShell,
    ) -> rusqlite::Result<Self> {
        forge_log::log!("{}", mode_line(&trusted_proxies));
        let setup_code = initial_setup_code(&lock_ignoring_poison(&db), &trusted_proxies)?;
        Ok(Self::with_setup_code(db, trusted_proxies, setup_code, page))
    }

    fn with_setup_code(
        db: Arc<Mutex<Connection>>,
        trusted_proxies: Vec<IpAddr>,
        setup_code: Option<String>,
        page: PageShell,
    ) -> Self {
        Self {
            db,
            setup_code: Arc::new(Mutex::new(setup_code)),
            trusted_proxies: Arc::new(trusted_proxies),
            dummy_hash: Arc::new(password::hash(DUMMY_PASSWORD)),
            hashing: Arc::new(Semaphore::new(hashing_permits())),
            login_throttle: Arc::new(Throttle::new(CAPACITY)),
            setup_throttle: Arc::new(Throttle::new(1)),
            clock: Arc::new(Instant::now),
            audit: Audit::stderr(),
            page,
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
        let forward_auth = self.forward_auth_enabled();
        let admin =
            admin::router(authz::reauth_for_mode(forward_auth)).merge(admin_status::router());
        if forward_auth {
            return admin.with_state(self.clone());
        }
        password_routes().merge(admin).with_state(self.clone())
    }

    pub(crate) fn forward_auth_enabled(&self) -> bool {
        !self.trusted_proxies.is_empty()
    }

    pub(crate) fn trusted_proxies(&self) -> &[IpAddr] {
        &self.trusted_proxies
    }

    pub(crate) fn audit(&self) -> &Audit {
        &self.audit
    }

    pub(crate) fn now(&self) -> Instant {
        (self.clock)()
    }

    pub(crate) fn lock_db(&self) -> MutexGuard<'_, Connection> {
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

fn password_routes() -> Router<Auth> {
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
        .route("/account", get(account::show))
        .route(
            "/account/set-password",
            get(account::set_password_form).merge(same_origin_post(account::set_password)),
        )
        .route(
            "/account/password",
            same_origin_post(account::change_password),
        )
        .route(
            "/account/sessions/{id}/logout",
            same_origin_post(account::end_device),
        )
        .route(
            "/account/sessions/logout-others",
            same_origin_post(account::end_other_devices),
        )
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
    forge_log::log!("setup code: {code}");
    Ok(Some(code))
}

pub(crate) fn same_origin_post<H, T>(handler: H) -> MethodRouter<Auth>
where
    H: Handler<T, Auth>,
    T: 'static,
{
    post(handler).route_layer(middleware::from_fn(require_same_origin))
}

pub(crate) struct ServerError;

impl From<rusqlite::Error> for ServerError {
    fn from(error: rusqlite::Error) -> Self {
        forge_log::log!("database error: {error}");
        Self
    }
}

impl From<JoinError> for ServerError {
    fn from(error: JoinError) -> Self {
        forge_log::log!("background task error: {error}");
        Self
    }
}

impl From<AcquireError> for ServerError {
    fn from(error: AcquireError) -> Self {
        forge_log::log!("hashing semaphore error: {error}");
        Self
    }
}

fn hashing_permits() -> usize {
    thread::available_parallelism().map_or(1, |count| count.get())
}

pub(crate) fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, "internal server error").into_response()
    }
}

pub async fn require_same_origin(request: Request, next: Next) -> Response {
    if is_same_origin(request.headers()) {
        return next.run(request).await;
    }
    record_cross_origin(&request);
    StatusCode::FORBIDDEN.into_response()
}

fn record_cross_origin(request: &Request) {
    let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        return;
    };
    Audit::stderr().record(Event::access_denied(
        Reason::CrossOrigin,
        request.method(),
        request.uri().path(),
        peer.ip(),
    ));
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

pub(crate) enum Outcome {
    Succeeded(User),
    Refused,
    Failed { known: bool },
}

enum Start {
    Started(String),
    Failed,
    TempRejected(TempRejection),
}

enum SetupRejection {
    Invalid,
    WeakPassword(PasswordProblem),
}

impl SetupRejection {
    fn message(&self) -> Text {
        match self {
            Self::Invalid => SETUP_FAILED,
            Self::WeakPassword(problem) => problem.message(),
        }
    }
}

pub(crate) fn now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before 1970");
    elapsed.as_secs() as i64
}

pub(crate) fn field<'a>(fields: &'a FormFields, name: &str) -> &'a str {
    fields.get(name).map_or("", String::as_str)
}

pub(crate) fn not_found() -> Response {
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
        audit: &state.audit,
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
    device: &str,
) -> rusqlite::Result<Option<String>> {
    let conn = state.lock_db();
    if !users::create_first_with_password(&conn, username, password_hash)? {
        return Ok(None);
    }
    sessions::create(
        &conn,
        &NewSession {
            user_id: conn.last_insert_rowid(),
            verified_hash: password_hash,
            device,
            now: now(),
        },
    )
}

fn start_session(state: &Auth, user: &User, device: &str) -> rusqlite::Result<Start> {
    let Some(verified_hash) = user.password_hash.as_deref() else {
        return Ok(Start::Failed);
    };
    let new_session = NewSession {
        user_id: user.id,
        verified_hash,
        device,
        now: now(),
    };
    let conn = state.lock_db();
    if user.must_change_password {
        return start_with_temp_password(&conn, user, &new_session);
    }
    let token = sessions::create(&conn, &new_session)?;
    Ok(token.map_or(Start::Failed, Start::Started))
}

fn start_with_temp_password(
    conn: &Connection,
    user: &User,
    new_session: &NewSession,
) -> rusqlite::Result<Start> {
    let transaction = conn.unchecked_transaction()?;
    let consumed = users::consume_temp_password(
        &transaction,
        user.id,
        new_session.verified_hash,
        new_session.now,
    )?;
    if !consumed {
        let reason = temp_rejection(user, new_session.now);
        return Ok(Start::TempRejected(reason));
    }
    let Some(token) = sessions::create(&transaction, new_session)? else {
        return Ok(Start::Failed);
    };
    transaction.commit()?;
    Ok(Start::Started(token))
}

fn temp_rejection(user: &User, now: i64) -> TempRejection {
    match user.temp_password_expires_at {
        Some(expires_at) if expires_at <= now => TempRejection::Expired,
        _ => TempRejection::Used,
    }
}

fn end_session(state: &Auth, headers: &HeaderMap) -> rusqlite::Result<Option<String>> {
    let conn = state.lock_db();
    let Some(Identity::Session { token, user }) =
        identity::session_identity(&conn, headers, now())?
    else {
        return Ok(None);
    };
    sessions::delete(&conn, &token)?;
    Ok(Some(user.username))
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

pub(crate) async fn hash_password(state: &Auth, password: String) -> Result<String, ServerError> {
    run_hashing(state, move || password::hash(&password)).await
}

pub(crate) async fn verify_password(
    state: &Auth,
    password: String,
    hash: String,
) -> Result<bool, ServerError> {
    run_hashing(state, move || password::verify(&password, &hash)).await
}

pub(crate) async fn authenticate(
    state: &Auth,
    user: Option<User>,
    password: String,
) -> Result<Outcome, ServerError> {
    let known = user.is_some();
    let candidate = user.and_then(|user| Some((user.password_hash.clone()?, user)));
    let Some((hash, user)) = candidate else {
        verify_password(state, password, state.dummy_hash.to_string()).await?;
        return Ok(Outcome::Failed { known });
    };
    if !verify_password(state, password, hash).await? {
        return Ok(Outcome::Failed { known });
    }
    if user.is_disabled() {
        return Ok(Outcome::Refused);
    }
    Ok(Outcome::Succeeded(user))
}

pub(crate) fn retry_seconds(wait: Duration) -> u64 {
    wait.as_secs() + u64::from(wait.subsec_nanos() > 0)
}

pub(crate) fn wait_message(seconds: u64, lang: Lang) -> String {
    if seconds < 60 {
        return wait_seconds_message(seconds, lang);
    }
    wait_minutes_message(seconds.div_ceil(60), lang)
}

fn wait_seconds_message(seconds: u64, lang: Lang) -> String {
    match lang {
        Lang::En => format!("Too many attempts. Try again in {seconds} sec."),
        Lang::ZhHant => format!("嘗試次數過多，請在 {seconds} 秒後再試"),
    }
}

fn wait_minutes_message(minutes: u64, lang: Lang) -> String {
    match lang {
        Lang::En => format!("Too many attempts. Try again in {minutes} min."),
        Lang::ZhHant => format!("嘗試次數過多，請在 {minutes} 分鐘後再試"),
    }
}

fn too_many_attempts(seconds: u64, page: Html<String>) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, seconds.to_string())],
        pages::secured(page),
    )
        .into_response()
}

fn setup_denied(state: &Auth, reason: Reason, method: &Method, peer: SocketAddr) {
    state
        .audit
        .record(Event::access_denied(reason, method, SETUP_PATH, peer.ip()));
}

fn setup_closed(state: &Auth, method: &Method, peer: SocketAddr) -> Response {
    setup_denied(state, Reason::SetupClosed, method, peer);
    not_found()
}

struct SetupAttempt<'a> {
    username: &'a str,
    peer: SocketAddr,
    lang: Lang,
}

fn setup_throttled(state: &Auth, attempt: &SetupAttempt, wait: Duration) -> Response {
    setup_denied(state, Reason::SetupThrottled, &Method::POST, attempt.peer);
    let seconds = retry_seconds(wait);
    let message = wait_message(seconds, attempt.lang);
    let page = pages::setup_page(Some(&message), attempt.username, attempt.lang);
    too_many_attempts(seconds, page)
}

fn setup_bad_request(message: Text, attempt: &SetupAttempt) -> Response {
    let alert = Some(message.get(attempt.lang));
    let page = pages::secured(pages::setup_page(alert, attempt.username, attempt.lang));
    (StatusCode::BAD_REQUEST, page).into_response()
}

fn setup_rejected(state: &Auth, attempt: &SetupAttempt) -> Response {
    setup_denied(state, Reason::SetupRejected, &Method::POST, attempt.peer);
    setup_bad_request(SETUP_FAILED, attempt)
}

async fn setup_form(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    lang: Lang,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    if !setup_is_open(&state)? {
        return Ok(setup_closed(&state, &Method::GET, peer));
    }
    Ok(pages::secured(pages::setup_page(None, "", lang)))
}

async fn setup_submit(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    lang: Lang,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    if !setup_is_open(&state)? {
        return Ok(setup_closed(&state, &Method::POST, peer));
    }
    let attempt = SetupAttempt {
        username: field(&fields, "username").trim(),
        peer,
        lang,
    };
    let claimed = state
        .setup_throttle
        .claim(SETUP_KEY, Room::Reserved, state.now());
    if let Err(wait) = claimed {
        return Ok(setup_throttled(&state, &attempt, wait));
    }
    if !state.setup_code_matches(field(&fields, "setup_code")) {
        return Ok(setup_rejected(&state, &attempt));
    }
    state.setup_throttle.forgive(SETUP_KEY);
    let credentials = match setup_credentials(&state, &fields) {
        Ok(credentials) => credentials,
        Err(rejection) => return Ok(setup_bad_request(rejection.message(), &attempt)),
    };
    let password_hash = hash_password(&state, credentials.password).await?;
    let device = device_label(&headers);
    let created = create_first_session(&state, &credentials.username, &password_hash, &device)?;
    let Some(token) = created else {
        return Ok(setup_closed(&state, &Method::POST, peer));
    };
    identity::clear_setup_code(&state.setup_code);
    state.audit.record(Event::SetupCompleted {
        user: credentials.username,
        peer: peer.ip(),
    });
    Ok(signed_in(&token))
}

async fn login_form(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    lang: Lang,
) -> Result<Response, ServerError> {
    if current_identity(&state, &headers, peer)?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    Ok(pages::secured(pages::login_page(None, "", lang)))
}

fn device_label(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map_or_else(String::new, device::label)
}

struct LoginAttempt<'a> {
    username: &'a str,
    peer: IpAddr,
    device: &'a str,
    lang: Lang,
}

impl LoginAttempt<'_> {
    fn logged_user(&self, known: bool) -> Option<String> {
        known.then(|| self.username.to_owned())
    }
}

fn login_throttled(state: &Auth, attempt: &LoginAttempt, known: bool, wait: Duration) -> Response {
    let seconds = retry_seconds(wait);
    state.audit.record(Event::LoginThrottled {
        user: attempt.logged_user(known),
        known,
        retry_after: seconds,
        peer: attempt.peer,
    });
    let message = wait_message(seconds, attempt.lang);
    let page = pages::login_page(Some(&message), attempt.username, attempt.lang);
    too_many_attempts(seconds, page)
}

fn login_failed_response(attempt: &LoginAttempt) -> Response {
    login_rejection(LOGIN_FAILED, attempt)
}

fn login_rejection(message: Text, attempt: &LoginAttempt) -> Response {
    let alert = Some(message.get(attempt.lang));
    let page = pages::secured(pages::login_page(alert, attempt.username, attempt.lang));
    (StatusCode::UNAUTHORIZED, page).into_response()
}

fn login_failed(state: &Auth, attempt: &LoginAttempt, known: bool) -> Response {
    state.audit.record(Event::LoginFailed {
        user: attempt.logged_user(known),
        known,
        peer: attempt.peer,
    });
    login_failed_response(attempt)
}

fn login_refused(state: &Auth, attempt: &LoginAttempt) -> Response {
    state.audit.record(Event::LoginRefused {
        user: attempt.username.to_owned(),
        peer: attempt.peer,
    });
    login_failed_response(attempt)
}

fn temp_password_rejected(
    state: &Auth,
    user: &User,
    reason: TempRejection,
    attempt: &LoginAttempt,
) -> Response {
    state.audit.record(Event::TempPasswordRejected {
        user: user.username.clone(),
        reason,
        peer: attempt.peer,
    });
    login_rejection(TEMP_PASSWORD_REJECTED, attempt)
}

fn login_succeeded(
    state: &Auth,
    key: u64,
    user: &User,
    attempt: &LoginAttempt,
) -> Result<Response, ServerError> {
    let token = match start_session(state, user, attempt.device)? {
        Start::Started(token) => token,
        Start::Failed => return Ok(login_failed(state, attempt, true)),
        Start::TempRejected(reason) => {
            return Ok(temp_password_rejected(state, user, reason, attempt));
        }
    };
    state.login_throttle.forgive(key);
    state.audit.record(Event::LoginSucceeded {
        user: user.username.clone(),
        peer: attempt.peer,
    });
    Ok(signed_in(&token))
}

async fn login_submit(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    lang: Lang,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    let username = field(&fields, "username").trim();
    let user = find_user(&state, username)?;
    let known = user.is_some();
    let room = if known { Room::Reserved } else { Room::IfFree };
    let key = throttle_key(username);
    let device = device_label(&headers);
    let attempt = LoginAttempt {
        username,
        peer: peer.ip(),
        device: &device,
        lang,
    };
    if let Err(wait) = state.login_throttle.claim(key, room, state.now()) {
        return Ok(login_throttled(&state, &attempt, known, wait));
    }
    let password = field(&fields, "password").to_owned();
    match authenticate(&state, user, password).await? {
        Outcome::Succeeded(user) => login_succeeded(&state, key, &user, &attempt),
        Outcome::Refused => Ok(login_refused(&state, &attempt)),
        Outcome::Failed { known } => Ok(login_failed(&state, &attempt, known)),
    }
}

async fn logout(
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    if let Some(user) = end_session(&state, &headers)? {
        state.audit.record(Event::Logout {
            user,
            peer: peer.ip(),
        });
    }
    Ok((
        [(header::SET_COOKIE, cookies::clear_session())],
        [(CLEAR_SITE_DATA, "\"storage\", \"cache\"")],
        Redirect::to("/login"),
    )
        .into_response())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::audit::{Audit, AuditAction};
    use crate::authz::RequireAdmin;
    use crate::password_policy::PasswordProblem;
    use crate::reauth::{Confirmation, ReauthRequest, confirm};
    use crate::throttle::{Room, Throttle, throttle_key};
    use crate::{CurrentUser, MIGRATIONS, PAGE_CSP};
    use axum::body::{Body, to_bytes};
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::Request;
    use axum::http::header::{
        ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
        COOKIE, HOST, LOCATION, ORIGIN, RETRY_AFTER, SET_COOKIE, USER_AGENT,
    };
    use axum::http::request::Builder;
    use axum::response::Html;
    use std::time::{Duration, Instant};
    use tokio::sync::OwnedSemaphorePermit;
    use tokio::task::{JoinHandle, JoinSet};
    use tower::ServiceExt;

    pub(crate) const TRUSTED_PEER: &str = "10.0.0.1:4000";
    pub(crate) const OTHER_PEER: &str = "192.0.2.7:4000";
    pub(crate) const SETUP_CODE: &str = "ABCD2345";
    pub(crate) const WRONG_CODE: &str = "ZZZZ2222";
    pub(crate) const VALID_PASSWORD: &str = "correct-horse-battery";
    pub(crate) const FORM: &str = "application/x-www-form-urlencoded";
    pub(crate) const SESSION_PREFIX: &str = "__Host-session=";
    pub(crate) const FIXTURE_HASH: &str = "fixture-hash";
    pub(crate) const PASSWORDLESS_TOKEN: &str = "passwordless-token";

    pub(crate) struct Reply {
        pub(crate) status: StatusCode,
        pub(crate) headers: HeaderMap,
        pub(crate) body: String,
    }

    impl Reply {
        pub(crate) fn header(&self, name: HeaderName) -> Option<&str> {
            self.headers.get(name)?.to_str().ok()
        }

        pub(crate) fn location(&self) -> Option<&str> {
            self.header(LOCATION)
        }

        pub(crate) fn set_cookie(&self) -> Option<&str> {
            self.header(SET_COOKIE)
        }

        pub(crate) fn session_cookie(&self) -> String {
            let set_cookie = self.set_cookie().expect("reply has no Set-Cookie");
            let pair = set_cookie.split(';').next().unwrap();
            assert!(pair.starts_with(SESSION_PREFIX), "unexpected cookie {pair}");
            pair.to_owned()
        }
    }

    pub(crate) async fn into_reply(response: Response) -> Reply {
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, usize::MAX).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    pub(crate) fn test_db() -> Arc<Mutex<Connection>> {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        Arc::new(Mutex::new(conn))
    }

    pub(crate) async fn test_home(current: CurrentUser) -> Html<String> {
        let logout_form = if current.viewer.can_log_out {
            r#"<form method="post" action="/logout"></form>"#
        } else {
            ""
        };
        let account_link = current
            .viewer
            .can_log_out
            .then_some(crate::ACCOUNT_LINK)
            .map(|(href, label)| (href, label.get(current.viewer.lang)))
            .map(|(href, label)| format!(r#"<a href="{href}">{label}</a>"#))
            .unwrap_or_default();
        Html(format!(
            "<p>{}</p>{account_link}{logout_form}",
            current.username
        ))
    }

    pub(crate) async fn test_admin(admin: RequireAdmin) -> Html<String> {
        Html(format!("<p>{}</p>", admin.user.username))
    }

    pub(crate) async fn test_reauth(
        admin: RequireAdmin,
        State(auth): State<Auth>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        Form(fields): Form<FormFields>,
    ) -> Response {
        let request = ReauthRequest {
            admin: &admin,
            action: AuditAction::Promote,
            target: Some("bob"),
            fields: &fields,
            peer,
        };
        let Ok(confirmation) = confirm(&auth, &request).await else {
            return ServerError.into_response();
        };
        match confirmation {
            Confirmation::Confirmed => "confirmed".into_response(),
            Confirmation::Rejected(rejection) => {
                let alert = rejection.alert.clone();
                rejection.respond(Html(alert))
            }
        }
    }

    pub(crate) fn test_router(auth: &Auth) -> Router {
        auth.protect(
            Router::new()
                .route("/", get(test_home))
                .route("/admin-probe", get(test_admin))
                .route("/admin-probe/reauth", same_origin_post(test_reauth))
                .with_state(auth.clone()),
        )
    }

    pub(crate) fn open_router(auth: &Auth) -> Router {
        auth.protect(Router::new().route("/open", get(|| async { "open" })))
    }

    pub(crate) fn trusted_proxy_ip() -> IpAddr {
        TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip()
    }

    pub(crate) fn test_shell(
        title: &str,
        current: &str,
        viewer: crate::Viewer,
        body: &str,
    ) -> Html<String> {
        let home = Text {
            en: "Home",
            zh: "首頁",
        };
        let links: Vec<(&str, &str)> = [("/", home.get(viewer.lang))]
            .into_iter()
            .chain(crate::nav_links(viewer))
            .collect();
        let header = ui::header(&ui::Header {
            lang: viewer.lang,
            app: "test-app",
            links: &links,
            current,
            logout: crate::logout_form(viewer.can_log_out, viewer.lang),
        });
        ui::page(&ui::Page {
            lang: viewer.lang,
            title,
            header: &header,
            body,
            footer: "",
        })
    }

    pub(crate) struct TestApp {
        pub(crate) state: Auth,
        pub(crate) router: Router,
        pub(crate) now: Arc<Mutex<Instant>>,
    }

    impl TestApp {
        pub(crate) fn new(setup_code: Option<&str>) -> Self {
            Self::with_proxies(Vec::new(), setup_code)
        }

        pub(crate) fn forward_auth() -> Self {
            Self::with_proxies(vec![trusted_proxy_ip()], None)
        }

        pub(crate) fn with_proxies(trusted: Vec<IpAddr>, setup_code: Option<&str>) -> Self {
            Self::from_state(Auth::with_setup_code(
                test_db(),
                trusted,
                setup_code.map(str::to_owned),
                test_shell,
            ))
        }

        pub(crate) fn from_state(mut state: Auth) -> Self {
            let now = Arc::new(Mutex::new(Instant::now()));
            let frozen = Arc::clone(&now);
            state.clock = Arc::new(move || *lock_ignoring_poison(&frozen));
            state.audit = Audit::memory();
            Self {
                router: test_router(&state),
                state,
                now,
            }
        }

        pub(crate) fn now(&self) -> Instant {
            *lock_ignoring_poison(&self.now)
        }

        pub(crate) fn advance(&self, by: Duration) {
            *lock_ignoring_poison(&self.now) += by;
        }

        pub(crate) fn awaiting_setup() -> Self {
            Self::new(Some(SETUP_CODE))
        }

        pub(crate) async fn send(&self, builder: Builder, body: &str) -> Reply {
            let request = builder.body(Body::from(body.to_owned())).unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            into_reply(response).await
        }

        pub(crate) fn audit_lines(&self) -> Vec<String> {
            self.state.audit.lines()
        }

        pub(crate) fn count(&self, table: &str) -> i64 {
            self.state
                .lock_db()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        }

        pub(crate) fn user_count(&self) -> i64 {
            self.count("users")
        }

        pub(crate) fn session_count(&self) -> i64 {
            self.count("sessions")
        }

        pub(crate) fn add_user_with_password(&self, username: &str, password: &str) {
            let hash = password::hash(password);
            let conn = self.state.lock_db();
            let (user, _) = users::find_or_create_passwordless(&conn, username)
                .unwrap()
                .unwrap();
            conn.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                rusqlite::params![hash, user.id],
            )
            .unwrap();
        }

        pub(crate) fn add_passwordless_user(&self, username: &str) {
            users::find_or_create_passwordless(&self.state.lock_db(), username).unwrap();
        }

        pub(crate) fn session_cookie_for(&self, username: &str) -> String {
            self.session_cookie_with_device(username, "")
        }

        pub(crate) fn session_cookie_with_device(&self, username: &str, device: &str) -> String {
            let conn = self.state.lock_db();
            let (user, _) = users::find_or_create_passwordless(&conn, username)
                .unwrap()
                .unwrap();
            let hash = user.password_hash.unwrap_or_else(|| {
                conn.execute(
                    "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                    rusqlite::params![FIXTURE_HASH, user.id],
                )
                .unwrap();
                FIXTURE_HASH.to_owned()
            });
            let new_session = sessions::NewSession {
                user_id: user.id,
                verified_hash: &hash,
                device,
                now: now(),
            };
            let token = sessions::create(&conn, &new_session)
                .unwrap()
                .expect("fixture session was refused");
            format!("{SESSION_PREFIX}{token}")
        }

        pub(crate) fn passwordless_session(&self, username: &str) -> String {
            let conn = self.state.lock_db();
            let (user, _) = users::find_or_create_passwordless(&conn, username)
                .unwrap()
                .unwrap();
            conn.execute(
                "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                rusqlite::params![PASSWORDLESS_TOKEN, "passwordless-id", user.id, now()],
            )
            .unwrap();
            format!("{SESSION_PREFIX}{PASSWORDLESS_TOKEN}")
        }

        pub(crate) fn session_details(&self, cookie: &str) -> (String, i64, String) {
            self.state
                .lock_db()
                .query_row(
                    "SELECT public_id, created_at, device FROM sessions WHERE token = ?1",
                    [token_of(cookie)],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap()
        }

        pub(crate) fn public_id_of(&self, cookie: &str) -> String {
            self.session_details(cookie).0
        }

        pub(crate) fn device_of(&self, cookie: &str) -> String {
            self.session_details(cookie).2
        }

        pub(crate) fn holds_session(&self, cookie: &str) -> bool {
            let held: i64 = self
                .state
                .lock_db()
                .query_row(
                    "SELECT COUNT(*) FROM sessions WHERE token = ?1",
                    [token_of(cookie)],
                    |row| row.get(0),
                )
                .unwrap();
            held == 1
        }

        pub(crate) fn expire(&self, cookie: &str) {
            self.state
                .lock_db()
                .execute(
                    "UPDATE sessions SET last_seen_at = 0 WHERE token = ?1",
                    [token_of(cookie)],
                )
                .unwrap();
        }

        pub(crate) fn end_session_row(&self, cookie: &str) {
            sessions::delete(&self.state.lock_db(), token_of(cookie)).unwrap();
        }

        pub(crate) fn set_user_flag(&self, username: &str, assignment: &str) {
            let sql = format!("UPDATE users SET {assignment} WHERE username = ?1");
            self.state.lock_db().execute(&sql, [username]).unwrap();
        }

        pub(crate) fn make_admin(&self, username: &str) {
            self.set_user_flag(username, "is_admin = 1");
        }

        pub(crate) fn make_ordinary(&self, username: &str) {
            self.set_user_flag(username, "is_admin = 0");
        }

        pub(crate) fn require_password_change(&self, username: &str) {
            self.set_user_flag(username, "must_change_password = 1");
        }

        pub(crate) fn user_id_of(&self, username: &str) -> i64 {
            find_user(&self.state, username).unwrap().unwrap().id
        }

        pub(crate) async fn hold_hashing(&self) -> OwnedSemaphorePermit {
            let permits = self.state.hashing.available_permits() as u32;
            self.state
                .hashing
                .clone()
                .acquire_many_owned(permits)
                .await
                .unwrap()
        }

        pub(crate) fn spawn_send(&self, builder: Builder, body: &str) -> JoinHandle<Reply> {
            let router = self.router.clone();
            let request = builder.body(Body::from(body.to_owned())).unwrap();
            tokio::spawn(async move { into_reply(router.oneshot(request).await.unwrap()).await })
        }

        pub(crate) fn password_hash_of(&self, username: &str) -> Option<String> {
            let user = find_user(&self.state, username).unwrap().unwrap();
            user.password_hash
        }
    }

    pub(crate) fn connect_info(peer: &str) -> ConnectInfo<SocketAddr> {
        ConnectInfo(peer.parse().unwrap())
    }

    fn accept_language(lang: Lang) -> &'static str {
        match lang {
            Lang::En => "en",
            Lang::ZhHant => "zh-TW",
        }
    }

    pub(crate) fn get_request(uri: &str) -> Builder {
        get_request_in(uri, Lang::ZhHant)
    }

    pub(crate) fn get_request_in(uri: &str, lang: Lang) -> Builder {
        Request::builder()
            .method("GET")
            .uri(uri)
            .header(ACCEPT_LANGUAGE, accept_language(lang))
            .extension(connect_info(OTHER_PEER))
    }

    pub(crate) fn post_request(uri: &str) -> Builder {
        post_request_in(uri, Lang::ZhHant)
    }

    pub(crate) fn post_request_in(uri: &str, lang: Lang) -> Builder {
        bare_post_request_in(uri, lang).header("sec-fetch-site", "same-origin")
    }

    pub(crate) fn bare_post_request(uri: &str) -> Builder {
        bare_post_request_in(uri, Lang::ZhHant)
    }

    pub(crate) fn bare_post_request_in(uri: &str, lang: Lang) -> Builder {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(CONTENT_TYPE, FORM)
            .header(ACCEPT_LANGUAGE, accept_language(lang))
            .extension(connect_info(OTHER_PEER))
    }

    pub(crate) fn from_trusted_proxy(builder: Builder) -> Builder {
        builder.extension(connect_info(TRUSTED_PEER))
    }

    pub(crate) fn with_cookie(builder: Builder, cookie: &str) -> Builder {
        builder.header(COOKIE, cookie)
    }

    pub(crate) fn with_remote_user(builder: Builder, username: &str) -> Builder {
        builder.header("remote-user", username)
    }

    pub(crate) fn with_remote_user_values(builder: Builder, values: &[&[u8]]) -> Builder {
        values.iter().fold(builder, |builder, value| {
            builder.header("remote-user", HeaderValue::from_bytes(value).unwrap())
        })
    }

    pub(crate) fn setup_body(
        username: &str,
        password: &str,
        confirmation: &str,
        code: &str,
    ) -> String {
        format!(
            "username={username}&password={password}&password_confirmation={confirmation}&setup_code={code}"
        )
    }

    pub(crate) fn login_body(username: &str, password: &str) -> String {
        format!("username={username}&password={password}")
    }

    pub(crate) async fn login_as(app: &TestApp, username: &str, password: &str) -> Reply {
        app.send(post_request("/login"), &login_body(username, password))
            .await
    }

    pub(crate) async fn submit_setup(app: &TestApp, body: &str) -> Reply {
        app.send(post_request("/setup"), body).await
    }

    pub(crate) async fn burst(app: &TestApp, count: usize, uri: &str, body: &str) -> Vec<Reply> {
        let mut tasks = JoinSet::new();
        for _ in 0..count {
            let router = app.router.clone();
            let request = post_request(uri).body(Body::from(body.to_owned())).unwrap();
            tasks.spawn(async move { into_reply(router.oneshot(request).await.unwrap()).await });
        }
        let mut replies = Vec::new();
        while let Some(reply) = tasks.join_next().await {
            replies.push(reply.unwrap());
        }
        replies
    }

    pub(crate) fn count_status(replies: &[Reply], status: StatusCode) -> usize {
        replies
            .iter()
            .filter(|reply| reply.status == status)
            .count()
    }

    pub(crate) fn lock_alice_out(app: &TestApp, failures: u32) {
        let key = throttle_key("alice");
        let mut at = app.now();
        for failure in 1..=failures {
            let claimed = app.state.login_throttle.claim(key, Room::Reserved, at);
            assert_eq!(claimed, Ok(()), "failure {failure}");
            at += Duration::from_secs(1 << (failure - 1));
        }
    }

    pub(crate) fn assert_throttled(reply: &Reply, retry_after: &str) {
        assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(reply.header(RETRY_AFTER), Some(retry_after));
        assert!(reply.set_cookie().is_none());
    }

    pub(crate) fn assert_audit(app: &TestApp, expected: &[&str]) {
        assert_eq!(app.audit_lines(), expected);
    }

    pub(crate) async fn forward_auth_get(app: &TestApp, uri: &str, username: &str) -> Reply {
        let builder = with_remote_user(from_trusted_proxy(get_request(uri)), username);
        app.send(builder, "").await
    }

    pub(crate) async fn setup_as(app: &TestApp, username: &str) -> Reply {
        let body = setup_body(username, VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE);
        app.send(post_request("/setup"), &body).await
    }

    pub(crate) fn assert_redirect(reply: &Reply, location: &str) {
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(reply.location(), Some(location));
    }

    pub(crate) fn assert_rejected(reply: &Reply, context: &str) {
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

    pub(crate) fn assert_secured_page(reply: &Reply) {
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
        assert!(reply.body.contains(SETUP_FAILED.zh));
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
        assert!(reply.body.contains(SETUP_FAILED.zh));
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn setup_with_mismatched_passwords_creates_no_user() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, "different", SETUP_CODE);
        let reply = app.send(post_request("/setup"), &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(reply.body.contains(SETUP_FAILED.zh));
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn setup_with_empty_fields_creates_no_user() {
        let bodies = [
            setup_body("", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
            setup_body("%20%20", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
            setup_body("alice", "", "", SETUP_CODE),
            setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, ""),
            "username=alice".to_owned(),
            String::new(),
        ];
        for body in bodies {
            let app = TestApp::awaiting_setup();
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
            assert!(reply.body.contains(SETUP_FAILED.zh));
            assert_eq!(app.user_count(), 0, "body: {body}");
        }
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
            assert!(reply.body.contains(problem.message().zh), "{password}");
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
            setup_body("alice", "password", "different", SETUP_CODE),
            setup_body("", "password", "password", SETUP_CODE),
            setup_body("alice", "password", "password", WRONG_CODE),
        ];
        for body in bodies {
            let reply = app.send(post_request("/setup"), &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
            assert!(reply.body.contains(SETUP_FAILED.zh), "body: {body}");
            for problem in &policy_problems {
                assert!(!reply.body.contains(problem.message().zh), "body: {body}");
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
        let exact = app
            .send(post_request("/login"), &login_body("alice", password))
            .await;
        assert_redirect(&exact, "/");
        let lowercase = login_body("alice", &password.to_lowercase());
        let wrong_case = app.send(post_request("/login"), &lowercase).await;
        assert_eq!(wrong_case.status, StatusCode::UNAUTHORIZED);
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
        assert!(reply.body.contains(LOGIN_FAILED.zh));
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

    pub(crate) fn without_echo(reply: &Reply, typed: &str) -> String {
        reply.body.replace(&pages::value_attribute(typed), "")
    }

    #[tokio::test]
    async fn login_failures_look_identical() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", "secret");
        app.add_passwordless_user("bob");
        let alice = login_body("alice", "wrong");
        let nobody = login_body("nobody", "secret");
        let mut failures = vec![("alice", app.send(post_request("/login"), &alice).await)];
        let throttled_alice = app.send(post_request("/login"), &alice).await;
        failures.push(("nobody", app.send(post_request("/login"), &nobody).await));
        let throttled_nobody = app.send(post_request("/login"), &nobody).await;
        let bob = login_body("bob", "secret");
        failures.push(("bob", app.send(post_request("/login"), &bob).await));
        let empty = login_body("", "");
        failures.push(("", app.send(post_request("/login"), &empty).await));
        let fresh = TestApp::new(None);
        failures.push(("", fresh.send(post_request("/login"), "").await));
        let expected = without_echo(&failures[0].1, "alice");
        for (typed, reply) in &failures {
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
            assert_eq!(without_echo(reply, typed), expected);
            assert!(reply.body.contains(LOGIN_FAILED.zh));
            assert!(reply.set_cookie().is_none());
            assert!(reply.header(RETRY_AFTER).is_none());
        }
        assert_eq!(app.session_count(), 0);
        assert_throttled(&throttled_alice, "1");
        assert_throttled(&throttled_nobody, "1");
        assert_eq!(
            without_echo(&throttled_alice, "alice"),
            without_echo(&throttled_nobody, "nobody")
        );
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
            ..Auth::with_setup_code(test_db(), Vec::new(), None, test_shell)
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
        let auth = Auth::new(test_db(), Vec::new(), test_shell).unwrap();
        assert!(auth.setup_code_is_set());
    }

    #[test]
    fn new_in_forward_auth_mode_never_generates_a_setup_code() {
        let auth = Auth::new(test_db(), vec![trusted_proxy_ip()], test_shell).unwrap();
        assert!(!auth.setup_code_is_set());
    }

    #[test]
    fn new_has_no_setup_code_when_users_exist() {
        let db = test_db();
        users::find_or_create_passwordless(&lock_ignoring_poison(&db), "alice").unwrap();
        let auth = Auth::new(db, Vec::new(), test_shell).unwrap();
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

    #[tokio::test]
    async fn second_immediate_login_attempt_is_throttled_even_with_the_right_password() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let first = login_as(&app, "alice", "wrong").await;
        assert_eq!(first.status, StatusCode::UNAUTHORIZED);
        let second = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_throttled(&second, "1");
        assert!(
            second
                .body
                .contains(r#"<p role="alert">嘗試次數過多，請在 1 秒後再試</p>"#)
        );
        assert!(second.body.contains(r#"action="/login""#));
        assert_secured_page(&second);
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn throttled_login_rounds_the_wait_up_and_counts_minutes_past_a_minute() {
        let cases = [
            (5, "31", "31 秒"),
            (6, "63", "2 分鐘"),
            (7, "127", "3 分鐘"),
        ];
        for (failures, retry_after, shown) in cases {
            let app = TestApp::new(None);
            app.add_user_with_password("alice", VALID_PASSWORD);
            lock_alice_out(&app, failures);
            let reply = login_as(&app, "alice", VALID_PASSWORD).await;
            assert_throttled(&reply, retry_after);
            let message = format!(r#"<p role="alert">嘗試次數過多，請在 {shown}後再試</p>"#);
            assert!(reply.body.contains(&message), "{failures} failures");
        }
    }

    #[tokio::test]
    async fn a_burst_of_parallel_login_attempts_gets_one_check_and_seven_throttles() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let replies = burst(&app, 8, "/login", &login_body("alice", "wrong")).await;
        assert_eq!(count_status(&replies, StatusCode::UNAUTHORIZED), 1);
        assert_eq!(count_status(&replies, StatusCode::TOO_MANY_REQUESTS), 7);
    }

    #[tokio::test]
    async fn a_burst_with_the_right_password_signs_in_once() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let replies = burst(&app, 8, "/login", &login_body("alice", VALID_PASSWORD)).await;
        assert_eq!(count_status(&replies, StatusCode::SEE_OTHER), 1);
        assert_eq!(count_status(&replies, StatusCode::TOO_MANY_REQUESTS), 7);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn a_successful_login_resets_the_failure_count() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let failed = login_as(&app, "alice", "wrong").await;
        assert_eq!(failed.status, StatusCode::UNAUTHORIZED);
        app.advance(Duration::from_secs(1));
        let success = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_redirect(&success, "/");
        let again = login_as(&app, "alice", "wrong").await;
        assert_eq!(again.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn the_throttle_key_is_the_trimmed_case_sensitive_username() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let first = login_as(&app, "alice", "wrong").await;
        let padded = login_as(&app, "%20alice%20", "wrong").await;
        let other_case = login_as(&app, "Alice", "wrong").await;
        assert_eq!(first.status, StatusCode::UNAUTHORIZED);
        assert_eq!(padded.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(other_case.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn login_failure_and_throttle_keep_the_trimmed_username_and_never_the_password() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let typed_password = "typed-wrong-secret-31";
        let failed = login_as(&app, "%20alice%20", typed_password).await;
        let throttled = login_as(&app, "alice", typed_password).await;
        assert_eq!(failed.status, StatusCode::UNAUTHORIZED);
        assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);
        for reply in [&failed, &throttled] {
            assert!(reply.body.contains(r#"value="alice""#));
            assert!(!reply.body.contains(typed_password));
        }
    }

    #[tokio::test]
    async fn login_failure_and_throttle_escape_the_echoed_username() {
        let app = TestApp::new(None);
        let failed = login_as(&app, "a%22b%3C", "wrong").await;
        let throttled = login_as(&app, "a%22b%3C", "wrong").await;
        assert_eq!(failed.status, StatusCode::UNAUTHORIZED);
        assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);
        for reply in [&failed, &throttled] {
            assert!(reply.body.contains(r#"value="a&quot;b&lt;""#));
            assert!(!reply.body.contains(r#"a"b<"#));
        }
    }

    #[tokio::test]
    async fn login_events_are_audited_without_passwords_or_tokens() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        app.add_user_with_password("bob", VALID_PASSWORD);
        app.add_passwordless_user("carol");
        let typed_password = "typed-wrong-secret-31";
        login_as(&app, "alice", typed_password).await;
        login_as(&app, "alice", typed_password).await;
        login_as(&app, "nobody", typed_password).await;
        login_as(&app, "nobody", typed_password).await;
        login_as(&app, "carol", typed_password).await;
        let signed_in = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_audit(
            &app,
            &[
                r#"auth event=login_failed user="alice" known=true peer=192.0.2.7"#,
                r#"auth event=login_throttled user="alice" known=true retry_after=1 peer=192.0.2.7"#,
                "auth event=login_failed user=- known=false peer=192.0.2.7",
                "auth event=login_throttled user=- known=false retry_after=1 peer=192.0.2.7",
                r#"auth event=login_failed user="carol" known=true peer=192.0.2.7"#,
                r#"auth event=login_succeeded user="bob" peer=192.0.2.7"#,
            ],
        );
        let token = &signed_in.session_cookie()[SESSION_PREFIX.len()..];
        for line in app.audit_lines() {
            assert!(!line.contains(typed_password), "{line}");
            assert!(!line.contains(VALID_PASSWORD), "{line}");
            assert!(!line.contains(token), "{line}");
            assert!(!line.contains("nobody"), "{line}");
        }
    }

    #[tokio::test]
    async fn a_cross_origin_login_post_does_not_count_as_a_failure() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let body = login_body("alice", "wrong");
        let rejected = app.send(bare_post_request("/login"), &body).await;
        assert_eq!(rejected.status, StatusCode::FORBIDDEN);
        let reply = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_redirect(&reply, "/");
    }

    #[tokio::test]
    async fn existing_users_still_log_in_while_unknown_names_share_the_overflow_wait() {
        let state = Auth {
            login_throttle: Arc::new(Throttle::new(1)),
            ..Auth::with_setup_code(
                test_db(),
                Vec::new(),
                Some(SETUP_CODE.to_owned()),
                test_shell,
            )
        };
        let app = TestApp::from_state(state);
        setup_as(&app, "alice").await;
        let first = login_as(&app, "nobody-one", "wrong").await;
        let second = login_as(&app, "nobody-two", "wrong").await;
        let third = login_as(&app, "nobody-three", "wrong").await;
        assert_eq!(first.status, StatusCode::UNAUTHORIZED);
        assert_eq!(second.status, StatusCode::UNAUTHORIZED);
        assert_eq!(third.status, StatusCode::TOO_MANY_REQUESTS);
        let signed_in = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_redirect(&signed_in, "/");
        signed_in.session_cookie();
        let wrong = login_as(&app, "alice", "wrong").await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn logout_logs_the_user_whose_session_ended() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        app.send(with_cookie(post_request("/logout"), &cookie), "")
            .await;
        assert_audit(&app, &[r#"auth event=logout user="alice" peer=192.0.2.7"#]);
    }

    #[tokio::test]
    async fn logout_logs_nothing_unless_a_session_ended() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        app.send(post_request("/logout"), "").await;
        app.send(
            with_cookie(post_request("/logout"), "__Host-session=nonsense"),
            "",
        )
        .await;
        assert_audit(&app, &[]);
        app.send(with_cookie(post_request("/logout"), &cookie), "")
            .await;
        app.send(with_cookie(post_request("/logout"), &cookie), "")
            .await;
        assert_eq!(app.audit_lines().len(), 1);
    }

    #[tokio::test]
    async fn setup_completion_is_audited_with_the_new_user() {
        let app = TestApp::awaiting_setup();
        setup_as(&app, "alice").await;
        assert_audit(
            &app,
            &[r#"auth event=setup_completed user="alice" peer=192.0.2.7"#],
        );
    }

    #[tokio::test]
    async fn setup_after_the_first_user_is_audited_as_closed() {
        let app = TestApp::awaiting_setup();
        setup_as(&app, "alice").await;
        let reply = setup_as(&app, "bob").await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_audit(
            &app,
            &[
                r#"auth event=setup_completed user="alice" peer=192.0.2.7"#,
                r#"auth event=access_denied reason=setup_closed method="POST" path="/setup" peer=192.0.2.7"#,
            ],
        );
    }

    #[tokio::test]
    async fn a_wrong_setup_code_is_audited_without_the_code_or_the_username() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
        let reply = submit_setup(&app, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_audit(
            &app,
            &[
                r#"auth event=access_denied reason=setup_rejected method="POST" path="/setup" peer=192.0.2.7"#,
            ],
        );
    }

    #[tokio::test]
    async fn setup_form_errors_after_the_correct_code_are_not_audited() {
        let bodies = [
            setup_body("alice", "password", "password", SETUP_CODE),
            setup_body("alice", VALID_PASSWORD, "different", SETUP_CODE),
            setup_body("", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE),
        ];
        let app = TestApp::awaiting_setup();
        for body in bodies {
            let reply = submit_setup(&app, &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "body: {body}");
        }
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn a_signed_out_visit_is_audited_with_method_and_path_but_no_query() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        let reply = app.send(get_request("/?token=secret&page=2"), "").await;
        assert_redirect(&reply, "/login");
        assert_audit(
            &app,
            &[r#"auth event=access_denied reason=no_session method="GET" path="/" peer=192.0.2.7"#],
        );
    }

    #[tokio::test]
    async fn forward_auth_audits_user_creation_once() {
        let app = TestApp::forward_auth();
        forward_auth_get(&app, "/", "  alice ").await;
        forward_auth_get(&app, "/", "alice").await;
        assert_audit(
            &app,
            &[r#"auth event=forward_auth_user_created user="alice" peer=10.0.0.1"#],
        );
    }

    #[tokio::test]
    async fn a_second_wrong_setup_code_is_throttled_and_audited() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
        let first = submit_setup(&app, &body).await;
        assert_eq!(first.status, StatusCode::BAD_REQUEST);
        let second = submit_setup(&app, &body).await;
        assert_throttled(&second, "1");
        assert!(
            second
                .body
                .contains(r#"<p role="alert">嘗試次數過多，請在 1 秒後再試</p>"#)
        );
        assert!(second.body.contains(r#"name="setup_code""#));
        assert!(second.body.contains(r#"value="alice""#));
        assert_secured_page(&second);
        assert_audit(
            &app,
            &[
                r#"auth event=access_denied reason=setup_rejected method="POST" path="/setup" peer=192.0.2.7"#,
                r#"auth event=access_denied reason=setup_throttled method="POST" path="/setup" peer=192.0.2.7"#,
            ],
        );
    }

    #[tokio::test]
    async fn the_correct_code_is_not_accepted_while_a_setup_wait_runs() {
        let app = TestApp::awaiting_setup();
        let wrong = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
        submit_setup(&app, &wrong).await;
        let reply = setup_as(&app, "alice").await;
        assert_throttled(&reply, "1");
        assert_eq!(app.user_count(), 0);
        assert_eq!(app.session_count(), 0);
        assert!(app.state.setup_code_is_set());
    }

    #[tokio::test]
    async fn a_weak_password_with_the_correct_code_never_throttles_setup() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", "password", "password", SETUP_CODE);
        for _ in 0..2 {
            let reply = submit_setup(&app, &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST);
            assert!(reply.body.contains(PasswordProblem::Common.message().zh));
        }
    }

    #[tokio::test]
    async fn a_weak_password_with_the_correct_code_leaves_the_next_valid_submit_unthrottled() {
        let app = TestApp::awaiting_setup();
        let weak = setup_body("alice", "password", "password", SETUP_CODE);
        let rejected = submit_setup(&app, &weak).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        let accepted = setup_as(&app, "alice").await;
        assert_redirect(&accepted, "/");
        assert_eq!(app.user_count(), 1);
    }

    #[tokio::test]
    async fn mismatched_confirmation_with_the_correct_code_leaves_the_next_valid_submit_unthrottled()
     {
        let app = TestApp::awaiting_setup();
        let mismatched = setup_body("alice", VALID_PASSWORD, "different", SETUP_CODE);
        let rejected = submit_setup(&app, &mismatched).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        let accepted = setup_as(&app, "alice").await;
        assert_redirect(&accepted, "/");
        assert_eq!(app.user_count(), 1);
    }

    #[tokio::test]
    async fn the_correct_code_ends_the_streak_of_wrong_codes() {
        let app = TestApp::awaiting_setup();
        let wrong = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
        let first = submit_setup(&app, &wrong).await;
        assert_eq!(first.status, StatusCode::BAD_REQUEST);
        app.advance(Duration::from_secs(1));
        let weak = setup_body("alice", "password", "password", SETUP_CODE);
        let rejected = submit_setup(&app, &weak).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        assert!(rejected.body.contains(PasswordProblem::Common.message().zh));
        let accepted = setup_as(&app, "alice").await;
        assert_redirect(&accepted, "/");
    }

    pub(crate) const NEW_PASSWORD: &str = "another-horse-battery-staple";
    pub(crate) const CHROME_ON_MAC: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    pub(crate) const FIREFOX_ON_WINDOWS: &str =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";
    pub(crate) const CURL: &str = "curl/8.7.1";
    pub(crate) const WRONG_CURRENT: &str = "目前的密碼錯誤";
    pub(crate) const PASSWORD_CHANGE_FAILED: &str =
        r#"auth event=password_change_failed user="alice" peer=192.0.2.7"#;
    pub(crate) const PASSWORD_CHANGE_THROTTLED: &str =
        r#"auth event=password_change_throttled user="alice" retry_after=1 peer=192.0.2.7"#;
    pub(crate) const ACCOUNT_PATHS: [&str; 3] = [
        "/account/password",
        "/account/sessions/abc/logout",
        "/account/sessions/logout-others",
    ];

    pub(crate) fn token_of(cookie: &str) -> &str {
        &cookie[SESSION_PREFIX.len()..]
    }

    pub(crate) fn password_change_body(current: &str, new: &str, confirmation: &str) -> String {
        format!(
            "current_password={current}&new_password={new}&new_password_confirmation={confirmation}"
        )
    }

    pub(crate) fn valid_change_body() -> String {
        password_change_body(VALID_PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
    }

    pub(crate) fn password_changed_line(sessions_ended: usize) -> String {
        format!(
            r#"auth event=password_changed user="alice" sessions_ended={sessions_ended} peer=192.0.2.7"#
        )
    }

    pub(crate) fn sessions_ended_line(count: usize) -> String {
        format!(r#"auth event=sessions_ended user="alice" count={count} peer=192.0.2.7"#)
    }

    pub(crate) async fn change_password(app: &TestApp, cookie: &str, body: &str) -> Reply {
        let builder = with_cookie(post_request("/account/password"), cookie);
        app.send(builder, body).await
    }

    pub(crate) async fn show_account(app: &TestApp, cookie: &str, uri: &str) -> Reply {
        app.send(with_cookie(get_request(uri), cookie), "").await
    }

    pub(crate) async fn end_device(app: &TestApp, cookie: &str, public_id: &str) -> Reply {
        let uri = format!("/account/sessions/{public_id}/logout");
        app.send(with_cookie(post_request(&uri), cookie), "").await
    }

    pub(crate) async fn end_other_devices(app: &TestApp, cookie: &str) -> Reply {
        let builder = with_cookie(post_request("/account/sessions/logout-others"), cookie);
        app.send(builder, "").await
    }

    pub(crate) async fn is_signed_in(app: &TestApp, cookie: &str) -> bool {
        show_account(app, cookie, "/account").await.status == StatusCode::OK
    }

    pub(crate) async fn is_signed_out(app: &TestApp, cookie: &str) -> bool {
        let reply = show_account(app, cookie, "/account").await;
        reply.status == StatusCode::SEE_OTHER && reply.location() == Some("/login")
    }

    pub(crate) async fn let_requests_run() {
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
    }

    pub(crate) fn assert_account_response(reply: &Reply) {
        assert_eq!(reply.header(CONTENT_SECURITY_POLICY), Some(ui::PAGE_CSP));
        assert_eq!(reply.header(CACHE_CONTROL), Some("no-store"));
        ui::assert_contract(&reply.body);
    }

    pub(crate) fn assert_alert(reply: &Reply, message: &str) {
        let alert = format!(r#"<p role="alert">{message}</p>"#);
        assert!(reply.body.contains(&alert), "{message}");
    }

    pub(crate) fn assert_audited(app: &TestApp, line: &str) {
        assert!(
            app.audit_lines().iter().any(|logged| logged == line),
            "{line}"
        );
    }

    pub(crate) fn assert_audit_has_no_secrets(app: &TestApp, secrets: &[&str]) {
        for line in app.audit_lines() {
            for secret in secrets {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    pub(crate) fn app_with_alice() -> TestApp {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        app
    }

    pub(crate) fn finish_login(app: &TestApp, key: u64, user: &User) -> Response {
        let attempt = LoginAttempt {
            username: &user.username,
            peer: OTHER_PEER.parse::<SocketAddr>().unwrap().ip(),
            device: "",
            lang: Lang::ZhHant,
        };
        login_succeeded(&app.state, key, user, &attempt)
            .ok()
            .expect("login ended in a server error")
    }

    #[tokio::test]
    async fn a_login_verified_against_the_old_password_gets_no_session_after_a_change() {
        let app = app_with_alice();
        let key = throttle_key("alice");
        let user = find_user(&app.state, "alice").unwrap().unwrap();
        let old_hash = user.password_hash.clone().unwrap();
        let claimed = app
            .state
            .login_throttle
            .claim(key, Room::Reserved, app.now());
        assert_eq!(claimed, Ok(()));
        let outcome = authenticate(&app.state, Some(user), VALID_PASSWORD.to_owned())
            .await
            .ok()
            .expect("hashing work failed");
        let Outcome::Succeeded(verified) = outcome else {
            panic!("the old password was refused");
        };
        let new_hash = password::hash(NEW_PASSWORD);
        let replaced =
            users::replace_password_hash(&app.state.lock_db(), verified.id, &old_hash, &new_hash);
        assert!(replaced.unwrap());

        let reply = into_reply(finish_login(&app, key, &verified)).await;

        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains(LOGIN_FAILED.zh));
        assert!(reply.set_cookie().is_none());
        assert_secured_page(&reply);
        assert_eq!(app.session_count(), 0);
        assert_audit(
            &app,
            &[r#"auth event=login_failed user="alice" known=true peer=192.0.2.7"#],
        );
        let again = app
            .state
            .login_throttle
            .claim(key, Room::Reserved, app.now());
        assert!(again.is_err(), "the throttle was forgiven");
        assert_eq!(app.password_hash_of("alice"), Some(new_hash));
    }

    #[tokio::test]
    async fn the_same_login_steps_without_a_change_sign_the_user_in() {
        let app = app_with_alice();
        let key = throttle_key("alice");
        let user = find_user(&app.state, "alice").unwrap().unwrap();
        let claimed = app
            .state
            .login_throttle
            .claim(key, Room::Reserved, app.now());
        assert_eq!(claimed, Ok(()));
        let outcome = authenticate(&app.state, Some(user), VALID_PASSWORD.to_owned())
            .await
            .ok()
            .expect("hashing work failed");
        let Outcome::Succeeded(verified) = outcome else {
            panic!("the password was refused");
        };

        let reply = into_reply(finish_login(&app, key, &verified)).await;

        assert_redirect(&reply, "/");
        reply.session_cookie();
        assert_eq!(app.session_count(), 1);
        let reclaimed = app
            .state
            .login_throttle
            .claim(key, Room::Reserved, app.now());
        assert_eq!(reclaimed, Ok(()));
    }

    #[tokio::test]
    async fn a_signed_out_visitor_is_sent_to_login_from_every_account_route() {
        let app = app_with_alice();
        let before = app.password_hash_of("alice");
        let page = app.send(get_request("/account"), "").await;
        assert_redirect(&page, "/login");
        for uri in ACCOUNT_PATHS {
            let reply = app.send(post_request(uri), &valid_change_body()).await;
            assert_redirect(&reply, "/login");
            assert!(reply.set_cookie().is_none(), "{uri}");
        }
        assert_audit(
            &app,
            &[
                r#"auth event=access_denied reason=no_session method="GET" path="/account" peer=192.0.2.7"#,
                r#"auth event=access_denied reason=no_session method="POST" path="/account/password" peer=192.0.2.7"#,
                r#"auth event=access_denied reason=no_session method="POST" path="/account/sessions/abc/logout" peer=192.0.2.7"#,
                r#"auth event=access_denied reason=no_session method="POST" path="/account/sessions/logout-others" peer=192.0.2.7"#,
            ],
        );
        assert_eq!(app.password_hash_of("alice"), before);
    }

    #[tokio::test]
    async fn the_account_page_is_shown_to_a_signed_in_user() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        let reply = show_account(&app, &cookie, "/account").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains(r#"action="/account/password""#));
        assert!(!reply.body.contains(r#"role="status""#));
        assert!(!reply.body.contains(r#"role="alert""#));
    }

    #[tokio::test]
    async fn the_account_page_lists_only_the_devices_of_the_signed_in_user() {
        let app = TestApp::new(None);
        let other = app.session_cookie_with_device("alice", "Safari · iOS");
        let mine = app.session_cookie_with_device("alice", "Chrome · macOS");
        let bobs = app.session_cookie_with_device("bob", "Firefox · Linux");
        let reply = show_account(&app, &mine, "/account").await;
        assert_eq!(reply.status, StatusCode::OK);
        let body = &reply.body;
        assert!(body.contains("Safari · iOS"));
        assert!(!body.contains("Firefox · Linux"));
        assert_eq!(body.matches("這個瀏覽器").count(), 1);
        let current_at = body.find("Chrome · macOS").unwrap();
        let other_at = body.find("Safari · iOS").unwrap();
        assert!(current_at < other_at);
        let other_action = format!("/account/sessions/{}/logout", app.public_id_of(&other));
        assert!(body.contains(&other_action));
        for hidden in [&mine, &bobs] {
            let action = format!("/account/sessions/{}/logout", app.public_id_of(hidden));
            assert!(!body.contains(&action));
        }
        assert!(body.contains("/account/sessions/logout-others"));
        for cookie in [&mine, &other, &bobs] {
            assert!(!body.contains(token_of(cookie)));
        }
    }

    #[tokio::test]
    async fn the_account_page_hides_expired_sessions() {
        let app = TestApp::new(None);
        let stale = app.session_cookie_with_device("alice", "Safari · iOS");
        let mine = app.session_cookie_with_device("alice", "Chrome · macOS");
        app.expire(&stale);
        let reply = show_account(&app, &mine, "/account").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(!reply.body.contains("Safari · iOS"));
        assert!(reply.body.contains("沒有其他登入中的瀏覽器。"));
        assert!(!reply.body.contains("登出其他所有瀏覽器"));
    }

    #[tokio::test]
    async fn a_known_done_value_shows_its_fixed_status_line() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        let cases = [
            ("password", "密碼已更改，其他瀏覽器都已登出。"),
            ("device", "已登出 1 個瀏覽器。"),
            ("others", "其他瀏覽器都已登出。"),
        ];
        for (done, text) in cases {
            let reply = show_account(&app, &cookie, &format!("/account?done={done}")).await;
            assert_eq!(reply.status, StatusCode::OK, "{done}");
            assert_account_response(&reply);
            let status = format!(r#"<p role="status">{text}</p>"#);
            assert!(reply.body.contains(&status), "{done}");
        }
    }

    #[tokio::test]
    async fn an_unknown_done_value_shows_no_status_line_and_is_never_echoed() {
        let app = TestApp::new(None);
        let cookie = app.session_cookie_for("alice");
        let values = ["bogus", "", "PASSWORD", "password%20", "%3Cb%3Ex", "1"];
        for done in values {
            let reply = show_account(&app, &cookie, &format!("/account?done={done}")).await;
            assert_eq!(reply.status, StatusCode::OK, "{done}");
            assert_account_response(&reply);
            assert!(!reply.body.contains(r#"role="status""#), "{done}");
            assert!(!reply.body.contains("<b>x"), "{done}");
        }
    }

    #[tokio::test]
    async fn forward_auth_mounts_no_account_route() {
        let app = TestApp::forward_auth();
        let page = forward_auth_get(&app, "/account", "alice").await;
        assert_eq!(page.status, StatusCode::NOT_FOUND);
        for uri in ACCOUNT_PATHS {
            let builder = with_remote_user(from_trusted_proxy(post_request(uri)), "alice");
            let reply = app.send(builder, &valid_change_body()).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "POST {uri}");
            assert!(reply.set_cookie().is_none(), "POST {uri}");
        }
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn forward_auth_rejects_an_untrusted_peer_on_every_account_route() {
        let app = TestApp::forward_auth();
        let page = with_remote_user(get_request("/account"), "alice");
        assert_rejected(&app.send(page, "").await, "GET /account");
        for uri in ACCOUNT_PATHS {
            let builder = with_remote_user(post_request(uri), "alice");
            assert_rejected(&app.send(builder, "").await, &format!("POST {uri}"));
        }
        assert_eq!(app.user_count(), 0);
    }

    #[tokio::test]
    async fn the_account_link_is_offered_to_password_sessions_and_never_under_forward_auth() {
        let password_app = TestApp::new(None);
        let cookie = password_app.session_cookie_for("alice");
        let home = password_app
            .send(with_cookie(get_request("/"), &cookie), "")
            .await;
        assert!(home.body.contains(r#"<a href="/account">帳號</a>"#));
        let forward_app = TestApp::forward_auth();
        let reply = forward_auth_get(&forward_app, "/", "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(!reply.body.contains("/account"));
    }

    #[tokio::test]
    async fn cross_site_account_posts_are_forbidden_without_side_effects() {
        let app = app_with_alice();
        let mine = app.session_cookie_for("alice");
        let other = app.session_cookie_for("alice");
        let other_id = app.public_id_of(&other);
        let before = app.password_hash_of("alice");
        let uris = [
            "/account/password".to_owned(),
            format!("/account/sessions/{other_id}/logout"),
            "/account/sessions/logout-others".to_owned(),
        ];
        for site in ["cross-site", "same-site", ""] {
            for uri in &uris {
                let builder =
                    with_cookie(bare_post_request(uri).header("sec-fetch-site", site), &mine);
                let reply = app.send(builder, &valid_change_body()).await;
                assert_eq!(reply.status, StatusCode::FORBIDDEN, "{uri} from {site:?}");
            }
        }
        assert_eq!(app.password_hash_of("alice"), before);
        assert!(app.holds_session(&mine));
        assert!(app.holds_session(&other));
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn a_mismatched_confirmation_is_rejected_before_it_costs_a_guess() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let body = password_change_body(VALID_PASSWORD, NEW_PASSWORD, "different-password");
        let reply = change_password(&app, &cookie, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, "兩次輸入的新密碼不一致");
        assert_account_response(&reply);
        assert!(reply.set_cookie().is_none());
        for typed in [VALID_PASSWORD, NEW_PASSWORD, "different-password"] {
            assert!(!reply.body.contains(typed), "{typed}");
        }
        assert_audit(&app, &[]);
        let retry = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&retry, "/account?done=password");
    }

    #[tokio::test]
    async fn a_weak_new_password_names_the_broken_rule_and_costs_no_guess() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let cases = [
            (VALID_PASSWORD, "abc1234", PasswordProblem::TooShort),
            ("wrong-current", "abc1234", PasswordProblem::TooShort),
            (
                VALID_PASSWORD,
                "xALICEx-horse",
                PasswordProblem::ContainsUsername,
            ),
            (VALID_PASSWORD, "iloveyou", PasswordProblem::Common),
            ("wrong-current", "iloveyou", PasswordProblem::Common),
        ];
        for (current, new, problem) in cases {
            let body = password_change_body(current, new, new);
            let reply = change_password(&app, &cookie, &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{new}");
            assert_alert(&reply, problem.message().zh);
            assert!(!reply.body.contains(WRONG_CURRENT), "{new}");
            assert!(!reply.body.contains(new), "{new}");
            assert_account_response(&reply);
            assert!(reply.set_cookie().is_none(), "{new}");
        }
        assert_audit(&app, &[]);
        let retry = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&retry, "/account?done=password");
    }

    #[tokio::test]
    async fn a_wrong_current_password_is_rejected_and_audited() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let before = app.password_hash_of("alice");
        let body = password_change_body("wrong-current", NEW_PASSWORD, NEW_PASSWORD);
        let reply = change_password(&app, &cookie, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, WRONG_CURRENT);
        assert_account_response(&reply);
        assert!(reply.set_cookie().is_none());
        for typed in ["wrong-current", NEW_PASSWORD] {
            assert!(!reply.body.contains(typed), "{typed}");
        }
        assert_eq!(app.password_hash_of("alice"), before);
        assert!(is_signed_in(&app, &cookie).await);
        assert_audit(&app, &[PASSWORD_CHANGE_FAILED]);
    }

    #[tokio::test]
    async fn a_second_immediate_change_is_throttled_even_with_the_right_password() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let before = app.password_hash_of("alice");
        let wrong = password_change_body("wrong-current", NEW_PASSWORD, NEW_PASSWORD);
        let first = change_password(&app, &cookie, &wrong).await;
        assert_eq!(first.status, StatusCode::BAD_REQUEST);
        let second = change_password(&app, &cookie, &valid_change_body()).await;
        assert_throttled(&second, "1");
        assert_alert(&second, "嘗試次數過多，請在 1 秒後再試");
        assert_account_response(&second);
        for typed in [VALID_PASSWORD, NEW_PASSWORD] {
            assert!(!second.body.contains(typed), "{typed}");
        }
        assert_eq!(app.password_hash_of("alice"), before);
        assert_audit(&app, &[PASSWORD_CHANGE_FAILED, PASSWORD_CHANGE_THROTTLED]);
    }

    #[tokio::test]
    async fn a_throttled_change_rounds_the_wait_like_a_throttled_login() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        lock_alice_out(&app, 6);
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_throttled(&reply, "63");
        assert_alert(&reply, "嘗試次數過多，請在 2 分鐘後再試");
        assert_account_response(&reply);
    }

    #[tokio::test]
    async fn a_wrong_current_password_makes_the_next_login_wait() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let wrong = password_change_body("wrong-current", NEW_PASSWORD, NEW_PASSWORD);
        let failed = change_password(&app, &cookie, &wrong).await;
        assert_eq!(failed.status, StatusCode::BAD_REQUEST);
        let login = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_throttled(&login, "1");
    }

    #[tokio::test]
    async fn a_failed_login_makes_the_next_change_wait() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let failed = login_as(&app, "alice", "wrong").await;
        assert_eq!(failed.status, StatusCode::UNAUTHORIZED);
        let before = app.password_hash_of("alice");
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_throttled(&reply, "1");
        assert_audited(&app, PASSWORD_CHANGE_THROTTLED);
        assert_eq!(app.password_hash_of("alice"), before);
    }

    #[tokio::test]
    async fn a_successful_change_redirects_with_a_fresh_cookie_for_the_same_device() {
        let app = app_with_alice();
        let login = login_as(&app, "alice", VALID_PASSWORD).await;
        let cookie = login.session_cookie();
        let before = app.session_details(&cookie);
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&reply, "/account?done=password");
        let rotated = reply.session_cookie();
        assert_ne!(rotated, cookie);
        let expected = cookies::set_session(token_of(&rotated));
        assert_eq!(reply.set_cookie(), Some(expected.as_str()));
        assert_eq!(app.session_details(&rotated), before);
        assert_eq!(app.session_count(), 1);
        assert!(is_signed_in(&app, &rotated).await);
        let page = show_account(&app, &rotated, "/account?done=password").await;
        assert!(page.body.contains("密碼已更改，其他瀏覽器都已登出。"));
    }

    #[tokio::test]
    async fn a_successful_change_signs_out_the_old_cookie_and_every_other_device() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let phone = app.session_cookie_for("alice");
        let bobs = app.session_cookie_for("bob");
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&reply, "/account?done=password");
        assert!(is_signed_out(&app, &cookie).await);
        assert!(is_signed_out(&app, &tablet).await);
        assert!(is_signed_out(&app, &phone).await);
        assert!(is_signed_in(&app, &bobs).await);
        assert!(is_signed_in(&app, &reply.session_cookie()).await);
        assert_eq!(app.session_count(), 2);
    }

    #[tokio::test]
    async fn after_a_change_only_the_new_password_logs_in_even_following_an_earlier_wrong_guess() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let wrong = password_change_body("wrong-current", NEW_PASSWORD, NEW_PASSWORD);
        let failed = change_password(&app, &cookie, &wrong).await;
        assert_eq!(failed.status, StatusCode::BAD_REQUEST);
        app.advance(Duration::from_secs(1));
        let changed = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&changed, "/account?done=password");
        let hash = app.password_hash_of("alice").unwrap();
        assert!(password::verify(NEW_PASSWORD, &hash));
        assert!(!password::verify(VALID_PASSWORD, &hash));
        let new_login = login_as(&app, "alice", NEW_PASSWORD).await;
        assert_redirect(&new_login, "/");
        let old_login = login_as(&app, "alice", VALID_PASSWORD).await;
        assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_new_password_equal_to_the_current_one_is_accepted() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let body = password_change_body(VALID_PASSWORD, VALID_PASSWORD, VALID_PASSWORD);
        let reply = change_password(&app, &cookie, &body).await;
        assert_redirect(&reply, "/account?done=password");
        let hash = app.password_hash_of("alice").unwrap();
        assert!(password::verify(VALID_PASSWORD, &hash));
    }

    #[tokio::test]
    async fn a_successful_change_is_audited_without_secrets() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        let rotated = reply.session_cookie();
        assert_audit(&app, &[&password_changed_line(1)]);
        let secrets = [
            VALID_PASSWORD,
            NEW_PASSWORD,
            token_of(&cookie),
            token_of(&tablet),
            token_of(&rotated),
        ];
        assert_audit_has_no_secrets(&app, &secrets);
        let public_id = app.public_id_of(&rotated);
        assert_audit_has_no_secrets(&app, &[public_id.as_str()]);
    }

    #[tokio::test]
    async fn a_change_without_other_devices_logs_zero_ended_sessions() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&reply, "/account?done=password");
        assert_audit(&app, &[&password_changed_line(0)]);
    }

    #[tokio::test]
    async fn the_ended_session_count_leaves_out_expired_sessions() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        app.session_cookie_for("alice");
        let stale = app.session_cookie_for("alice");
        app.expire(&stale);
        let reply = change_password(&app, &cookie, &valid_change_body()).await;
        assert_redirect(&reply, "/account?done=password");
        assert_audit(&app, &[&password_changed_line(1)]);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn a_passwordless_session_cannot_change_a_password() {
        let app = TestApp::new(None);
        let cookie = app.passwordless_session("alice");
        let dummy = DUMMY_PASSWORD.replace(' ', "%20");
        let attempts = [VALID_PASSWORD.to_owned(), dummy, String::new()];
        for current in attempts {
            let body = password_change_body(&current, NEW_PASSWORD, NEW_PASSWORD);
            let reply = change_password(&app, &cookie, &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{current:?}");
            assert_alert(&reply, WRONG_CURRENT);
            assert!(reply.set_cookie().is_none(), "{current:?}");
            assert_eq!(app.password_hash_of("alice"), None, "{current:?}");
            app.advance(Duration::from_secs(16));
        }
        assert!(is_signed_in(&app, &cookie).await);
        assert_eq!(app.audit_lines()[0], PASSWORD_CHANGE_FAILED);
    }

    #[tokio::test]
    async fn a_session_ended_between_verify_and_commit_leaves_the_hash_and_other_devices_alone() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let before = app.password_hash_of("alice");
        let held = app.hold_hashing().await;
        let builder = with_cookie(post_request("/account/password"), &cookie);
        let pending = app.spawn_send(builder, &valid_change_body());
        let_requests_run().await;
        assert!(!pending.is_finished());
        app.end_session_row(&cookie);
        drop(held);
        let reply = pending.await.unwrap();
        assert_redirect(&reply, "/login");
        assert_eq!(app.password_hash_of("alice"), before);
        assert!(app.holds_session(&tablet));
        assert_eq!(app.session_count(), 1);
        let changed = app
            .audit_lines()
            .iter()
            .any(|line| line.contains("password_changed"));
        assert!(!changed);
    }

    #[tokio::test]
    async fn a_hash_replaced_between_verify_and_commit_is_a_wrong_current_password() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let verified = app.password_hash_of("alice").unwrap();
        let replacement = password::hash(VALID_PASSWORD);
        let user_id = app.user_id_of("alice");
        let held = app.hold_hashing().await;
        let builder = with_cookie(post_request("/account/password"), &cookie);
        let pending = app.spawn_send(builder, &valid_change_body());
        let_requests_run().await;
        assert!(!pending.is_finished());
        let replaced =
            users::replace_password_hash(&app.state.lock_db(), user_id, &verified, &replacement);
        assert!(replaced.unwrap());
        drop(held);
        let reply = pending.await.unwrap();
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, WRONG_CURRENT);
        assert_account_response(&reply);
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.password_hash_of("alice"), Some(replacement));
        assert!(app.holds_session(&cookie));
        assert!(app.holds_session(&tablet));
        assert_audit(&app, &[PASSWORD_CHANGE_FAILED]);
        let retry = change_password(&app, &cookie, &valid_change_body()).await;
        assert_throttled(&retry, "1");
    }

    #[tokio::test]
    async fn ending_another_device_signs_that_cookie_out_and_logs_it() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let phone = app.session_cookie_for("alice");
        let reply = end_device(&app, &mine, &app.public_id_of(&tablet)).await;
        assert_redirect(&reply, "/account?done=device");
        assert!(reply.set_cookie().is_none());
        assert_audit(&app, &[&sessions_ended_line(1)]);
        assert!(is_signed_out(&app, &tablet).await);
        assert!(is_signed_in(&app, &mine).await);
        assert!(is_signed_in(&app, &phone).await);
    }

    #[tokio::test]
    async fn ending_a_device_logs_neither_a_token_nor_a_public_id() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let tablet_id = app.public_id_of(&tablet);
        end_device(&app, &mine, &tablet_id).await;
        let own_id = app.public_id_of(&mine);
        let secrets = [
            token_of(&mine),
            token_of(&tablet),
            tablet_id.as_str(),
            own_id.as_str(),
        ];
        assert_eq!(app.audit_lines().len(), 1);
        assert_audit_has_no_secrets(&app, &secrets);
    }

    #[tokio::test]
    async fn ending_a_session_of_another_user_is_ignored() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let bobs = app.session_cookie_for("bob");
        let reply = end_device(&app, &mine, &app.public_id_of(&bobs)).await;
        assert_redirect(&reply, "/account");
        assert_audit(&app, &[]);
        assert!(is_signed_in(&app, &bobs).await);
        assert!(is_signed_in(&app, &mine).await);
        assert_eq!(app.session_count(), 2);
    }

    #[tokio::test]
    async fn ending_the_current_device_by_its_id_is_ignored() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let reply = end_device(&app, &mine, &app.public_id_of(&mine)).await;
        assert_redirect(&reply, "/account");
        assert!(is_signed_in(&app, &mine).await);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn ending_an_expired_session_of_the_user_is_ignored() {
        let app = TestApp::new(None);
        let stale = app.session_cookie_for("alice");
        let mine = app.session_cookie_for("alice");
        let stale_id = app.public_id_of(&stale);
        app.expire(&stale);
        let reply = end_device(&app, &mine, &stale_id).await;
        assert_redirect(&reply, "/account");
        assert!(is_signed_in(&app, &mine).await);
        assert_eq!(app.session_count(), 1);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn ending_an_id_that_matches_no_session_is_ignored() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let unknown = "0".repeat(32);
        let ids = ["abc", unknown.as_str(), "%27%20OR%20%271%27%3D%271", "%25"];
        for public_id in ids {
            let reply = end_device(&app, &mine, public_id).await;
            assert_redirect(&reply, "/account");
        }
        assert!(is_signed_in(&app, &tablet).await);
        assert_eq!(app.session_count(), 2);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn ending_other_devices_keeps_only_the_current_session_of_the_user() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let tablet = app.session_cookie_for("alice");
        let phone = app.session_cookie_for("alice");
        let bobs = app.session_cookie_for("bob");
        let reply = end_other_devices(&app, &mine).await;
        assert_redirect(&reply, "/account?done=others");
        assert!(reply.set_cookie().is_none());
        assert_audit(&app, &[&sessions_ended_line(2)]);
        assert!(is_signed_out(&app, &tablet).await);
        assert!(is_signed_out(&app, &phone).await);
        assert!(is_signed_in(&app, &mine).await);
        assert!(is_signed_in(&app, &bobs).await);
    }

    #[tokio::test]
    async fn ending_other_devices_counts_only_live_sessions() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        app.session_cookie_for("alice");
        let stale = app.session_cookie_for("alice");
        app.expire(&stale);
        let reply = end_other_devices(&app, &mine).await;
        assert_redirect(&reply, "/account?done=others");
        assert_audit(&app, &[&sessions_ended_line(1)]);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn ending_other_devices_with_none_left_logs_nothing() {
        let app = TestApp::new(None);
        let mine = app.session_cookie_for("alice");
        let reply = end_other_devices(&app, &mine).await;
        assert_redirect(&reply, "/account?done=others");
        assert!(is_signed_in(&app, &mine).await);
        assert_audit(&app, &[]);
    }

    #[tokio::test]
    async fn login_stores_the_device_label_from_the_user_agent() {
        let app = app_with_alice();
        let cases = [
            (Some(CHROME_ON_MAC), "Chrome · macOS"),
            (Some(FIREFOX_ON_WINDOWS), "Firefox · Windows"),
            (Some(CURL), ""),
            (None, ""),
        ];
        for (user_agent, expected) in cases {
            let mut builder = post_request("/login");
            if let Some(user_agent) = user_agent {
                builder = builder.header(USER_AGENT, user_agent);
            }
            let body = login_body("alice", VALID_PASSWORD);
            let reply = app.send(builder, &body).await;
            assert_redirect(&reply, "/");
            assert_eq!(app.device_of(&reply.session_cookie()), expected);
        }
    }

    #[tokio::test]
    async fn the_account_page_shows_the_device_label_stored_at_login() {
        let app = app_with_alice();
        let builder = post_request("/login").header(USER_AGENT, CHROME_ON_MAC);
        let body = login_body("alice", VALID_PASSWORD);
        let login = app.send(builder, &body).await;
        let reply = show_account(&app, &login.session_cookie(), "/account").await;
        assert!(reply.body.contains("<strong>Chrome · macOS</strong>"));
    }

    #[tokio::test]
    async fn setup_stores_the_device_label_from_the_user_agent() {
        let app = TestApp::awaiting_setup();
        let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, SETUP_CODE);
        let builder = post_request("/setup").header(USER_AGENT, FIREFOX_ON_WINDOWS);
        let reply = app.send(builder, &body).await;
        assert_redirect(&reply, "/");
        assert_eq!(app.device_of(&reply.session_cookie()), "Firefox · Windows");
    }

    #[tokio::test]
    async fn setup_without_a_user_agent_stores_an_empty_device() {
        let app = TestApp::awaiting_setup();
        let reply = setup_as(&app, "alice").await;
        assert_redirect(&reply, "/");
        assert_eq!(app.device_of(&reply.session_cookie()), "");
    }

    const TEMP_PASSWORD: &str = "k7q2xmd4ra5tw3hp";
    const TEMP_REJECTED: &str = "臨時密碼已失效，請 admin 重新產生。";
    const SET_PASSWORD_PATH: &str = "/account/set-password";
    const HOUR: i64 = 3_600;

    impl TestApp {
        fn add_temp_user(&self, username: &str, expires_at: Option<i64>) {
            let hash = password::hash(TEMP_PASSWORD);
            self.state
                .lock_db()
                .execute(
                    "INSERT INTO users (username, password_hash, must_change_password, temp_password_expires_at) VALUES (?1, ?2, 1, ?3)",
                    rusqlite::params![username, hash, expires_at],
                )
                .unwrap();
        }

        fn disable_user(&self, username: &str) {
            self.state
                .lock_db()
                .execute(
                    "UPDATE users SET disabled_at = ?2 WHERE username = ?1",
                    rusqlite::params![username, now()],
                )
                .unwrap();
        }

        fn enable_user(&self, username: &str) {
            self.state
                .lock_db()
                .execute(
                    "UPDATE users SET disabled_at = NULL WHERE username = ?1",
                    [username],
                )
                .unwrap();
        }

        fn user_named(&self, username: &str) -> User {
            find_user(&self.state, username).unwrap().unwrap()
        }
    }

    fn app_with_temp_bob(expires_in: i64) -> TestApp {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        app.add_temp_user("bob", Some(now() + expires_in));
        app
    }

    fn app_with_alice_bob_and_carol() -> TestApp {
        let app = TestApp::new(None);
        for username in ["alice", "bob", "carol"] {
            app.add_user_with_password(username, VALID_PASSWORD);
        }
        app
    }

    fn route_request(method: &str, uri: &str) -> Builder {
        if method == "GET" {
            return get_request(uri);
        }
        post_request(uri)
    }

    fn password_change_required_line(method: &str, path: &str) -> String {
        format!(
            r#"auth event=access_denied reason=password_change_required method="{method}" path="{path}" peer=192.0.2.7"#
        )
    }

    fn set_password_body(new: &str, confirmation: &str) -> String {
        format!("new_password={new}&new_password_confirmation={confirmation}")
    }

    async fn set_password(app: &TestApp, cookie: &str, body: &str) -> Reply {
        let builder = with_cookie(post_request(SET_PASSWORD_PATH), cookie);
        app.send(builder, body).await
    }

    async fn signed_in_with_temp(app: &TestApp) -> String {
        let reply = login_as(app, "bob", TEMP_PASSWORD).await;
        assert_redirect(&reply, "/");
        reply.session_cookie()
    }

    async fn verified_user(app: &TestApp, username: &str, password: &str) -> User {
        let user = app.user_named(username);
        let outcome = authenticate(&app.state, Some(user), password.to_owned())
            .await
            .ok()
            .expect("hashing work failed");
        let Outcome::Succeeded(verified) = outcome else {
            panic!("the password was refused");
        };
        verified
    }

    fn assert_login_failed_page(reply: &Reply) {
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains(LOGIN_FAILED.zh));
        assert!(reply.set_cookie().is_none());
        assert_secured_page(reply);
    }

    fn assert_temp_rejected_page(reply: &Reply) {
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_alert(reply, TEMP_REJECTED);
        assert!(!reply.body.contains(LOGIN_FAILED.zh));
        assert!(reply.set_cookie().is_none());
        assert_secured_page(reply);
    }

    fn assert_audit_starts_with(app: &TestApp, prefix: &str) {
        let found = app
            .audit_lines()
            .iter()
            .any(|line| line.starts_with(prefix));
        assert!(found, "{prefix}");
    }

    #[tokio::test]
    async fn a_temp_password_signs_in_and_the_session_is_then_asked_for_a_new_password() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        assert_eq!(app.session_count(), 1);
        let home = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_redirect(&home, SET_PASSWORD_PATH);
        assert!(home.set_cookie().is_none());
        assert_audited(&app, &password_change_required_line("GET", "/"));
    }

    #[tokio::test]
    async fn a_forced_change_session_is_sent_to_set_password_from_every_signed_in_route() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let before = app.password_hash_of("bob");
        let routes = [
            ("GET", "/"),
            ("GET", "/account"),
            ("POST", "/account/password"),
            ("POST", "/account/sessions/abc/logout"),
            ("POST", "/account/sessions/logout-others"),
        ];
        for (method, uri) in routes {
            let builder = with_cookie(route_request(method, uri), &cookie);
            let reply = app.send(builder, &valid_change_body()).await;
            assert_redirect(&reply, SET_PASSWORD_PATH);
            assert_audited(&app, &password_change_required_line(method, uri));
        }
        assert_eq!(app.password_hash_of("bob"), before);
        assert_eq!(app.session_count(), 1);
    }

    #[tokio::test]
    async fn a_forced_change_session_can_still_log_out() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let builder = with_cookie(post_request("/logout"), &cookie);
        let reply = app.send(builder, "").await;
        assert_redirect(&reply, "/login");
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn a_temp_password_works_once() {
        let app = app_with_temp_bob(HOUR);
        signed_in_with_temp(&app).await;
        let second = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_temp_rejected_page(&second);
        assert_eq!(app.session_count(), 1);
        assert_audit_starts_with(
            &app,
            r#"auth event=temp_password_rejected user="bob" reason=used peer=192.0.2.7"#,
        );
        assert_eq!(app.user_named("bob").temp_password_expires_at, None);
    }

    #[tokio::test]
    async fn a_rejected_temp_password_still_costs_a_login_attempt() {
        let app = app_with_temp_bob(HOUR);
        signed_in_with_temp(&app).await;
        let second = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_eq!(second.status, StatusCode::UNAUTHORIZED);
        let third = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_throttled(&third, "1");
    }

    #[tokio::test]
    async fn an_expired_temp_password_is_rejected_with_the_same_text() {
        let app = app_with_temp_bob(-HOUR);
        let reply = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_temp_rejected_page(&reply);
        assert_eq!(app.session_count(), 0);
        assert_audit_starts_with(
            &app,
            r#"auth event=temp_password_rejected user="bob" reason=expired peer=192.0.2.7"#,
        );
    }

    #[tokio::test]
    async fn a_wrong_password_for_a_temp_user_is_an_ordinary_login_failure() {
        let app = app_with_temp_bob(HOUR);
        let reply = login_as(&app, "bob", "wrong-password").await;
        assert_login_failed_page(&reply);
        assert_audit(
            &app,
            &[r#"auth event=login_failed user="bob" known=true peer=192.0.2.7"#],
        );
        assert!(app.user_named("bob").temp_password_expires_at.is_some());
    }

    #[tokio::test]
    async fn a_wrong_password_for_a_user_with_a_used_temp_does_not_reveal_the_temp() {
        let app = TestApp::new(None);
        app.add_user_with_password("alice", VALID_PASSWORD);
        app.add_temp_user("bob", None);
        let reply = login_as(&app, "bob", "wrong-password").await;
        assert_login_failed_page(&reply);
    }

    #[tokio::test]
    async fn two_logins_verified_before_either_consumes_the_temp_sign_in_once() {
        let app = app_with_temp_bob(HOUR);
        let key = throttle_key("bob");
        let first = verified_user(&app, "bob", TEMP_PASSWORD).await;
        let second = verified_user(&app, "bob", TEMP_PASSWORD).await;
        let signed_in = into_reply(finish_login(&app, key, &first)).await;
        let rejected = into_reply(finish_login(&app, key, &second)).await;
        assert_redirect(&signed_in, "/");
        signed_in.session_cookie();
        assert_temp_rejected_page(&rejected);
        assert_eq!(app.session_count(), 1);
        assert_audit_starts_with(
            &app,
            r#"auth event=temp_password_rejected user="bob" reason="#,
        );
    }

    #[tokio::test]
    async fn a_temp_password_reset_while_the_password_is_checked_leaves_no_session() {
        let app = app_with_temp_bob(HOUR);
        let admin = app.user_id_of("alice");
        let target = app.user_id_of("bob");
        let held = app.hold_hashing().await;
        let pending = app.spawn_send(post_request("/login"), &login_body("bob", TEMP_PASSWORD));
        let_requests_run().await;
        assert!(!pending.is_finished());
        let reset = users::AdminWrite {
            actor: admin,
            target,
            forward_auth: false,
        };
        let reissued = users::TempPassword {
            hash: password::hash("another-temp-password"),
            expires_at: now() + HOUR,
        };
        let issued = users::issue_temp_password(&app.state.lock_db(), &reset, &reissued);
        assert!(issued.unwrap().is_some());
        drop(held);
        let reply = pending.await.unwrap();
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.session_count(), 0);
        let retry = login_as(&app, "bob", "another-temp-password").await;
        assert_throttled(&retry, "1");
    }

    #[tokio::test]
    async fn a_forward_auth_user_with_a_pending_forced_change_is_not_gated() {
        let app = TestApp::forward_auth();
        forward_auth_get(&app, "/", "alice").await;
        app.require_password_change("alice");
        let reply = forward_auth_get(&app, "/", "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("alice"));
    }

    #[tokio::test]
    async fn the_set_password_form_is_shown_to_a_forced_change_session() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let builder = with_cookie(get_request(SET_PASSWORD_PATH), &cookie);
        let reply = app.send(builder, "").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_account_response(&reply);
        assert!(reply.body.contains(r#"<h1>設定新密碼</h1>"#));
        assert!(
            reply
                .body
                .contains(r#"<form method="post" action="/account/set-password">"#)
        );
        assert!(reply.body.contains(crate::logout_form(true, Lang::ZhHant)));
    }

    #[tokio::test]
    async fn a_session_without_a_forced_change_is_sent_from_set_password_to_the_account_page() {
        let app = app_with_alice();
        let cookie = app.session_cookie_for("alice");
        let before = app.password_hash_of("alice");
        let page = with_cookie(get_request(SET_PASSWORD_PATH), &cookie);
        assert_redirect(&app.send(page, "").await, "/account");
        let body = set_password_body(NEW_PASSWORD, NEW_PASSWORD);
        let reply = set_password(&app, &cookie, &body).await;
        assert_redirect(&reply, "/account");
        assert_eq!(app.password_hash_of("alice"), before);
    }

    #[tokio::test]
    async fn a_signed_out_visitor_is_sent_to_login_from_set_password() {
        let app = app_with_temp_bob(HOUR);
        let page = app.send(get_request(SET_PASSWORD_PATH), "").await;
        assert_redirect(&page, "/login");
        let body = set_password_body(NEW_PASSWORD, NEW_PASSWORD);
        let reply = app.send(post_request(SET_PASSWORD_PATH), &body).await;
        assert_redirect(&reply, "/login");
        assert!(reply.set_cookie().is_none());
    }

    #[tokio::test]
    async fn a_mismatched_confirmation_is_rejected_and_the_forced_change_stays() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let before = app.password_hash_of("bob");
        let body = set_password_body(NEW_PASSWORD, "something-else-entirely");
        let reply = set_password(&app, &cookie, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, "兩次輸入的新密碼不一致");
        assert_account_response(&reply);
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.password_hash_of("bob"), before);
        assert!(app.user_named("bob").must_change_password);
    }

    #[tokio::test]
    async fn a_weak_new_password_names_the_broken_rule_and_changes_nothing() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let before = app.password_hash_of("bob");
        let attempts = [
            ("short", PasswordProblem::TooShort),
            ("password", PasswordProblem::Common),
            ("bob-horse-battery", PasswordProblem::ContainsUsername),
        ];
        for (new, problem) in attempts {
            let reply = set_password(&app, &cookie, &set_password_body(new, new)).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{new}");
            assert_alert(&reply, problem.message().zh);
            assert_account_response(&reply);
        }
        assert_eq!(app.password_hash_of("bob"), before);
        assert!(app.user_named("bob").must_change_password);
    }

    #[tokio::test]
    async fn a_new_password_equal_to_the_temp_password_is_rejected() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let before = app.password_hash_of("bob");
        let body = set_password_body(TEMP_PASSWORD, TEMP_PASSWORD);
        let reply = set_password(&app, &cookie, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_alert(&reply, "新密碼不能和臨時密碼相同");
        assert_account_response(&reply);
        assert_eq!(app.password_hash_of("bob"), before);
        assert!(app.user_named("bob").must_change_password);
    }

    #[tokio::test]
    async fn the_set_password_form_is_not_throttled_and_costs_no_login_attempt() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let body = set_password_body(TEMP_PASSWORD, TEMP_PASSWORD);
        for _ in 0..3 {
            let reply = set_password(&app, &cookie, &body).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        }
        let login = login_as(&app, "bob", "wrong-password").await;
        assert_eq!(login.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn setting_a_new_password_rotates_the_cookie_clears_the_forced_change_and_retires_the_temp()
     {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let body = set_password_body(NEW_PASSWORD, NEW_PASSWORD);
        let reply = set_password(&app, &cookie, &body).await;
        assert_redirect(&reply, "/");
        let fresh = reply.session_cookie();
        assert_ne!(fresh, cookie);
        assert!(is_signed_out(&app, &cookie).await);
        let home = app.send(with_cookie(get_request("/"), &fresh), "").await;
        assert_eq!(home.status, StatusCode::OK);
        assert!(home.body.contains("bob"));
        let bob = app.user_named("bob");
        assert!(!bob.must_change_password);
        assert_eq!(bob.temp_password_expires_at, None);
        let line = r#"auth event=password_changed user="bob" sessions_ended=0 peer=192.0.2.7"#;
        assert_audited(&app, line);
        assert_audit_has_no_secrets(&app, &[NEW_PASSWORD, TEMP_PASSWORD]);
    }

    #[tokio::test]
    async fn after_setting_a_new_password_only_the_new_password_logs_in() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        set_password(
            &app,
            &cookie,
            &set_password_body(NEW_PASSWORD, NEW_PASSWORD),
        )
        .await;
        let with_new = login_as(&app, "bob", NEW_PASSWORD).await;
        assert_redirect(&with_new, "/");
        let with_temp = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_login_failed_page(&with_temp);
    }

    #[tokio::test]
    async fn setting_a_new_password_signs_out_the_other_devices() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let tablet = app.session_cookie_for("bob");
        let body = set_password_body(NEW_PASSWORD, NEW_PASSWORD);
        let reply = set_password(&app, &cookie, &body).await;
        assert_redirect(&reply, "/");
        assert!(!app.holds_session(&tablet));
        let line = r#"auth event=password_changed user="bob" sessions_ended=1 peer=192.0.2.7"#;
        assert_audited(&app, line);
    }

    #[tokio::test]
    async fn a_cross_site_set_password_post_is_forbidden_without_side_effects() {
        let app = app_with_temp_bob(HOUR);
        let cookie = signed_in_with_temp(&app).await;
        let before = app.password_hash_of("bob");
        for site in ["cross-site", "same-site", ""] {
            let builder = bare_post_request(SET_PASSWORD_PATH).header("sec-fetch-site", site);
            let body = set_password_body(NEW_PASSWORD, NEW_PASSWORD);
            let reply = app.send(with_cookie(builder, &cookie), &body).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{site:?}");
        }
        assert_eq!(app.password_hash_of("bob"), before);
        assert!(app.user_named("bob").must_change_password);
    }

    #[tokio::test]
    async fn forward_auth_mounts_no_set_password_route() {
        let app = TestApp::forward_auth();
        let page = forward_auth_get(&app, SET_PASSWORD_PATH, "alice").await;
        assert_eq!(page.status, StatusCode::NOT_FOUND);
        let builder =
            with_remote_user(from_trusted_proxy(post_request(SET_PASSWORD_PATH)), "alice");
        let reply = app
            .send(builder, &set_password_body(NEW_PASSWORD, NEW_PASSWORD))
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_disabled_user_with_the_right_password_sees_the_wrong_password_page() {
        let app = app_with_alice_bob_and_carol();
        app.disable_user("bob");
        let refused = login_as(&app, "bob", VALID_PASSWORD).await;
        let wrong = login_as(&app, "carol", "wrong-password").await;
        assert_login_failed_page(&refused);
        assert!(refused.header(RETRY_AFTER).is_none());
        assert_eq!(refused.status, wrong.status);
        assert_eq!(without_echo(&refused, "bob"), without_echo(&wrong, "carol"));
        assert_eq!(app.session_count(), 0);
        assert_audit(
            &app,
            &[
                r#"auth event=login_refused user="bob" reason=disabled peer=192.0.2.7"#,
                r#"auth event=login_failed user="carol" known=true peer=192.0.2.7"#,
            ],
        );
    }

    #[tokio::test]
    async fn the_next_attempt_of_a_refused_disabled_user_is_throttled_like_a_wrong_password() {
        let app = app_with_alice_bob_and_carol();
        app.disable_user("bob");
        login_as(&app, "bob", VALID_PASSWORD).await;
        let again = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_throttled(&again, "1");
        assert_eq!(app.session_count(), 0);
    }

    #[tokio::test]
    async fn a_disabled_user_with_a_wrong_password_is_an_ordinary_login_failure() {
        let app = app_with_alice_bob_and_carol();
        app.disable_user("bob");
        let reply = login_as(&app, "bob", "wrong-password").await;
        assert_login_failed_page(&reply);
        assert_audit(
            &app,
            &[r#"auth event=login_failed user="bob" known=true peer=192.0.2.7"#],
        );
    }

    #[tokio::test]
    async fn a_disabled_users_temp_password_gets_the_wrong_password_page_and_is_not_consumed() {
        let app = app_with_temp_bob(HOUR);
        app.disable_user("bob");
        let expires_at = app.user_named("bob").temp_password_expires_at;
        assert!(expires_at.is_some());
        let reply = login_as(&app, "bob", TEMP_PASSWORD).await;
        assert_login_failed_page(&reply);
        assert_eq!(app.session_count(), 0);
        assert_eq!(app.user_named("bob").temp_password_expires_at, expires_at);
        assert_audit(
            &app,
            &[r#"auth event=login_refused user="bob" reason=disabled peer=192.0.2.7"#],
        );
    }

    #[tokio::test]
    async fn an_enabled_user_logs_in_again() {
        let app = app_with_alice_bob_and_carol();
        app.disable_user("bob");
        app.enable_user("bob");
        let reply = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_redirect(&reply, "/");
    }

    #[tokio::test]
    async fn a_user_disabled_while_the_password_is_checked_gets_no_session() {
        let app = app_with_alice_bob_and_carol();
        let held = app.hold_hashing().await;
        let pending = app.spawn_send(post_request("/login"), &login_body("bob", VALID_PASSWORD));
        let_requests_run().await;
        assert!(!pending.is_finished());
        app.disable_user("bob");
        drop(held);
        let reply = pending.await.unwrap();
        assert_login_failed_page(&reply);
        assert_eq!(app.session_count(), 0);
        let retry = login_as(&app, "bob", VALID_PASSWORD).await;
        assert_throttled(&retry, "1");
    }

    #[tokio::test]
    async fn a_login_verified_before_the_user_was_disabled_gets_no_session() {
        let app = app_with_alice_bob_and_carol();
        let key = throttle_key("bob");
        let verified = verified_user(&app, "bob", VALID_PASSWORD).await;
        app.disable_user("bob");
        let reply = into_reply(finish_login(&app, key, &verified)).await;
        assert_login_failed_page(&reply);
        assert_eq!(app.session_count(), 0);
        assert_audit(
            &app,
            &[r#"auth event=login_failed user="bob" known=true peer=192.0.2.7"#],
        );
    }

    #[tokio::test]
    async fn the_old_cookie_of_a_disabled_user_is_signed_out() {
        let app = app_with_alice_bob_and_carol();
        let cookie = app.session_cookie_for("bob");
        assert!(is_signed_in(&app, &cookie).await);
        app.disable_user("bob");
        assert!(is_signed_out(&app, &cookie).await);
        let home = app.send(with_cookie(get_request("/"), &cookie), "").await;
        assert_redirect(&home, "/login");
    }

    async fn forward_auth_app_with_alice_and_bob() -> TestApp {
        let app = TestApp::forward_auth();
        forward_auth_get(&app, "/", "alice").await;
        forward_auth_get(&app, "/", "bob").await;
        app
    }

    #[tokio::test]
    async fn a_disabled_forward_auth_user_is_shown_the_disabled_page() {
        let app = forward_auth_app_with_alice_and_bob().await;
        app.disable_user("bob");
        let reply = forward_auth_get(&app, "/", "bob").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_eq!(reply.header(CONTENT_SECURITY_POLICY), Some(ui::PAGE_CSP));
        ui::assert_contract(&reply.body);
        let message = r#"<h1>帳號已停用</h1><p>你的帳號已被 admin 停用，不能使用這個 app。</p><p class="meta">需要恢復時，請聯絡 admin。</p>"#;
        assert!(reply.body.contains(message));
        assert!(reply.set_cookie().is_none());
        assert_eq!(app.user_count(), 2);
        let line =
            r#"auth event=access_denied reason=disabled_user method="GET" path="/" peer=10.0.0.1"#;
        assert_audited(&app, line);
    }

    #[tokio::test]
    async fn a_re_enabled_forward_auth_user_passes_again() {
        let app = forward_auth_app_with_alice_and_bob().await;
        app.disable_user("bob");
        assert_eq!(
            forward_auth_get(&app, "/", "bob").await.status,
            StatusCode::FORBIDDEN
        );
        app.enable_user("bob");
        let reply = forward_auth_get(&app, "/", "bob").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("bob"));
    }

    #[tokio::test]
    async fn an_untrusted_peer_naming_a_disabled_user_gets_no_disabled_page() {
        let app = forward_auth_app_with_alice_and_bob().await;
        app.disable_user("bob");
        let builder = with_remote_user(get_request("/"), "bob");
        let reply = app.send(builder, "").await;
        assert_rejected(&reply, "untrusted peer");
        assert_audited(
            &app,
            r#"auth event=access_denied reason=untrusted_peer method="GET" path="/" peer=192.0.2.7"#,
        );
    }

    #[tokio::test]
    async fn a_forward_auth_name_that_differs_only_in_case_from_a_disabled_user_gets_an_empty_403()
    {
        let app = forward_auth_app_with_alice_and_bob().await;
        app.disable_user("bob");
        let reply = forward_auth_get(&app, "/", "Bob").await;
        assert_rejected(&reply, "Bob");
        assert_eq!(app.user_count(), 2);
        let line = r#"auth event=access_denied reason=username_case_conflict method="GET" path="/" peer=10.0.0.1"#;
        assert_audited(&app, line);
    }

    #[tokio::test]
    async fn a_forward_auth_name_that_differs_only_in_case_from_an_enabled_user_gets_an_empty_403()
    {
        let app = forward_auth_app_with_alice_and_bob().await;
        for variant in ["Alice", "ALICE"] {
            let reply = forward_auth_get(&app, "/", variant).await;
            assert_rejected(&reply, variant);
        }
        assert_eq!(app.user_count(), 2);
        let line = r#"auth event=access_denied reason=username_case_conflict method="GET" path="/" peer=10.0.0.1"#;
        assert_audited(&app, line);
    }

    #[tokio::test]
    async fn a_forward_auth_name_matching_an_existing_user_exactly_still_passes() {
        let app = forward_auth_app_with_alice_and_bob().await;
        let reply = forward_auth_get(&app, "/", "alice").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(app.user_count(), 2);
    }
}
