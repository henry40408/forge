use super::address::{parse_address, same_server};
use super::{Admin, blocking, changes, form_value};
use crate::notify::Notifier;
use crate::pages::settings::{
    BAD_BASE_URL, BAD_NTFY_URL, BAD_PASSWORD, BAD_TOKEN, BAD_USERNAME, ENTER_PASSWORD, ENTER_TOKEN,
    ENTER_USERNAME, Invalid, Notice, NtfyForm, PASSWORD_SERVER_CHANGED, Section, SettingsRejected,
    SettingsView, SignIn, TOKEN_REQUIRED, TOKEN_SERVER_CHANGED, USERNAME_CHANGED, settings_page,
};
use crate::state::{AppState, lock_db};
use crate::store::channels::Service;
use crate::store::settings::{self, NtfyLogin, Settings};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use ui::Text;

const MAX_TOKEN: usize = 200;

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/settings/address", post(save_address))
        .route("/settings/ntfy", post(save_ntfy))
        .route("/settings/pushover", post(save_pushover));
    Router::new()
        .route("/settings", get(show))
        .merge(changes(posts))
}

async fn load(state: &AppState) -> Result<Settings, StatusCode> {
    let db = state.db.clone();
    blocking(move || settings::load(&lock_db(&db))).await
}

async fn show(
    Admin(current): Admin,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let settings = load(&state).await?;
    let view = SettingsView {
        notice: notice(&settings, params.get("saved").map(String::as_str)),
        ntfy: saved_ntfy(&settings),
        settings,
        rejected: None,
    };
    Ok(settings_page(current.viewer, &view))
}

fn notice(settings: &Settings, saved: Option<&str>) -> Option<Notice> {
    match saved? {
        "address" if settings.base_url.is_some() => Some(Notice::Address),
        "ntfy" if settings.ntfy_url.is_some() => Some(Notice::Ntfy),
        "pushover" if settings.pushover_token.is_some() => Some(Notice::Pushover),
        _ => None,
    }
}

fn saved_user(settings: &Settings) -> &str {
    match &settings.ntfy_login {
        NtfyLogin::Password { user, .. } => user,
        _ => "",
    }
}

fn saved_ntfy(settings: &Settings) -> NtfyForm {
    let sign_in = SignIn::of(&settings.ntfy_login);
    NtfyForm {
        url: settings.ntfy_url.clone().unwrap_or_default(),
        sign_in,
        user: saved_user(settings).to_owned(),
        keeps_secret: sign_in != SignIn::None,
        is_switched: false,
    }
}

struct Typed {
    url: String,
    sign_in: SignIn,
    user: String,
}

fn typed_ntfy(settings: &Settings, typed: Typed) -> NtfyForm {
    let Typed { url, sign_in, user } = typed;
    let keeps_secret = kept_login(settings, sign_in, (&url, &user)).is_ok();
    NtfyForm {
        url,
        sign_in,
        user,
        keeps_secret,
        is_switched: false,
    }
}

fn kept_login(
    settings: &Settings,
    sign_in: SignIn,
    (url, user): (&str, &str),
) -> Result<NtfyLogin, Invalid> {
    let saved = &settings.ntfy_login;
    let old_url = settings.ntfy_url.as_deref();
    let is_moved = !old_url.is_some_and(|old| same_server(old, url));
    match (sign_in, saved) {
        (SignIn::None, _) => Ok(NtfyLogin::None),
        (SignIn::Token, NtfyLogin::Token(_)) if is_moved => {
            Err(invalid("token", TOKEN_SERVER_CHANGED))
        }
        (SignIn::Token, NtfyLogin::Token(_)) => Ok(saved.clone()),
        (SignIn::Token, _) => Err(invalid("token", ENTER_TOKEN)),
        (SignIn::Password, NtfyLogin::Password { .. }) if is_moved => {
            Err(invalid("password", PASSWORD_SERVER_CHANGED))
        }
        (SignIn::Password, NtfyLogin::Password { .. }) if saved_user(settings) != user => {
            Err(invalid("password", USERNAME_CHANGED))
        }
        (SignIn::Password, NtfyLogin::Password { .. }) => Ok(saved.clone()),
        (SignIn::Password, _) => Err(invalid("password", ENTER_PASSWORD)),
    }
}

fn typed_user(body: &[u8]) -> String {
    form_value(body, "user").trim().to_owned()
}

fn sign_in_to_save(settings: &Settings, body: &[u8]) -> Result<SignIn, NtfyForm> {
    let known = SignIn::parse(&form_value(body, "login"));
    let is_switch = url::form_urlencoded::parse(body).any(|(key, _)| key == "switch");
    if let Some(sign_in) = known.filter(|_| !is_switch) {
        return Ok(sign_in);
    }
    let url = form_value(body, "url");
    let switched_to = SignIn::parse(&form_value(body, "switch")).filter(|_| known.is_some());
    let Some(sign_in) = switched_to else {
        let NtfyForm { sign_in, user, .. } = saved_ntfy(settings);
        return Err(typed_ntfy(settings, Typed { url, sign_in, user }));
    };
    let user = typed_user(body);
    let form = typed_ntfy(settings, Typed { url, sign_in, user });
    Err(NtfyForm {
        is_switched: true,
        ..form
    })
}

struct Saved {
    code: &'static str,
    service: Option<Service>,
}

fn invalid(field: &'static str, error: Text) -> Invalid {
    Invalid { field, error }
}

