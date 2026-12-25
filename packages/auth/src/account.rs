use crate::Viewer;
use crate::account_page::{ACCOUNT_PATH, AccountView, Done, account_page};
use crate::audit::Event;
use crate::authz;
use crate::cookies;
use crate::current_user::{password_change_redirect, signed_out_response};
use crate::identity::Identity;
use crate::pages::set_password_page;
use crate::password_policy::check_new_password;
use crate::routes::{
    Auth, FormFields, Outcome, ServerError, authenticate, current_identity, field, hash_password,
    now, retry_seconds, verify_password, wait_message,
};
use crate::sessions::{self, Keep};
use crate::throttle::{Room, throttle_key};
use crate::users::{self, User};
use axum::Form;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use rusqlite::Connection;
use std::net::SocketAddr;
use std::time::Duration;
use ui::{Lang, Text};

const WRONG_CURRENT_PASSWORD: Text = Text {
    en: "Wrong current password",
    zh: "目前的密碼錯誤",
};
const PASSWORDS_DIFFER: Text = Text {
    en: "The new passwords do not match",
    zh: "兩次輸入的新密碼不一致",
};
const SAME_AS_TEMP_PASSWORD: Text = Text {
    en: "The new password cannot match the temporary password",
    zh: "新密碼不能和臨時密碼相同",
};

pub(crate) struct SessionUser {
    user: User,
    token: String,
    lang: Lang,
}

impl SessionUser {
    fn viewer(&self) -> Viewer {
        authz::viewer_of(&self.user, true, self.lang)
    }

    fn keep(&self) -> Keep<'_> {
        Keep {
            user_id: self.user.id,
            token: &self.token,
        }
    }
}

impl FromRequestParts<Auth> for SessionUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &Auth) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let identity = current_identity(state, &parts.headers, peer)
            .map_err(|error| ServerError::from(error).into_response())?;
        if identity
            .as_ref()
            .is_some_and(Identity::needs_password_change)
        {
            return Err(password_change_redirect(state, parts, peer));
        }
        match identity {
            Some(Identity::Session { user, token }) => Ok(Self {
                user,
                token,
                lang: Lang::from_headers(&parts.headers),
            }),
            _ => Err(signed_out_response(state, parts, peer)),
        }
    }
}

pub(crate) struct PendingUser {
    user: User,
    token: String,
    lang: Lang,
}

impl PendingUser {
    fn password_set(&self, state: &Auth, peer: SocketAddr, token: &str, ended: usize) -> Response {
        state
            .login_throttle
            .forgive(throttle_key(&self.user.username));
        state.audit().record(Event::PasswordChanged {
            user: self.user.username.clone(),
            sessions_ended: ended,
            peer: peer.ip(),
        });
        (
            [(header::SET_COOKIE, cookies::set_session(token))],
            Redirect::to("/"),
        )
            .into_response()
    }
}

impl FromRequestParts<Auth> for PendingUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &Auth) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let identity = current_identity(state, &parts.headers, peer)
            .map_err(|error| ServerError::from(error).into_response())?;
        match identity {
            Some(Identity::Session { user, token }) if user.must_change_password => Ok(Self {
                user,
                token,
                lang: Lang::from_headers(&parts.headers),
            }),
            Some(_) => Err(Redirect::to(ACCOUNT_PATH).into_response()),
            None => Err(signed_out_response(state, parts, peer)),
        }
    }
}

pub(crate) struct PasswordChange<'a> {
    pub user_id: i64,
    pub verified_hash: &'a str,
    pub new_hash: &'a str,
    pub token: &'a str,
    pub now: i64,
}

pub(crate) enum Commit {
    Changed { token: String, ended: usize },
    HashChanged,
    SignedOut,
}

pub(crate) fn commit_password_change(
    conn: &Connection,
    change: &PasswordChange,
) -> rusqlite::Result<Commit> {
    let transaction = conn.unchecked_transaction()?;
    let replaced = users::replace_password_hash(
        &transaction,
        change.user_id,
        change.verified_hash,
        change.new_hash,
    )?;
    if !replaced {
        return Ok(Commit::HashChanged);
    }
    let keep = Keep {
        user_id: change.user_id,
        token: change.token,
    };
    let ended = sessions::end_others(&transaction, &keep, change.now)?;
    let Some(token) = sessions::rotate(&transaction, change.token)? else {
        return Ok(Commit::SignedOut);
    };
    transaction.commit()?;
    Ok(Commit::Changed { token, ended })
}

struct Context<'a> {
    state: &'a Auth,
    session: &'a SessionUser,
    peer: SocketAddr,
}

