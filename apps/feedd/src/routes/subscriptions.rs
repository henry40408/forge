use crate::discover::{self, Resolved};
use crate::ingest::{self, FetchOutcome, SaveOutcome};
use crate::level::Level;
use crate::net::Fetcher;
use crate::opml::{self, OpmlEntry, OpmlError};
use crate::pages::subscriptions::{
    ImportSummary, Messages, SubscriptionRow, display_name, manage_page, unsubscribe_page,
};
use crate::rotation::batch_start;
use crate::state::{AppState, now};
use crate::store::favicons;
use crate::store::feeds::{self, FeedFields};
use crate::store::{levels, subscriptions};
use crate::url_input::normalize_user_url;
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use tokio::task::JoinError;
use ui::{Lang, Text};
use url::Url;

const FORM_BODY_LIMIT: usize = 16 * 1024;
const IMPORT_BODY_LIMIT: usize = 2 * 1024 * 1024;
const IMPORT_FILE_LIMIT: usize = 1024 * 1024;
const OPML_FIELD: &str = "file";
const MANAGE_PATH: &str = "/subscriptions";
const INVALID_URL: Text = Text {
    en: "Invalid URL. Enter an http or https URL.",
    zh: "網址無效，請輸入 http 或 https 網址",
};
const ALREADY_SUBSCRIBED: Text = Text {
    en: "You already subscribe to this feed",
    zh: "已經訂閱過這個 feed",
};

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route(
            "/subscriptions",
            post(subscribe).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route(
            "/subscriptions/import",
            post(import).layer(DefaultBodyLimit::max(IMPORT_BODY_LIMIT)),
        )
        .route("/subscriptions/{feed_id}/delete", post(unsubscribe))
        .route(
            "/subscriptions/{feed_id}/level",
            post(change_level).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new()
        .route("/subscriptions", get(manage))
        .route("/subscriptions/export", get(export))
        .route("/subscriptions/{feed_id}/delete", get(confirm_unsubscribe))
        .merge(changes)
}

struct ServerError;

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

impl From<std::io::Error> for ServerError {
    fn from(error: std::io::Error) -> Self {
        forge_log::log!("export error: {error}");
        Self
    }
}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

async fn manage(
    State(state): State<AppState>,
    current: CurrentUser,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, ServerError> {
    let messages = Messages {
        import_summary: import_summary(&params),
        ..Messages::default()
    };
    render_manage(&state, &current, &messages)
}

fn import_summary(params: &HashMap<String, String>) -> Option<ImportSummary> {
    let count = |name: &str| params.get(name)?.parse::<u32>().ok();
    Some(ImportSummary {
        imported: count("imported")?,
        skipped: count("skipped")?,
    })
}

fn render_manage(
    state: &AppState,
    current: &CurrentUser,
    messages: &Messages,
) -> Result<Html<String>, ServerError> {
    let rows = load_rows(&state.lock_db(), current.id)?;
    Ok(manage_page(current.viewer, &rows, messages, now()))
}

fn rejected(
    state: &AppState,
    current: &CurrentUser,
    messages: &Messages,
) -> Result<Response, ServerError> {
    let page = render_manage(state, current, messages)?;
    Ok((StatusCode::BAD_REQUEST, page).into_response())
}

fn load_rows(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<SubscriptionRow>> {
    let versions = favicons::versions_for_user(conn, user_id)?;
    let rows = subscriptions::list_for_user(conn, user_id, batch_start(now()))?
        .into_iter()
        .map(|subscription| SubscriptionRow {
            favicon_version: versions.get(&subscription.feed_id).copied(),
            subscription,
        })
        .collect();
    Ok(rows)
}

enum SubscribeOutcome {
    Subscribed,
    Rejected(String),
}

impl SubscribeOutcome {
    fn rejected(message: Text, lang: Lang) -> Self {
        Self::Rejected(message.get(lang).to_owned())
    }
}

async fn subscribe(
    State(state): State<AppState>,
    current: CurrentUser,
    body: Bytes,
) -> Result<Response, ServerError> {
    let raw = form_value(&body, "url");
    match try_subscribe(&state, &current, &raw).await? {
        SubscribeOutcome::Subscribed => Ok(Redirect::to(MANAGE_PATH).into_response()),
        SubscribeOutcome::Rejected(reason) => {
            let messages = Messages {
                subscribe_error: Some(&reason),
                subscribe_url: &raw,
                ..Messages::default()
            };
            rejected(&state, &current, &messages)
        }
    }
}

fn form_value(body: &[u8], name: &str) -> String {
    url::form_urlencoded::parse(body)
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

async fn try_subscribe(
    state: &AppState,
    current: &CurrentUser,
    raw: &str,
) -> Result<SubscribeOutcome, ServerError> {
    let lang = current.viewer.lang;
    let Some(url) = normalize_user_url(raw) else {
        return Ok(SubscribeOutcome::rejected(INVALID_URL, lang));
    };
    if subscriptions::is_subscribed(&state.lock_db(), current.id, url.as_str())? {
        return Ok(SubscribeOutcome::rejected(ALREADY_SUBSCRIBED, lang));
    }
    match resolve_feed(state.fetcher.clone(), url).await? {
        Resolved::Rejected(error) => Ok(SubscribeOutcome::Rejected(error.message(lang))),
        Resolved::Feed { url, outcome } => subscribe_to(state, current, &url, outcome),
    }
}

fn subscribe_to(
    state: &AppState,
    current: &CurrentUser,
    url: &Url,
    outcome: FetchOutcome,
) -> Result<SubscribeOutcome, ServerError> {
    let newly_subscribed = store_subscription(&mut state.lock_db(), current.id, url, outcome)?;
    if !newly_subscribed {
        let lang = current.viewer.lang;
        return Ok(SubscribeOutcome::rejected(ALREADY_SUBSCRIBED, lang));
    }
    state.worker.wake();
    Ok(SubscribeOutcome::Subscribed)
}

async fn resolve_feed(fetcher: Fetcher, url: Url) -> Result<Resolved, JoinError> {
    tokio::task::spawn_blocking(move || discover::resolve(&fetcher, &url)).await
}

fn store_subscription(
    conn: &mut Connection,
    user_id: i64,
    url: &Url,
    outcome: FetchOutcome,
) -> rusqlite::Result<bool> {
    let now = now();
    let (title, site_url) = names_for(url, &outcome);
    let new_feed = NewFeed {
        url: url.as_str(),
        title: &title,
        site_url: &site_url,
        title_from_opml: false,
    };
    let tx = conn.transaction()?;
    let Some(feed_id) = add_feed_for(&tx, user_id, &new_feed)? else {
        return Ok(false);
    };
    let save = SaveOutcome {
        feed_id,
        feed_url: url.as_str(),
        outcome: &outcome,
        now,
    };
    ingest::save_outcome(&tx, &save)?;
    tx.commit()?;
    Ok(true)
}

fn names_for(url: &Url, outcome: &FetchOutcome) -> (String, String) {
    match outcome {
        FetchOutcome::Parsed { feed, .. } => (feed.title.clone(), feed.site_url.to_string()),
        _ => (url.to_string(), origin_of(url)),
    }
}

fn origin_of(url: &Url) -> String {
    url.join("/").map_or_else(|_| url.to_string(), String::from)
}

struct NewFeed<'a> {
    url: &'a str,
    title: &'a str,
    site_url: &'a str,
    title_from_opml: bool,
}

fn add_feed_for(conn: &Connection, user_id: i64, feed: &NewFeed) -> rusqlite::Result<Option<i64>> {
    let fields = FeedFields {
        url: feed.url,
        title: feed.title,
        site_url: feed.site_url,
        icon_url: None,
        etag: None,
        last_modified: None,
        title_from_opml: feed.title_from_opml,
    };
    feeds::insert_for_user(conn, user_id, &fields)
}

async fn import(
    State(state): State<AppState>,
    current: CurrentUser,
    multipart: Multipart,
) -> Result<Response, ServerError> {
    let entries = match read_entries(multipart).await {
        Ok(entries) => entries,
        Err(error) => return reject_import(&state, &current, &error),
    };
    let summary = import_entries(&mut state.lock_db(), current.id, &entries)?;
    if summary.imported > 0 {
        state.worker.wake();
    }
    let target = format!(
        "{MANAGE_PATH}?imported={}&skipped={}",
        summary.imported, summary.skipped
    );
    Ok(Redirect::to(&target).into_response())
}

fn reject_import(
    state: &AppState,
    current: &CurrentUser,
    error: &OpmlError,
) -> Result<Response, ServerError> {
    let messages = Messages {
        import_error: Some(error.message(current.viewer.lang)),
        ..Messages::default()
    };
    rejected(state, current, &messages)
}

async fn read_entries(mut multipart: Multipart) -> Result<Vec<OpmlEntry>, OpmlError> {
    let bytes = read_file_field(&mut multipart).await?;
    opml::parse_opml(&bytes)
}

async fn read_file_field(multipart: &mut Multipart) -> Result<Vec<u8>, OpmlError> {
    while let Some(mut field) = multipart.next_field().await.map_err(upload_error)? {
        if field.name() == Some(OPML_FIELD) {
            return read_limited(&mut field).await;
        }
    }
    Err(OpmlError::Invalid)
}

async fn read_limited(field: &mut Field<'_>) -> Result<Vec<u8>, OpmlError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(upload_error)? {
        if bytes.len() + chunk.len() > IMPORT_FILE_LIMIT {
            return Err(OpmlError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn upload_error(error: MultipartError) -> OpmlError {
    match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => OpmlError::TooLarge,
        _ => OpmlError::Invalid,
    }
}

fn import_entries(
    conn: &mut Connection,
    user_id: i64,
    entries: &[OpmlEntry],
) -> rusqlite::Result<ImportSummary> {
    let tx = conn.transaction()?;
    let mut batch = ImportBatch {
        user_id,
        seen: HashSet::new(),
    };
    let mut summary = ImportSummary {
        imported: 0,
        skipped: 0,
    };
    for entry in entries {
        if import_entry(&tx, &mut batch, entry)? {
            summary.imported += 1;
        } else {
            summary.skipped += 1;
        }
    }
    tx.commit()?;
    Ok(summary)
}

struct ImportBatch {
    user_id: i64,
    seen: HashSet<String>,
}

fn import_entry(
    conn: &Connection,
    batch: &mut ImportBatch,
    entry: &OpmlEntry,
) -> rusqlite::Result<bool> {
    let Some(url) = entry
        .feed_url
        .as_ref()
        .and_then(|url| normalize_user_url(url.as_str()))
    else {
        return Ok(false);
    };
    if !batch.seen.insert(url.to_string()) {
        return Ok(false);
    }
    let site_url = entry
        .site_url
        .clone()
        .map_or_else(|| origin_of(&url), String::from);
    let new_feed = NewFeed {
        url: url.as_str(),
        title: &entry.title,
        site_url: &site_url,
        title_from_opml: !entry.title.is_empty(),
    };
    Ok(add_feed_for(conn, batch.user_id, &new_feed)?.is_some())
}

async fn export(
    State(state): State<AppState>,
    current: CurrentUser,
) -> Result<Response, ServerError> {
    let listed = subscriptions::list_for_user(&state.lock_db(), current.id, batch_start(now()))?;
    let entries: Vec<OpmlEntry> = listed
        .iter()
        .map(|subscription| OpmlEntry {
            title: display_name(subscription),
            feed_url: Url::parse(&subscription.feed_url).ok(),
            site_url: Url::parse(&subscription.site_url).ok(),
        })
        .collect();
    let document = opml::write_opml(&entries)?;
    Ok((
        [
            (CONTENT_TYPE, "text/x-opml; charset=utf-8"),
            (
                CONTENT_DISPOSITION,
                r#"attachment; filename="subscriptions.opml""#,
            ),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        document,
    )
        .into_response())
}

fn feed_id_from(path: Result<Path<i64>, PathRejection>) -> Option<i64> {
    path.ok().map(|Path(feed_id)| feed_id)
}

async fn confirm_unsubscribe(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, ServerError> {
    let Some(feed_id) = feed_id_from(path) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let rows = load_rows(&state.lock_db(), current.id)?;
    let found = rows.iter().find(|row| row.subscription.feed_id == feed_id);
    match found {
        Some(row) => Ok(unsubscribe_page(current.viewer, row).into_response()),
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

async fn unsubscribe(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, ServerError> {
    let Some(feed_id) = feed_id_from(path) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    remove_subscription(&state.lock_db(), current.id, feed_id)?;
    Ok(Redirect::to(MANAGE_PATH).into_response())
}

fn remove_subscription(conn: &Connection, user_id: i64, feed_id: i64) -> rusqlite::Result<()> {
    subscriptions::unsubscribe(conn, user_id, feed_id)?;
    Ok(())
}

async fn change_level(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
    body: Bytes,
) -> Result<Response, ServerError> {
    let Some(feed_id) = feed_id_from(path) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let Some(level) = Level::parse(&form_value(&body, "level")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    if !apply_level(&state.lock_db(), current.id, feed_id, level)? {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    Ok(Redirect::to(&format!("{MANAGE_PATH}#feed-{feed_id}")).into_response())
}

fn apply_level(
    conn: &Connection,
    user_id: i64,
    feed_id: i64,
    level: Level,
) -> rusqlite::Result<bool> {
    if !levels::owns_feed(conn, user_id, feed_id)? {
        return Ok(false);
    }
    levels::set(conn, user_id, feed_id, level)?;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::net::Fetcher;
    use crate::routes;
    use crate::state::AppState;
    use crate::store::test_support::add_user;
    use crate::worker::{self, Wake};
    use auth::Auth;
    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use axum::http::header::{ACCEPT_LANGUAGE, CONTENT_TYPE};
    use axum::http::request::Builder;
    use axum::response::Response;
    use std::net::SocketAddr;
    use std::sync::mpsc::Receiver;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;
    use ui::Lang;

    const PROXY: &str = "10.0.0.1:4000";
    const STRANGER: &str = "192.0.2.7:4000";

    pub struct App {
        pub state: AppState,
        pub wakes: Receiver<Wake>,
        router: Router,
    }

    impl App {
        pub fn new() -> App {
            App::with_fetcher(Fetcher::without_discovery())
        }

        pub fn with_fetcher(fetcher: Fetcher) -> App {
            let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
            let db = Arc::new(Mutex::new(conn));
            let proxy = PROXY.parse::<SocketAddr>().unwrap().ip();
            let auth = Auth::new(Arc::clone(&db), vec![proxy], crate::html::page).unwrap();
            let (worker, wakes) = worker::channel();
            let state = AppState::new(auth, db, fetcher, worker);
            let router = routes::router(state.clone());
            App {
                state,
                wakes,
                router,
            }
        }

        pub fn add_user(&self, username: &str) -> i64 {
            add_user(&self.state.lock_db(), username)
        }

        pub fn count(&self, table: &str) -> i64 {
            let sql = format!("SELECT count(*) FROM {table}");
            self.state
                .lock_db()
                .query_row(&sql, [], |row| row.get(0))
                .unwrap()
        }

        pub async fn send(&self, request: Request<Body>) -> Response {
            self.router.clone().oneshot(request).await.unwrap()
        }
    }

    fn accept_language(lang: Lang) -> &'static str {
        match lang {
            Lang::En => "en",
            Lang::ZhHant => "zh-TW",
        }
    }

    pub fn request(user: &str, method: &str, uri: &str) -> Builder {
        request_in(user, method, uri, Lang::ZhHant)
    }

    pub fn request_in(user: &str, method: &str, uri: &str, lang: Lang) -> Builder {
        let proxy = PROXY.parse::<SocketAddr>().unwrap();
        Request::builder()
            .method(method)
            .uri(uri)
            .header("remote-user", user)
            .header("sec-fetch-site", "same-origin")
            .header(ACCEPT_LANGUAGE, accept_language(lang))
            .extension(ConnectInfo(proxy))
    }

    pub fn anonymous(method: &str, uri: &str) -> Request<Body> {
        anonymous_in(method, uri, Lang::ZhHant)
    }

    pub fn anonymous_in(method: &str, uri: &str, lang: Lang) -> Request<Body> {
        let stranger = STRANGER.parse::<SocketAddr>().unwrap();
        Request::builder()
            .method(method)
            .uri(uri)
            .header("sec-fetch-site", "same-origin")
            .header(ACCEPT_LANGUAGE, accept_language(lang))
            .extension(ConnectInfo(stranger))
            .body(Body::empty())
            .unwrap()
    }

    pub fn get(user: &str, uri: &str) -> Request<Body> {
        get_in(user, uri, Lang::ZhHant)
    }

    pub fn get_in(user: &str, uri: &str, lang: Lang) -> Request<Body> {
        request_in(user, "GET", uri, lang)
            .body(Body::empty())
            .unwrap()
    }

    pub fn post_form(user: &str, uri: &str, fields: &[(&str, &str)]) -> Request<Body> {
        form_request(request(user, "POST", uri), fields)
    }

    pub fn form_request(builder: Builder, fields: &[(&str, &str)]) -> Request<Body> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        builder
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    }

    pub async fn text(response: Response) -> String {
        let is_page = response
            .headers()
            .get(CONTENT_TYPE)
            .is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"));
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8(bytes.to_vec()).unwrap();
        if is_page {
            ui::assert_contract(&body);
        }
        body
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::test_support::{App, anonymous, get, post_form, request, text};
    use crate::html::feed_display_name;
    use crate::ingest::{self, SaveOutcome};
    use crate::net::test_server::{TestServer, response};
    use crate::net::{Conditional, Fetcher};
    use crate::opml::parse_opml;
    use crate::rotation::batch_start;
    use crate::state::now;
    use crate::store::articles::{self, NewArticle};
    use crate::store::favicons::{self, Icon};
    use crate::store::feeds::{self, FeedFields};
    use crate::worker::Wake;
    use axum::body::Body;
    use axum::http::header::{
        CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION, REFERRER_POLICY,
    };
    use axum::http::{Request, StatusCode};
    use std::net::TcpListener;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;
    use ui::PAGE_CSP;

    const BOUNDARY: &str = "feedreaderboundary";
    const MIB: usize = 1024 * 1024;
    const DAY: i64 = 86_400;
    const SLOW_FETCH: Duration = Duration::from_secs(10);
    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example Feed</title><link>https://example.com/</link><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item><item><guid>b</guid><title>Second</title><pubDate>Wed, 02 Nov 2022 10:00:00 +0000</pubDate><description>two</description></item></channel></rss>"#;
    const RSS_BLANK_TITLE: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>  </title><link>https://example.com/</link><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item></channel></rss>"#;
    const FETCH_TIME: i64 = 1_700_000_000;
    pub(crate) const RSS_LINK: &str =
        r#"<link rel="alternate" type="application/rss+xml" href="/feed.xml">"#;
    const NESTED_OPML: &str = r#"<?xml version="1.0"?><opml version="2.0"><body>
        <outline text="Tech"><outline text="Programming">
            <outline type="rss" text="Deep Feed" xmlUrl="https://deep.example/feed.xml" htmlUrl="https://deep.example/"/>
        </outline><outline type="rss" text="Mid Feed" xmlUrl="https://mid.example/rss"/></outline>
        <outline type="rss" text="Top Feed" xmlUrl="https://top.example/atom.xml"/>
        <outline type="rss" text="Top Again" xmlUrl="https://top.example/atom.xml#again"/>
        <outline type="rss" text="Known Feed" xmlUrl="https://known.example/rss"/>
        <outline type="rss" text="Bad Feed" xmlUrl="ftp://bad.example/rss"/>
    </body></opml>"#;
    const DOCTYPE_EXTERNAL: &[u8] =
        include_bytes!("../../tests/fixtures/opml/doctype-external-entity.opml");
    const DOCTYPE_BOMB: &[u8] =
        include_bytes!("../../tests/fixtures/opml/doctype-entity-bomb.opml");

    fn feed_server() -> TestServer {
        TestServer::start(|_| response("200 OK", &[], RSS.as_bytes()))
    }

    fn html_server() -> TestServer {
        TestServer::start(|_| response("200 OK", &[], b"<html><body>hello</body></html>"))
    }

    fn status_server(status: &'static str) -> TestServer {
        TestServer::start(move |_| response(status, &[], b""))
    }

    fn multipart(user: &str, uri: &str, field: &str, bytes: &[u8]) -> Request<Body> {
        let head = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"feeds.opml\"\r\nContent-Type: text/x-opml\r\n\r\n"
        );
        let mut body = head.into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
        request(user, "POST", uri)
            .header(
                CONTENT_TYPE,
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .body(Body::from(body))
            .unwrap()
    }

    fn upload(user: &str, bytes: &[u8]) -> Request<Body> {
        multipart(user, "/subscriptions/import", "file", bytes)
    }

    fn subscribe_request(user: &str, url: &str) -> Request<Body> {
        post_form(user, "/subscriptions", &[("url", url)])
    }

    fn location(response: &axum::response::Response) -> &str {
        response.headers()[LOCATION].to_str().unwrap()
    }

    fn add_feed(app: &App, user_id: i64, url: &str, title: &str) -> i64 {
        let conn = app.state.lock_db();
        let fields = FeedFields {
            url,
            title,
            site_url: "https://site.example/",
            icon_url: None,
            etag: None,
            last_modified: None,
            title_from_opml: false,
        };
        feeds::insert_for_user(&conn, user_id, &fields)
            .unwrap()
            .unwrap()
    }

    fn named_opml(name: Option<&str>, url: &str) -> String {
        let name_attribute = name.map_or_else(String::new, |name| format!(r#" text="{name}""#));
        format!(
            r#"<?xml version="1.0"?><opml version="2.0"><body><outline type="rss"{name_attribute} xmlUrl="{url}"/></body></opml>"#
        )
    }

    async fn import_then_fetch(app: &App, server: &TestServer, user: &str, opml: &str) {
        app.send(upload(user, opml.as_bytes())).await;
        fetch_pending(app, server);
    }

    fn fetch_pending(app: &App, server: &TestServer) {
        let fetcher = server.fetcher();
        let pending = feeds::pending_feeds(&app.state.lock_db()).unwrap();
        for feed in pending {
            let outcome = ingest::fetch_feed(&fetcher, &feed.url, &Conditional::default());
            let mut conn = app.state.lock_db();
            let tx = conn.transaction().unwrap();
            let save = SaveOutcome {
                feed_id: feed.id,
                feed_url: &feed.url,
                outcome: &outcome,
                now: FETCH_TIME,
            };
            ingest::save_outcome(&tx, &save).unwrap();
            tx.commit().unwrap();
        }
    }

    fn stored_title(app: &App, feed_url: &str) -> String {
        app.state
            .lock_db()
            .query_row(
                "SELECT title FROM feeds WHERE url = ?1",
                [feed_url],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn opml_name_survives_a_fetch_with_a_different_feed_title() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml").to_string();
        import_then_fetch(&app, &server, "alice", &named_opml(Some("My Name"), &url)).await;
        assert_eq!(stored_title(&app, &url), "My Name");
    }

    #[tokio::test]
    async fn opml_name_survives_a_fetch_with_a_blank_feed_title() {
        let server = TestServer::start(|_| response("200 OK", &[], RSS_BLANK_TITLE.as_bytes()));
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml").to_string();
        import_then_fetch(&app, &server, "alice", &named_opml(Some("My Name"), &url)).await;
        assert_eq!(stored_title(&app, &url), "My Name");
    }

    #[tokio::test]
    async fn unnamed_opml_entry_shows_the_url_then_the_feed_title() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml").to_string();
        app.send(upload("alice", named_opml(None, &url).as_bytes()))
            .await;
        let before = stored_title(&app, &url);
        assert_eq!(feed_display_name(&before, &url), url);
        fetch_pending(&app, &server);
        assert_eq!(stored_title(&app, &url), "Example Feed");
    }

    #[tokio::test]
    async fn export_writes_the_opml_name_after_a_fetch() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml").to_string();
        import_then_fetch(&app, &server, "alice", &named_opml(Some("My Name"), &url)).await;
        let body = text(app.send(get("alice", "/subscriptions/export")).await).await;
        let entries = parse_opml(body.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "My Name");
    }

    fn add_article(app: &App, feed_id: i64, key: &str) {
        let article = NewArticle {
            dedup_key: key,
            title: key,
            url: None,
            published_at: 10,
            fetched_at: 10,
            content: "",
        };
        articles::insert_new(&app.state.lock_db(), feed_id, &article).unwrap();
    }

    fn stored_articles(app: &App, user_id: i64) -> i64 {
        app.state
            .lock_db()
            .query_row(
                "SELECT count(*) FROM articles a JOIN feeds f ON f.id = a.feed_id WHERE f.user_id = ?1",
                [user_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn assert_nothing_created(app: &App) {
        assert_eq!(app.count("feeds"), 0);
    }

    async fn rejected_page(app: &App, request: Request<Body>) -> String {
        let response = app.send(request).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[CONTENT_SECURITY_POLICY], PAGE_CSP);
        assert_eq!(response.headers()[REFERRER_POLICY], "no-referrer");
        text(response).await
    }

    #[tokio::test]
    async fn subscribing_shows_the_check_time_at_once() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml");
        app.send(subscribe_request("alice", url.as_str())).await;
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains(">1 分鐘前</time>檢查 · "));
        assert!(page.contains(" 天前</time>更新</div>"));
        assert!(!page.contains("等待第一次抓取"));
    }

    #[tokio::test]
    async fn imported_feed_shows_only_waiting_until_its_first_fetch() {
        let app = App::new();
        app.add_user("alice");
        let opml = named_opml(Some("Pending"), "https://pending.example/feed.xml");
        app.send(upload("alice", opml.as_bytes())).await;
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains(r#"<div class="meta"><div>等待第一次抓取</div>"#));
        assert!(!page.contains("檢查 · "));
    }

    #[tokio::test]
    async fn subscribing_redirects_and_lists_the_site() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        let alice = app.add_user("alice");
        let url = server.url("/feed.xml");
        let response = app.send(subscribe_request("alice", url.as_str())).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/subscriptions");
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("<span>Example Feed</span></span></a>"));
        assert!(page.contains(url.as_str()));
        assert!(page.contains("正常"));
        assert_eq!(stored_articles(&app, alice), 2);
        assert_eq!(app.wakes.try_recv(), Ok(Wake::NewFeeds));
    }

    #[tokio::test]
    async fn database_stays_usable_while_a_feed_is_being_fetched() {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let server = TestServer::start(move |_| {
            gate.lock().unwrap().recv_timeout(SLOW_FETCH).unwrap();
            response("200 OK", &[], RSS.as_bytes())
        });
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml");
        let subscribing = app.send(subscribe_request("alice", url.as_str()));
        let browsing = async {
            let page = app.send(get("alice", "/subscriptions")).await;
            release.send(()).unwrap();
            page.status()
        };
        let (subscribed, browsed) = tokio::join!(subscribing, browsing);
        assert_eq!(browsed, StatusCode::OK);
        assert_eq!(subscribed.status(), StatusCode::SEE_OTHER);
    }

    #[tokio::test]
    async fn page_that_is_not_a_feed_creates_nothing() {
        let server = html_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/blog");
        let page = rejected_page(&app, subscribe_request("alice", url.as_str())).await;
        assert!(page.contains(r#"<p role="alert">網頁裡找不到 RSS 或 Atom feed</p>"#));
        assert!(page.contains(&format!(r#"value="{url}""#)));
        assert_nothing_created(&app);
        assert!(app.wakes.try_recv().is_err());
    }

    pub(crate) fn site_with_feed_link(link: &str) -> TestServer {
        let home = format!("<!DOCTYPE html><html><head>{link}</head><body>hi</body></html>");
        TestServer::start(move |request| match request.path.as_str() {
            "/" => response("200 OK", &[], home.as_bytes()),
            "/feed.xml" => response("200 OK", &[], RSS.as_bytes()),
            _ => response("404 Not Found", &[], b""),
        })
    }

    fn feed_urls(app: &App) -> Vec<String> {
        let conn = app.state.lock_db();
        let mut statement = conn.prepare("SELECT url FROM feeds ORDER BY id").unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[tokio::test]
    async fn pasting_a_site_address_subscribes_to_its_linked_feed() {
        let server = site_with_feed_link(RSS_LINK);
        let app = App::with_fetcher(server.fetcher());
        let alice = app.add_user("alice");
        let response = app
            .send(subscribe_request("alice", server.url("/").as_str()))
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/subscriptions");
        assert_eq!(feed_urls(&app), [server.url("/feed.xml").to_string()]);
        assert_eq!(stored_articles(&app, alice), 2);
        assert_eq!(app.wakes.try_recv(), Ok(Wake::NewFeeds));
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("<span>Example Feed</span></span></a>"));
    }

    #[tokio::test]
    async fn pasting_the_site_address_again_after_discovery_is_a_duplicate() {
        let server = site_with_feed_link(RSS_LINK);
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let home = server.url("/");
        app.send(subscribe_request("alice", home.as_str())).await;
        assert!(app.wakes.try_recv().is_ok());
        let changes_before = app.state.lock_db().total_changes();
        let page = rejected_page(&app, subscribe_request("alice", home.as_str())).await;
        assert!(page.contains("已經訂閱過這個 feed"));
        assert_eq!(app.state.lock_db().total_changes(), changes_before);
        assert_eq!(app.count("feeds"), 1);
        assert!(app.wakes.try_recv().is_err());
    }

    #[tokio::test]
    async fn discovered_feed_that_is_already_subscribed_is_rejected_and_changes_nothing() {
        let server = site_with_feed_link(RSS_LINK);
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let feed = server.url("/feed.xml");
        app.send(subscribe_request("alice", feed.as_str())).await;
        assert!(app.wakes.try_recv().is_ok());
        let changes_before = app.state.lock_db().total_changes();
        let page = rejected_page(&app, subscribe_request("alice", server.url("/").as_str())).await;
        assert!(page.contains(r#"<p role="alert">已經訂閱過這個 feed</p>"#));
        assert_eq!(app.state.lock_db().total_changes(), changes_before);
        assert_eq!(app.count("feeds"), 1);
        assert_eq!(app.count("articles"), 2);
        assert!(app.wakes.try_recv().is_err());
    }

    #[tokio::test]
    async fn two_users_discovering_the_same_feed_get_independent_rows() {
        let server = site_with_feed_link(RSS_LINK);
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        app.add_user("bob");
        for user in ["alice", "bob"] {
            app.send(subscribe_request(user, server.url("/").as_str()))
                .await;
        }
        assert_eq!(app.count("feeds"), 2);
    }

    #[tokio::test]
    async fn discovered_feed_that_is_blocked_or_missing_creates_nothing() {
        let cases = [
            (
                r#"<link rel="alternate" type="application/rss+xml" href="http://192.168.1.1/feed">"#,
                "位址不允許（私有或本機網路）",
            ),
            (
                r#"<link rel="alternate" type="application/atom+xml" href="/missing.xml">"#,
                "伺服器回應 HTTP 404",
            ),
        ];
        for (link, reason) in cases {
            let server = site_with_feed_link(link);
            let app = App::with_fetcher(server.fetcher());
            app.add_user("alice");
            let page =
                rejected_page(&app, subscribe_request("alice", server.url("/").as_str())).await;
            assert!(page.contains(&format!(r#"<p role="alert">{reason}</p>"#)));
            assert_nothing_created(&app);
            assert!(app.wakes.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn broken_feed_reports_the_parse_error_instead_of_no_feed_found() {
        let truncated = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>x"#;
        let server = TestServer::start(move |_| response("200 OK", &[], truncated.as_bytes()));
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml");
        let page = rejected_page(&app, subscribe_request("alice", url.as_str())).await;
        assert!(page.contains(r#"<p role="alert">無法解析 XML</p>"#));
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn http_error_creates_nothing() {
        let server = status_server("404 Not Found");
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/missing.xml");
        let page = rejected_page(&app, subscribe_request("alice", url.as_str())).await;
        assert!(page.contains("伺服器回應 HTTP 404"));
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn unreachable_host_creates_nothing() {
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let app = App::with_fetcher(Fetcher::with_test_origin(closed));
        app.add_user("alice");
        let url = format!("http://origin.test:{}/feed.xml", closed.port());
        let page = rejected_page(&app, subscribe_request("alice", &url)).await;
        assert!(page.contains("無法連線"));
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn private_address_is_blocked_and_creates_nothing() {
        let app = App::new();
        app.add_user("alice");
        let url = "http://192.168.1.1/feed";
        let page = rejected_page(&app, subscribe_request("alice", url)).await;
        assert!(page.contains(r#"<p role="alert">位址不允許（私有或本機網路）</p>"#));
        assert!(page.contains(r#"value="http://192.168.1.1/feed""#));
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn invalid_input_is_rejected_and_echoed_escaped() {
        let app = App::new();
        app.add_user("alice");
        for raw in ["ftp://example.com/feed", "", r#""><script>x</script>"#] {
            let page = rejected_page(&app, subscribe_request("alice", raw)).await;
            assert!(page.contains("網址無效"), "{raw}");
            assert!(!page.contains("<script>x"), "{raw}");
        }
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn duplicate_subscription_is_rejected_without_fetching() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml");
        app.send(subscribe_request("alice", url.as_str())).await;
        let page = rejected_page(&app, subscribe_request("alice", url.as_str())).await;
        assert!(page.contains(r#"<p role="alert">已經訂閱過這個 feed</p>"#));
        assert_eq!(server.requests().len(), 1);
        assert_eq!(app.count("feeds"), 1);
    }

    #[tokio::test]
    async fn two_users_subscribing_to_the_same_feed_get_independent_rows() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        let alice = app.add_user("alice");
        let bob = app.add_user("bob");
        let url = server.url("/feed.xml");
        for user in ["alice", "bob"] {
            app.send(subscribe_request(user, url.as_str())).await;
        }
        assert_eq!(app.count("feeds"), 2);
        assert_eq!(app.count("articles"), 4);
        assert_eq!(stored_articles(&app, alice), 2);
        assert_eq!(stored_articles(&app, bob), 2);
    }

    #[tokio::test]
    async fn failed_first_save_rolls_back_feed_and_subscription() {
        let failures = [
            "CREATE TRIGGER inject BEFORE UPDATE ON feeds BEGIN SELECT RAISE(ABORT, 'injected'); END",
            "CREATE TRIGGER inject BEFORE INSERT ON articles BEGIN SELECT RAISE(ABORT, 'injected'); END",
        ];
        for failure in failures {
            let server = feed_server();
            let app = App::with_fetcher(server.fetcher());
            app.add_user("alice");
            app.state.lock_db().execute_batch(failure).unwrap();
            let url = server.url("/feed.xml");
            let response = app.send(subscribe_request("alice", url.as_str())).await;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert_nothing_created(&app);
            assert_eq!(app.count("articles"), 0);
            assert!(app.wakes.try_recv().is_err());
            app.state
                .lock_db()
                .execute_batch("DROP TRIGGER inject")
                .unwrap();
            let retry = app.send(subscribe_request("alice", url.as_str())).await;
            assert_eq!(retry.status(), StatusCode::SEE_OTHER, "{failure}");
            assert_eq!(app.count("feeds"), 1);
        }
    }

    #[tokio::test]
    async fn import_flattens_categories_and_skips_unusable_entries() {
        let app = App::new();
        let alice = app.add_user("alice");
        add_feed(&app, alice, "https://known.example/rss", "Known");
        let response = app.send(upload("alice", NESTED_OPML.as_bytes())).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/subscriptions?imported=3&skipped=3");
        assert_eq!(app.count("feeds"), 4);
        let not_pending = "SELECT count(*) FROM feeds WHERE fetch_status != 'pending'";
        let fetched: i64 = app
            .state
            .lock_db()
            .query_row(not_pending, [], |row| row.get(0))
            .unwrap();
        assert_eq!(fetched, 0);
        assert_eq!(app.wakes.try_recv(), Ok(Wake::NewFeeds));
    }

    type LevelColumns = (String, Option<i64>);

    fn level_columns(app: &App, feed_url: &str) -> LevelColumns {
        app.state
            .lock_db()
            .query_row(
                "SELECT level, counting_since FROM feeds WHERE url = ?1",
                [feed_url],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn a_new_subscription_is_automatic_and_counts_from_its_first_fetch() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml");
        let before = now();
        app.send(subscribe_request("alice", url.as_str())).await;
        let (level, counting_since) = level_columns(&app, url.as_str());
        assert_eq!(level, "auto");
        let counting_since = counting_since.unwrap();
        assert!(counting_since >= before && counting_since <= now());
        let counted =
            "SELECT count(*) FROM articles WHERE fetched_at > (SELECT counting_since FROM feeds)";
        let backlog: i64 = app
            .state
            .lock_db()
            .query_row(counted, [], |row| row.get(0))
            .unwrap();
        assert_eq!(backlog, 0);
        assert_eq!(stored_articles(&app, 1), 2);
    }

    #[tokio::test]
    async fn imported_subscriptions_are_automatic_and_start_counting_at_their_first_fetch() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        app.add_user("alice");
        let url = server.url("/feed.xml").to_string();
        app.send(upload("alice", named_opml(Some("Name"), &url).as_bytes()))
            .await;
        assert_eq!(level_columns(&app, &url), ("auto".to_owned(), None));
        fetch_pending(&app, &server);
        let fetched = ("auto".to_owned(), Some(FETCH_TIME));
        assert_eq!(level_columns(&app, &url), fetched);
    }

    #[tokio::test]
    async fn every_imported_entry_starts_automatic() {
        let app = App::new();
        app.add_user("alice");
        app.send(upload("alice", NESTED_OPML.as_bytes())).await;
        let started = "SELECT count(*) FROM feeds WHERE level = 'auto' AND counting_since IS NULL";
        let count: i64 = app
            .state
            .lock_db()
            .query_row(started, [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 4);
        assert_eq!(app.count("feeds"), 4);
    }

    #[tokio::test]
    async fn another_users_copy_of_an_imported_url_is_not_a_skip() {
        let app = App::new();
        app.add_user("alice");
        let bob = app.add_user("bob");
        add_feed(&app, bob, "https://shared.example/rss", "Bob");
        let opml = named_opml(Some("Shared"), "https://shared.example/rss");
        let first = app.send(upload("alice", opml.as_bytes())).await;
        assert_eq!(location(&first), "/subscriptions?imported=1&skipped=0");
        let again = app.send(upload("alice", opml.as_bytes())).await;
        assert_eq!(location(&again), "/subscriptions?imported=0&skipped=1");
        assert_eq!(app.count("feeds"), 2);
    }

    #[tokio::test]
    async fn import_names_feeds_and_falls_back_to_origin_for_site() {
        let app = App::new();
        app.add_user("alice");
        app.send(upload("alice", NESTED_OPML.as_bytes())).await;
        let sites: Vec<(String, String)> = {
            let conn = app.state.lock_db();
            let mut statement = conn
                .prepare("SELECT title, site_url FROM feeds ORDER BY title")
                .unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let pair = |title: &str, site: &str| (title.to_owned(), site.to_owned());
        assert!(sites.contains(&pair("Deep Feed", "https://deep.example/")));
        assert!(sites.contains(&pair("Mid Feed", "https://mid.example/")));
    }

    #[tokio::test]
    async fn import_result_and_failures_are_shown_on_the_management_page() {
        let app = App::new();
        app.add_user("alice");
        let response = app.send(upload("alice", NESTED_OPML.as_bytes())).await;
        let target = location(&response).to_owned();
        app.state
            .lock_db()
            .execute(
                "UPDATE feeds SET fetch_status = 'failed', fetch_error = '找不到主機 <b>' WHERE url = 'https://mid.example/rss'",
                [],
            )
            .unwrap();
        let page = text(app.send(get("alice", &target)).await).await;
        assert!(page.contains("已匯入 4 個訂閱，略過 2 個（網址無效、檔案內重複或已經訂閱）。"));
        assert!(page.contains(r#"<span class="error">失敗</span>"#));
        assert!(!page.contains("找不到主機"));
        assert!(page.contains("等待第一次抓取"));
    }

    #[tokio::test]
    async fn import_summary_query_with_garbage_is_ignored() {
        let app = App::new();
        app.add_user("alice");
        for query in [
            "imported=x&skipped=1",
            "imported=1",
            "skipped=1",
            "imported=-1&skipped=0",
        ] {
            let page = text(
                app.send(get("alice", &format!("/subscriptions?{query}")))
                    .await,
            )
            .await;
            assert!(!page.contains(r#"role="status""#), "{query}");
        }
        let shown = text(
            app.send(get("alice", "/subscriptions?imported=2&skipped=0"))
                .await,
        )
        .await;
        assert!(shown.contains(r#"<p role="status">已匯入 2 個訂閱。</p>"#));
    }

    fn opml_with_size(total: usize) -> Vec<u8> {
        let prefix = r#"<opml><body><outline text=""#;
        let suffix = r#"" xmlUrl="https://e.example/f"/></body></opml>"#;
        let padding = "x".repeat(total - prefix.len() - suffix.len());
        format!("{prefix}{padding}{suffix}").into_bytes()
    }

    #[tokio::test]
    async fn import_accepts_exactly_one_mebibyte() {
        let app = App::new();
        app.add_user("alice");
        let response = app.send(upload("alice", &opml_with_size(MIB))).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/subscriptions?imported=1&skipped=0");
    }

    #[tokio::test]
    async fn import_rejects_more_than_one_mebibyte() {
        let app = App::new();
        app.add_user("alice");
        let page = rejected_page(&app, upload("alice", &opml_with_size(MIB + 1))).await;
        assert!(page.contains(r#"<h2>OPML</h2><p role="alert">檔案超過 1 MB</p>"#));
        assert_nothing_created(&app);
        assert!(app.wakes.try_recv().is_err());
    }

    #[tokio::test]
    async fn import_rejects_bodies_beyond_the_request_limit() {
        let app = App::new();
        app.add_user("alice");
        let page = rejected_page(&app, upload("alice", &vec![b'x'; 3 * MIB])).await;
        assert!(page.contains("檔案超過 1 MB"));
        assert_nothing_created(&app);
    }

    fn opml_with_items(count: usize) -> Vec<u8> {
        let items: String = (0..count)
            .map(|index| format!(r#"<outline xmlUrl="https://f{index}.example/rss"/>"#))
            .collect();
        format!("<opml><body>{items}</body></opml>").into_bytes()
    }

    #[tokio::test]
    async fn import_accepts_1000_items_and_rejects_1001() {
        let app = App::new();
        app.add_user("alice");
        let page = rejected_page(&app, upload("alice", &opml_with_items(1001))).await;
        assert!(page.contains("超過 1000 個項目"));
        assert_nothing_created(&app);
        let response = app.send(upload("alice", &opml_with_items(1000))).await;
        assert_eq!(
            location(&response),
            "/subscriptions?imported=1000&skipped=0"
        );
        assert_eq!(app.count("feeds"), 1000);
    }

    #[tokio::test]
    async fn import_rejects_doctype_in_any_form() {
        let app = App::new();
        app.add_user("alice");
        for file in [DOCTYPE_EXTERNAL, DOCTYPE_BOMB] {
            let page = rejected_page(&app, upload("alice", file)).await;
            assert!(page.contains("OPML 不得包含 DTD"));
        }
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn import_rejects_non_opml_and_missing_file() {
        let app = App::new();
        app.add_user("alice");
        let page = rejected_page(&app, upload("alice", b"<html></html>")).await;
        assert!(page.contains("不是有效的 OPML 檔"));
        let other = multipart(
            "alice",
            "/subscriptions/import",
            "other",
            NESTED_OPML.as_bytes(),
        );
        let page = rejected_page(&app, other).await;
        assert!(page.contains("不是有效的 OPML 檔"));
        assert_nothing_created(&app);
    }

    #[tokio::test]
    async fn export_lists_only_own_subscriptions_and_escapes() {
        let app = App::new();
        let alice = app.add_user("alice");
        let bob = app.add_user("bob");
        let title = r#"A & <B> "q""#;
        add_feed(&app, alice, "https://a.example/rss", title);
        add_feed(&app, bob, "https://b.example/rss", "Bobs Private Feed");
        let response = app.send(get("alice", "/subscriptions/export")).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/x-opml; charset=utf-8"
        );
        assert_eq!(
            response.headers()[CONTENT_DISPOSITION],
            r#"attachment; filename="subscriptions.opml""#
        );
        let body = text(response).await;
        assert!(!body.contains("Bobs Private Feed"));
        assert!(!body.contains("<B>"));
        let entries = parse_opml(body.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, title);
        assert_eq!(
            entries[0].feed_url.as_ref().map(url::Url::as_str),
            Some("https://a.example/rss")
        );
        assert_eq!(
            entries[0].site_url.as_ref().map(url::Url::as_str),
            Some("https://site.example/")
        );
    }

    #[tokio::test]
    async fn export_leaves_out_every_level() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feeds = [
            ("https://a.example/rss", "now"),
            ("https://b.example/rss", "normal"),
            ("https://c.example/rss", "less"),
            ("https://d.example/rss", "saved"),
        ];
        for (url, level) in feeds {
            let feed = add_feed(&app, alice, url, "Site");
            set_state(&app, feed, level);
        }
        let body = text(app.send(get("alice", "/subscriptions/export")).await).await;
        assert_eq!(body.matches("<outline ").count(), 4);
        for level_word in ["level", "less", "saved", "auto", "層級", "較少", "收藏"] {
            assert!(!body.contains(level_word), "{level_word}");
        }
        let outline = body
            .lines()
            .find(|line| line.contains("a.example"))
            .unwrap();
        let expected = r#"<outline type="rss" text="Site" title="Site" xmlUrl="https://a.example/rss" htmlUrl="https://site.example/"/>"#;
        assert_eq!(outline.trim(), expected);
        assert_eq!(parse_opml(body.as_bytes()).unwrap().len(), 4);
    }

    #[tokio::test]
    async fn export_of_an_empty_list_is_still_an_opml_document() {
        let app = App::new();
        app.add_user("alice");
        let body = text(app.send(get("alice", "/subscriptions/export")).await).await;
        assert_eq!(parse_opml(body.as_bytes()).unwrap(), Vec::new());
    }

    #[tokio::test]
    async fn unsubscribe_confirmation_shows_the_site_and_changes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice <Blog>");
        add_article(&app, feed, "one");
        let before = app.state.lock_db().total_changes();
        let uri = format!("/subscriptions/{feed}/delete");
        let response = app.send(get("alice", &uri)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let page = text(response).await;
        assert!(page.contains("<span>Alice &lt;Blog&gt;</span>"));
        assert!(page.contains("https://a.example/rss"));
        assert!(page.contains(&format!(r#"<form method="post" action="{uri}">"#)));
        assert_eq!(app.state.lock_db().total_changes(), before);
        assert_eq!(app.count("feeds"), 1);
        assert_eq!(stored_articles(&app, alice), 1);
    }

    #[tokio::test]
    async fn unsubscribe_confirmation_is_not_found_for_foreign_missing_or_malformed_ids() {
        let app = App::new();
        let alice = app.add_user("alice");
        app.add_user("bob");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        for uri in [
            format!("/subscriptions/{feed}/delete"),
            "/subscriptions/999/delete".to_owned(),
            "/subscriptions/abc/delete".to_owned(),
        ] {
            let response = app.send(get("bob", &uri)).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        let owner = app
            .send(get("alice", &format!("/subscriptions/{feed}/delete")))
            .await;
        assert_eq!(owner.status(), StatusCode::OK);
    }

    fn unsubscribe_request(user: &str, feed_id: i64) -> Request<Body> {
        post_form(user, &format!("/subscriptions/{feed_id}/delete"), &[])
    }

    #[tokio::test]
    async fn unsubscribing_removes_only_the_users_own_row_with_its_articles_and_favicon() {
        let app = App::new();
        let alice = app.add_user("alice");
        let bob = app.add_user("bob");
        let alices_shared = add_feed(&app, alice, "https://shared.example/rss", "Shared");
        let bobs_shared = add_feed(&app, bob, "https://shared.example/rss", "Shared");
        let solo = add_feed(&app, alice, "https://solo.example/rss", "Solo");
        add_article(&app, alices_shared, "shared-article");
        add_article(&app, bobs_shared, "shared-article");
        add_article(&app, solo, "solo-article");
        favicons::store(
            &app.state.lock_db(),
            solo,
            Icon {
                content_type: "image/png",
                body: b"\x89PNG",
            },
            1,
        )
        .unwrap();
        assert_eq!(app.count("feeds"), 3);
        assert_eq!(app.count("articles"), 3);

        let response = app.send(unsubscribe_request("alice", alices_shared)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/subscriptions");
        assert_eq!(stored_articles(&app, alice), 1);
        assert_eq!(stored_articles(&app, bob), 1);
        assert_eq!(app.count("feeds"), 2);
        assert_eq!(app.count("articles"), 2);

        app.send(unsubscribe_request("alice", solo)).await;
        assert_eq!(stored_articles(&app, alice), 0);
        assert_eq!(app.count("feeds"), 1);
        assert_eq!(app.count("articles"), 1);
        assert_eq!(app.count("favicons"), 0);

        app.send(unsubscribe_request("bob", bobs_shared)).await;
        assert_eq!(app.count("feeds"), 0);
        assert_eq!(app.count("articles"), 0);
    }

    #[tokio::test]
    async fn unsubscribing_from_a_foreign_feed_is_idempotent_and_changes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        app.add_user("bob");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        add_article(&app, feed, "one");
        let response = app.send(unsubscribe_request("bob", feed)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(app.count("feeds"), 1);
        assert_eq!(stored_articles(&app, alice), 1);
        let missing = app.send(unsubscribe_request("bob", 999)).await;
        assert_eq!(missing.status(), StatusCode::SEE_OTHER);
        app.send(unsubscribe_request("alice", feed)).await;
        assert_eq!(app.count("feeds"), 0);
    }

    fn level_request(user: &str, feed_id: i64, value: &str) -> Request<Body> {
        post_form(
            user,
            &format!("/subscriptions/{feed_id}/level"),
            &[("level", value)],
        )
    }

    fn feed_state(app: &App, feed_id: i64) -> String {
        app.state
            .lock_db()
            .query_row("SELECT level FROM feeds WHERE id = ?1", [feed_id], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn set_state(app: &App, feed_id: i64, level: &str) {
        app.state
            .lock_db()
            .execute(
                "UPDATE feeds SET level = ?2 WHERE id = ?1",
                rusqlite::params![feed_id, level],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn choosing_a_level_stores_it_and_returns_to_that_row() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        for level in ["now", "normal", "less", "saved", "auto"] {
            let response = app.send(level_request("alice", feed, level)).await;
            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{level}");
            assert_eq!(location(&response), format!("/subscriptions#feed-{feed}"));
            assert_eq!(feed_state(&app, feed), level);
        }
    }

    #[tokio::test]
    async fn pressing_the_pressed_button_is_a_redirect_that_writes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        let automatic = add_feed(&app, alice, "https://a.example/rss", "Auto");
        let by_hand = add_feed(&app, alice, "https://b.example/rss", "Manual");
        set_state(&app, by_hand, "saved");
        let settled = app.state.lock_db().total_changes();
        for (feed, value) in [(automatic, "auto"), (by_hand, "saved")] {
            let response = app.send(level_request("alice", feed, value)).await;
            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{value}");
            assert_eq!(location(&response), format!("/subscriptions#feed-{feed}"));
        }
        assert_eq!(app.state.lock_db().total_changes(), settled);
        assert_eq!(feed_state(&app, automatic), "auto");
        assert_eq!(feed_state(&app, by_hand), "saved");
    }

    #[tokio::test]
    async fn an_unknown_level_is_a_bad_request_and_changes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        let settled = app.state.lock_db().total_changes();
        for value in ["", "daily", "weekly", "Auto", "now ", "manual", "自動"] {
            let response = app.send(level_request("alice", feed, value)).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{value:?}");
        }
        let missing = post_form("alice", &format!("/subscriptions/{feed}/level"), &[]);
        assert_eq!(app.send(missing).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(app.state.lock_db().total_changes(), settled);
    }

    #[tokio::test]
    async fn another_users_or_a_missing_feed_is_not_found_and_changes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        app.add_user("bob");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        set_state(&app, feed, "less");
        let settled = app.state.lock_db().total_changes();
        for value in ["auto", "now", "normal", "less", "saved"] {
            let foreign = app.send(level_request("bob", feed, value)).await;
            assert_eq!(foreign.status(), StatusCode::NOT_FOUND, "{value}");
            let missing = app.send(level_request("alice", feed + 99, value)).await;
            assert_eq!(missing.status(), StatusCode::NOT_FOUND, "{value}");
        }
        let malformed = app.send(post_form(
            "alice",
            "/subscriptions/abc/level",
            &[("level", "now")],
        ));
        assert_eq!(malformed.await.status(), StatusCode::NOT_FOUND);
        assert_eq!(app.state.lock_db().total_changes(), settled);
        assert_eq!(feed_state(&app, feed), "less");
    }

    #[tokio::test]
    async fn a_level_form_beyond_the_form_limit_is_rejected_and_changes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        let padding = "x".repeat(17 * 1024);
        let oversized = post_form(
            "alice",
            &format!("/subscriptions/{feed}/level"),
            &[("level", "saved"), ("padding", &padding)],
        );
        let response = app.send(oversized).await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(feed_state(&app, feed), "auto");
    }

    #[tokio::test]
    async fn the_management_page_follows_each_change() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("層級：自動（目前是正常）"));
        assert!(page.contains(r#"value="auto" aria-pressed="true""#));
        app.send(level_request("alice", feed, "saved")).await;
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("層級：只收藏"));
        assert!(page.contains(r#"value="saved" aria-pressed="true""#));
        assert_eq!(page.matches(r#"aria-pressed="true""#).count(), 1);
        app.send(level_request("alice", feed, "auto")).await;
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("層級：自動（目前是正常）"));
        assert!(page.contains(r#"value="auto" aria-pressed="true""#));
    }

    #[tokio::test]
    async fn the_management_page_links_each_name_to_its_site_page() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains(&format!(
            r#"<li id="feed-{feed}"><div><a href="/sites/{feed}">"#
        )));
        assert!(!page.contains("https://site.example/"));
    }

    #[tokio::test]
    async fn cross_site_posts_are_forbidden_and_change_nothing() {
        let server = feed_server();
        let app = App::with_fetcher(server.fetcher());
        let alice = app.add_user("alice");
        let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
        let url = server.url("/feed.xml");
        let delete_uri = format!("/subscriptions/{feed}/delete");
        let attempts = [
            post_form("alice", "/subscriptions", &[("url", url.as_str())]),
            upload("alice", NESTED_OPML.as_bytes()),
            post_form("alice", &delete_uri, &[]),
            level_request("alice", feed, "saved"),
        ];
        for attempt in attempts {
            let (mut parts, body) = attempt.into_parts();
            parts
                .headers
                .insert("sec-fetch-site", "cross-site".parse().unwrap());
            let response = app.send(Request::from_parts(parts, body)).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        assert_eq!(app.count("feeds"), 1);
        assert_eq!(feed_state(&app, feed), "auto");
        assert!(server.requests().is_empty());
        assert!(app.wakes.try_recv().is_err());
    }

    #[tokio::test]
    async fn management_page_shows_favicon_or_first_letter() {
        let app = App::new();
        let alice = app.add_user("alice");
        let with_icon = add_feed(&app, alice, "https://a.example/rss", "Alpha");
        add_feed(&app, alice, "https://b.example/rss", "Beta");
        let icon = Icon {
            content_type: "image/png",
            body: b"\x89PNG",
        };
        favicons::store(&app.state.lock_db(), with_icon, icon, 77).unwrap();
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains(&format!(r#"src="/favicons/{with_icon}?v=77""#)));
        assert!(
            page.contains(
                r#"<span class="icon" aria-hidden="true">B</span><span>Beta</span></span>"#
            )
        );
        assert!(!page.contains("data:"));
    }

    #[tokio::test]
    async fn management_page_only_lists_own_subscriptions() {
        let app = App::new();
        let alice = app.add_user("alice");
        let bob = app.add_user("bob");
        add_feed(&app, alice, "https://a.example/rss", "Alice Private");
        add_feed(&app, bob, "https://b.example/rss", "Bob Private");
        let page = text(app.send(get("bob", "/subscriptions")).await).await;
        assert!(page.contains("Bob Private"));
        assert!(!page.contains("Alice Private"));
    }

    #[tokio::test]
    async fn empty_management_page_shows_guidance() {
        let app = App::new();
        app.add_user("alice");
        let page = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(page.contains("還沒有任何訂閱。"));
    }

    #[tokio::test]
    async fn anonymous_visitors_cannot_use_any_route() {
        let app = App::new();
        for (method, uri) in [
            ("GET", "/subscriptions"),
            ("POST", "/subscriptions"),
            ("POST", "/subscriptions/import"),
            ("GET", "/subscriptions/export"),
            ("GET", "/subscriptions/1/delete"),
            ("POST", "/subscriptions/1/delete"),
            ("POST", "/subscriptions/1/level"),
        ] {
            let response = app.send(anonymous(method, uri)).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        }
        assert_nothing_created(&app);
    }

    async fn page_with_an_article_read_at(read_offset: i64) -> String {
        loop {
            let app = App::new();
            let alice = app.add_user("alice");
            let feed = add_feed(&app, alice, "https://a.example/rss", "Alice");
            let start = batch_start(now());
            {
                let conn = app.state.lock_db();
                conn.execute(
                    "UPDATE feeds SET counting_since = ?2 WHERE id = ?1",
                    rusqlite::params![feed, start - 29 * DAY],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO articles (feed_id, dedup_key, title, published_at, fetched_at, content) VALUES (?1, 'a', 'A', ?2, ?2, '')",
                    rusqlite::params![feed, start - 20 * DAY],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO read_articles (article_id, opened_at) VALUES (last_insert_rowid(), ?1)",
                    [start + read_offset],
                )
                .unwrap();
            }
            let page = text(app.send(get("alice", "/subscriptions")).await).await;
            if batch_start(now()) == start {
                return page;
            }
        }
    }

    #[tokio::test]
    async fn automatic_on_the_management_page_changes_only_from_the_next_batch() {
        let during = page_with_an_article_read_at(0).await;
        assert!(during.contains("層級：自動（目前是較少）"));
        let before = page_with_an_article_read_at(-1).await;
        assert!(before.contains("層級：自動（目前是正常）"));
    }
}