fn typed_token(body: &[u8]) -> Result<Option<String>, Invalid> {
    let token = form_value(body, "token").trim().to_owned();
    if token.is_empty() {
        return Ok(None);
    }
    if token.len() > MAX_TOKEN || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(invalid("token", BAD_TOKEN));
    }
    Ok(Some(token))
}

fn apply_address(settings: &mut Settings, body: &[u8]) -> Result<Saved, Invalid> {
    settings.base_url =
        Some(parse_address(&form_value(body, "url")).ok_or_else(|| invalid("url", BAD_BASE_URL))?);
    Ok(Saved {
        code: "address",
        service: None,
    })
}

fn apply_ntfy(settings: &mut Settings, body: &[u8], sign_in: SignIn) -> Result<Saved, Invalid> {
    let url =
        parse_address(&form_value(body, "url")).ok_or_else(|| invalid("url", BAD_NTFY_URL))?;
    settings.ntfy_login = match sign_in {
        SignIn::None => NtfyLogin::None,
        SignIn::Token => token_login(settings, body, &url)?,
        SignIn::Password => password_login(settings, body, &url)?,
    };
    settings.ntfy_url = Some(url);
    Ok(Saved {
        code: "ntfy",
        service: Some(Service::Ntfy),
    })
}

fn token_login(settings: &Settings, body: &[u8], url: &str) -> Result<NtfyLogin, Invalid> {
    match typed_token(body)? {
        Some(token) => Ok(NtfyLogin::Token(token)),
        None => kept_login(settings, SignIn::Token, (url, "")),
    }
}

fn password_login(settings: &Settings, body: &[u8], url: &str) -> Result<NtfyLogin, Invalid> {
    let user = typed_user(body);
    if user.is_empty() {
        return Err(invalid("user", ENTER_USERNAME));
    }
    if user.contains(':') || user.chars().any(char::is_control) {
        return Err(invalid("user", BAD_USERNAME));
    }
    let password = form_value(body, "password");
    if password.chars().any(char::is_control) {
        return Err(invalid("password", BAD_PASSWORD));
    }
    if password.is_empty() {
        return kept_login(settings, SignIn::Password, (url, &user));
    }
    Ok(NtfyLogin::Password { user, password })
}

fn apply_pushover(settings: &mut Settings, body: &[u8]) -> Result<Saved, Invalid> {
    if let Some(token) = typed_token(body)? {
        settings.pushover_token = Some(token);
    }
    if settings.pushover_token.is_none() {
        return Err(invalid("token", TOKEN_REQUIRED));
    }
    Ok(Saved {
        code: "pushover",
        service: Some(Service::Pushover),
    })
}

trait Apply: FnOnce(&mut Settings, &[u8]) -> Result<Saved, Invalid> + Send + 'static {}

impl<F> Apply for F where F: FnOnce(&mut Settings, &[u8]) -> Result<Saved, Invalid> + Send + 'static {}

async fn save(
    state: &AppState,
    body: Bytes,
    apply: impl Apply,
) -> Result<Result<Saved, Invalid>, StatusCode> {
    let db = state.db.clone();
    let notifier = state.notifier.clone();
    blocking(move || {
        let mut conn = lock_db(&db);
        let mut settings = settings::load(&conn)?;
        let applied = apply(&mut settings, &body);
        if let Ok(saved) = &applied {
            commit(&mut conn, &settings, (&notifier, saved.service))?;
        }
        Ok(applied)
    })
    .await
}

fn commit(
    conn: &mut Connection,
    settings: &Settings,
    (notifier, service): (&Notifier, Option<Service>),
) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    settings::save(&transaction, settings)?;
    if let Some(service) = service {
        notifier.retry_now(&transaction, service)?;
    }
    transaction.commit()
}

async fn submit(
    Admin(current): Admin,
    state: AppState,
    body: Bytes,
    (section, apply): (Section, impl Apply),
) -> Result<Response, StatusCode> {
    let typed_url = form_value(&body, "url");
    let sign_in = SignIn::parse(&form_value(&body, "login"));
    let user = typed_user(&body);
    let invalid = match save(&state, body, apply).await? {
        Ok(saved) => {
            let to = format!("/settings?saved={}", saved.code);
            return Ok(Redirect::to(&to).into_response());
        }
        Err(invalid) => invalid,
    };
    let settings = load(&state).await?;
    let ntfy = match sign_in.filter(|_| section == Section::Ntfy) {
        Some(sign_in) => {
            let url = typed_url.clone();
            typed_ntfy(&settings, Typed { url, sign_in, user })
        }
        None => saved_ntfy(&settings),
    };
    let view = SettingsView {
        ntfy,
        settings,
        notice: None,
        rejected: Some(SettingsRejected {
            section,
            invalid,
            typed_url,
        }),
    };
    let page = settings_page(current.viewer, &view);
    Ok((StatusCode::BAD_REQUEST, page).into_response())
}

async fn save_address(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(admin, state, body, (Section::Address, apply_address)).await
}

async fn save_ntfy(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let settings = load(&state).await?;
    let sign_in = match sign_in_to_save(&settings, &body) {
        Ok(sign_in) => sign_in,
        Err(ntfy) => {
            let view = SettingsView {
                ntfy,
                settings,
                notice: None,
                rejected: None,
            };
            return Ok(settings_page(admin.0.viewer, &view).into_response());
        }
    };
    let apply = move |settings: &mut Settings, body: &[u8]| apply_ntfy(settings, body, sign_in);
    submit(admin, state, body, (Section::Ntfy, apply)).await
}

async fn save_pushover(
    admin: Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(admin, state, body, (Section::Pushover, apply_pushover)).await
}