impl Context<'_> {
    fn username(&self) -> String {
        self.session.user.username.clone()
    }

    fn record(&self, event: Event) {
        self.state.audit().record(event);
    }

    fn page(&self, alert: Option<&str>, status: Option<Done>) -> rusqlite::Result<Html<String>> {
        let current_time = now();
        let devices = sessions::list(
            &self.state.lock_db(),
            self.session.user.id,
            &self.session.token,
            current_time,
        )?;
        Ok(account_page(&AccountView {
            shell: self.state.page,
            viewer: self.session.viewer(),
            alert,
            status,
            devices: &devices,
        }))
    }

    fn show(&self, status: Option<Done>) -> Result<Response, ServerError> {
        let page = self.page(None, status)?;
        Ok(account_response(StatusCode::OK, page))
    }

    fn rejected(&self, message: &str) -> Result<Response, ServerError> {
        let page = self.page(Some(message), None)?;
        Ok(account_response(StatusCode::BAD_REQUEST, page))
    }

    fn wrong_current_password(&self) -> Result<Response, ServerError> {
        self.record(Event::PasswordChangeFailed {
            user: self.username(),
            peer: self.peer.ip(),
        });
        self.rejected(WRONG_CURRENT_PASSWORD.get(self.session.lang))
    }

    fn throttled(&self, wait: Duration) -> Result<Response, ServerError> {
        let seconds = retry_seconds(wait);
        self.record(Event::PasswordChangeThrottled {
            user: self.username(),
            retry_after: seconds,
            peer: self.peer.ip(),
        });
        let alert = wait_message(seconds, self.session.lang);
        let page = self.page(Some(&alert), None)?;
        let mut response = account_response(StatusCode::TOO_MANY_REQUESTS, page);
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        Ok(response)
    }

    fn password_changed(&self, token: &str, ended: usize) -> Response {
        self.state
            .login_throttle
            .forgive(throttle_key(&self.session.user.username));
        self.record(Event::PasswordChanged {
            user: self.username(),
            sessions_ended: ended,
            peer: self.peer.ip(),
        });
        (
            [(header::SET_COOKIE, cookies::set_session(token))],
            redirect_done(Done::Password),
        )
            .into_response()
    }

    fn sessions_ended(&self, count: usize) {
        self.record(Event::SessionsEnded {
            user: self.username(),
            count,
            peer: self.peer.ip(),
        });
    }
}

pub(crate) fn account_response(status: StatusCode, page: Html<String>) -> Response {
    (
        status,
        [
            (header::CONTENT_SECURITY_POLICY, ui::PAGE_CSP),
            (header::CACHE_CONTROL, "no-store"),
        ],
        page,
    )
        .into_response()
}

fn redirect_done(done: Done) -> Redirect {
    Redirect::to(&format!("{ACCOUNT_PATH}?done={}", done.name()))
}

fn done_in(query: Option<&str>) -> Option<Done> {
    query?
        .split('&')
        .find_map(|pair| pair.strip_prefix("done="))
        .and_then(Done::from_name)
}

struct Submission {
    current_password: String,
    new_password: String,
}

fn read_new_password<'a>(fields: &'a FormFields, username: &str) -> Result<&'a str, Text> {
    let new_password = field(fields, "new_password");
    if new_password != field(fields, "new_password_confirmation") {
        return Err(PASSWORDS_DIFFER);
    }
    check_new_password(new_password, username).map_err(|problem| problem.message())?;
    Ok(new_password)
}

fn read_submission(fields: &FormFields, username: &str) -> Result<Submission, Text> {
    let new_password = read_new_password(fields, username)?;
    Ok(Submission {
        current_password: field(fields, "current_password").to_owned(),
        new_password: new_password.to_owned(),
    })
}

fn set_password_response(status: StatusCode, error: Option<&str>, lang: Lang) -> Response {
    account_response(status, set_password_page(error, lang))
}

pub(crate) async fn set_password_form(pending: PendingUser) -> Response {
    set_password_response(StatusCode::OK, None, pending.lang)
}

pub(crate) async fn set_password(
    pending: PendingUser,
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    parts: Parts,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    let new_password = match read_new_password(&fields, &pending.user.username) {
        Ok(new_password) => new_password.to_owned(),
        Err(message) => {
            let alert = Some(message.get(pending.lang));
            return Ok(set_password_response(
                StatusCode::BAD_REQUEST,
                alert,
                pending.lang,
            ));
        }
    };
    let Some(temp_hash) = pending.user.password_hash.clone() else {
        return Ok(signed_out_response(&state, &parts, peer));
    };
    if verify_password(&state, new_password.clone(), temp_hash.clone()).await? {
        let alert = Some(SAME_AS_TEMP_PASSWORD.get(pending.lang));
        let rejected = set_password_response(StatusCode::BAD_REQUEST, alert, pending.lang);
        return Ok(rejected);
    }
    let new_hash = hash_password(&state, new_password).await?;
    let change = PasswordChange {
        user_id: pending.user.id,
        verified_hash: &temp_hash,
        new_hash: &new_hash,
        token: &pending.token,
        now: now(),
    };
    let commit = commit_password_change(&state.lock_db(), &change)?;
    match commit {
        Commit::Changed { token, ended } => Ok(pending.password_set(&state, peer, &token, ended)),
        _ => Ok(signed_out_response(&state, &parts, peer)),
    }
}

pub(crate) async fn show(
    session: SessionUser,
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
) -> Result<Response, ServerError> {
    Context {
        state: &state,
        session: &session,
        peer,
    }
    .show(done_in(uri.query()))
}

pub(crate) async fn change_password(
    session: SessionUser,
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    parts: Parts,
    Form(fields): Form<FormFields>,
) -> Result<Response, ServerError> {
    let context = Context {
        state: &state,
        session: &session,
        peer,
    };
    let submission = match read_submission(&fields, &session.user.username) {
        Ok(submission) => submission,
        Err(message) => return context.rejected(message.get(session.lang)),
    };
    let key = throttle_key(&session.user.username);
    if let Err(wait) = state.login_throttle.claim(key, Room::Reserved, state.now()) {
        return context.throttled(wait);
    }
    let attempt = authenticate(
        &state,
        Some(session.user.clone()),
        submission.current_password,
    )
    .await?;
    let Outcome::Succeeded(User {
        password_hash: Some(verified_hash),
        ..
    }) = attempt
    else {
        return context.wrong_current_password();
    };
    let new_hash = hash_password(&state, submission.new_password).await?;
    let change = PasswordChange {
        user_id: session.user.id,
        verified_hash: &verified_hash,
        new_hash: &new_hash,
        token: &session.token,
        now: now(),
    };
    let commit = commit_password_change(&state.lock_db(), &change)?;
    match commit {
        Commit::Changed { token, ended } => Ok(context.password_changed(&token, ended)),
        Commit::HashChanged => context.wrong_current_password(),
        Commit::SignedOut => Ok(signed_out_response(&state, &parts, peer)),
    }
}

pub(crate) async fn end_device(
    session: SessionUser,
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(public_id): Path<String>,
) -> Result<Response, ServerError> {
    let ended = sessions::end_one(&state.lock_db(), &session.keep(), &public_id, now())?;
    if !ended {
        return Ok(Redirect::to(ACCOUNT_PATH).into_response());
    }
    Context {
        state: &state,
        session: &session,
        peer,
    }
    .sessions_ended(1);
    Ok(redirect_done(Done::Device).into_response())
}

pub(crate) async fn end_other_devices(
    session: SessionUser,
    State(state): State<Auth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Result<Response, ServerError> {
    let count = sessions::end_others(&state.lock_db(), &session.keep(), now())?;
    if count > 0 {
        Context {
            state: &state,
            session: &session,
            peer,
        }
        .sessions_ended(count);
    }
    Ok(redirect_done(Done::Others).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MIGRATIONS;
    use crate::sessions::{self, NewSession};
    use crate::users::{create_first_with_password, find_by_username};
    use db_migrate::open_in_memory;
    use rusqlite::{Connection, params};

    const DAY: i64 = 24 * 60 * 60;
    const START: i64 = 1_000_000;
    const OLD_HASH: &str = "old-hash";
    const NEW_HASH: &str = "new-hash";

    struct Fixture {
        conn: Connection,
        user_id: i64,
    }

    fn fixture() -> Fixture {
        let conn = open_in_memory(MIGRATIONS).unwrap();
        create_first_with_password(&conn, "alice", OLD_HASH).unwrap();
        let user_id = find_by_username(&conn, "alice").unwrap().unwrap().id;
        Fixture { conn, user_id }
    }

    fn start(conn: &Connection, user_id: i64, device: &str, now: i64) -> String {
        let stored_hash: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                [user_id],
                |row| row.get(0),
            )
            .unwrap();
        let new = NewSession {
            user_id,
            verified_hash: &stored_hash,
            device,
            now,
        };
        sessions::create(conn, &new)
            .unwrap()
            .expect("session was refused")
    }

    fn add_bob(conn: &Connection) -> i64 {
        conn.execute(
            "INSERT INTO users (username, password_hash) VALUES ('bob', 'bob-hash')",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn stored_hash(conn: &Connection, user_id: i64) -> Option<String> {
        conn.query_row(
            "SELECT password_hash FROM users WHERE id = ?1",
            [user_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn session_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap()
    }

    fn details_of(conn: &Connection, token: &str) -> (String, i64, i64, String) {
        conn.query_row(
            "SELECT public_id, created_at, last_seen_at, device FROM sessions WHERE token = ?1",
            [token],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    fn is_live(conn: &Connection, token: &str, now: i64) -> bool {
        sessions::find_user(conn, token, now).unwrap().is_some()
    }

    fn commit(conn: &mut Connection, change: &PasswordChange) -> Commit {
        commit_password_change(conn, change).unwrap()
    }

    fn change(user_id: i64, token: &str, now: i64) -> PasswordChange<'_> {
        PasswordChange {
            user_id,
            verified_hash: OLD_HASH,
            new_hash: NEW_HASH,
            token,
            now,
        }
    }

    #[test]
    fn a_change_replaces_the_hash_and_reports_the_ended_sessions() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "Chrome · macOS", START);
        start(&conn, user_id, "Safari · iOS", START + 1);
        start(&conn, user_id, "", START + 2);
        let Commit::Changed { token, ended } =
            commit(&mut conn, &change(user_id, &current, START + 3))
        else {
            panic!("the change was not committed");
        };
        assert_eq!(ended, 2);
        assert_ne!(token, current);
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(NEW_HASH));
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn the_current_session_is_rotated_in_place() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "Chrome · macOS", START);
        let before = details_of(&conn, &current);
        let Commit::Changed { token, .. } =
            commit(&mut conn, &change(user_id, &current, START + 5))
        else {
            panic!("the change was not committed");
        };
        assert_eq!(details_of(&conn, &token), before);
        assert!(!is_live(&conn, &current, START + 5));
        assert!(is_live(&conn, &token, START + 5));
    }

    #[test]
    fn other_sessions_of_the_user_are_ended_and_other_users_are_untouched() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "", START);
        let other = start(&conn, user_id, "", START + 1);
        let bob = add_bob(&conn);
        let bobs = start(&conn, bob, "", START + 2);
        commit(&mut conn, &change(user_id, &current, START + 3));
        assert!(!is_live(&conn, &other, START + 3));
        assert!(is_live(&conn, &bobs, START + 3));
        assert_eq!(stored_hash(&conn, bob).as_deref(), Some("bob-hash"));
    }

    #[test]
    fn a_change_with_no_other_session_ends_none() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "", START);
        let Commit::Changed { ended, .. } =
            commit(&mut conn, &change(user_id, &current, START + 1))
        else {
            panic!("the change was not committed");
        };
        assert_eq!(ended, 0);
    }

    #[test]
    fn expired_sessions_are_removed_but_not_counted() {
        let Fixture { mut conn, user_id } = fixture();
        start(&conn, user_id, "", START);
        start(&conn, user_id, "", START + 2 * DAY);
        let current = start(&conn, user_id, "", START + 3 * DAY);
        let now = START + 7 * DAY;
        let Commit::Changed { ended, .. } = commit(&mut conn, &change(user_id, &current, now))
        else {
            panic!("the change was not committed");
        };
        assert_eq!(ended, 1);
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn a_stale_verified_hash_changes_nothing() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "Chrome · macOS", START);
        let other = start(&conn, user_id, "Safari · iOS", START + 1);
        conn.execute(
            "UPDATE users SET password_hash = 'replaced-hash' WHERE id = ?1",
            [user_id],
        )
        .unwrap();
        let outcome = commit(&mut conn, &change(user_id, &current, START + 2));
        assert!(matches!(outcome, Commit::HashChanged));
        assert_eq!(
            stored_hash(&conn, user_id).as_deref(),
            Some("replaced-hash")
        );
        assert!(is_live(&conn, &current, START + 2));
        assert!(is_live(&conn, &other, START + 2));
    }

    #[test]
    fn a_missing_current_session_rolls_back_the_hash_and_the_ended_sessions() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "", START);
        let other = start(&conn, user_id, "", START + 1);
        sessions::delete(&conn, &current).unwrap();
        let outcome = commit(&mut conn, &change(user_id, &current, START + 2));
        assert!(matches!(outcome, Commit::SignedOut));
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(OLD_HASH));
        assert!(is_live(&conn, &other, START + 2));
    }

    #[test]
    fn a_token_that_never_existed_is_signed_out() {
        let Fixture { mut conn, user_id } = fixture();
        let other = start(&conn, user_id, "", START);
        let outcome = commit(&mut conn, &change(user_id, "missing", START + 1));
        assert!(matches!(outcome, Commit::SignedOut));
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(OLD_HASH));
        assert!(is_live(&conn, &other, START + 1));
    }

    #[test]
    fn an_expired_current_session_cannot_change_the_password() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "", START);
        let other = start(&conn, user_id, "", START + 3 * DAY);
        let now = START + 7 * DAY;
        let outcome = commit(&mut conn, &change(user_id, &current, now));
        assert!(matches!(outcome, Commit::SignedOut));
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(OLD_HASH));
        assert!(is_live(&conn, &other, now));
    }

    #[test]
    fn a_passwordless_user_is_never_changed() {
        let Fixture { mut conn, .. } = fixture();
        conn.execute("INSERT INTO users (username) VALUES ('carol')", [])
            .unwrap();
        let carol = find_by_username(&conn, "carol").unwrap().unwrap().id;
        conn.execute(
            "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES ('t', 'p', ?1, ?2, ?2)",
            params![carol, START],
        )
        .unwrap();
        let outcome = commit(&mut conn, &change(carol, "t", START + 1));
        assert!(matches!(outcome, Commit::HashChanged));
        assert_eq!(stored_hash(&conn, carol), None);
        assert_eq!(session_count(&conn), 1);
    }

    #[test]
    fn the_connection_stays_usable_after_a_rollback() {
        let Fixture { mut conn, user_id } = fixture();
        let current = start(&conn, user_id, "", START);
        let missing = commit(&mut conn, &change(user_id, "missing", START + 1));
        assert!(matches!(missing, Commit::SignedOut));
        let retried = commit(&mut conn, &change(user_id, &current, START + 2));
        assert!(matches!(retried, Commit::Changed { .. }));
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(NEW_HASH));
    }

    fn force_change_with_temp(conn: &Connection, user_id: i64, expires_at: Option<i64>) {
        conn.execute(
            "UPDATE users SET must_change_password = 1, temp_password_expires_at = ?2 WHERE id = ?1",
            params![user_id, expires_at],
        )
        .unwrap();
    }

    fn forced_change_of(conn: &Connection, user_id: i64) -> (bool, Option<i64>) {
        let user = users::find_by_id(conn, user_id).unwrap().unwrap();
        (user.must_change_password, user.temp_password_expires_at)
    }

    #[test]
    fn setting_a_new_password_over_a_used_temp_clears_the_forced_change_and_rotates_the_session() {
        let Fixture { mut conn, user_id } = fixture();
        force_change_with_temp(&conn, user_id, None);
        let current = start(&conn, user_id, "Chrome · macOS", START);
        let other = start(&conn, user_id, "Safari · iOS", START + 1);
        let Commit::Changed { token, ended } =
            commit(&mut conn, &change(user_id, &current, START + 2))
        else {
            panic!("the change was not committed");
        };
        assert_eq!(ended, 1);
        assert_eq!(forced_change_of(&conn, user_id), (false, None));
        assert_eq!(stored_hash(&conn, user_id).as_deref(), Some(NEW_HASH));
        assert!(is_live(&conn, &token, START + 2));
        assert!(!is_live(&conn, &other, START + 2));
    }

    #[test]
    fn setting_a_new_password_over_an_unused_temp_clears_the_expiry_too() {
        let Fixture { mut conn, user_id } = fixture();
        force_change_with_temp(&conn, user_id, Some(START + DAY));
        let current = start(&conn, user_id, "", START);
        let outcome = commit(&mut conn, &change(user_id, &current, START + 1));
        assert!(matches!(outcome, Commit::Changed { .. }));
        assert_eq!(forced_change_of(&conn, user_id), (false, None));
    }

    #[test]
    fn a_temp_password_reissued_meanwhile_keeps_the_forced_change_and_the_new_temp() {
        let Fixture { mut conn, user_id } = fixture();
        force_change_with_temp(&conn, user_id, None);
        let current = start(&conn, user_id, "", START);
        conn.execute(
            "UPDATE users SET password_hash = 'reissued-hash', temp_password_expires_at = ?2 WHERE id = ?1",
            params![user_id, START + DAY],
        )
        .unwrap();
        let outcome = commit(&mut conn, &change(user_id, &current, START + 1));
        assert!(matches!(outcome, Commit::HashChanged));
        assert_eq!(forced_change_of(&conn, user_id), (true, Some(START + DAY)));
        assert_eq!(
            stored_hash(&conn, user_id).as_deref(),
            Some("reissued-hash")
        );
    }
}
