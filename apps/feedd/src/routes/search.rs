use super::blocking;
use crate::pages::search::{
    ConfirmView, Notice, Outcome, Results, RuleState, SearchInput, SearchView, SiteCount, Terms,
    confirm_page, search_page,
};
use crate::query::{self, Field, Query as SearchQuery};
use crate::state::AppState;
use crate::store::articles::Cursor;
use crate::store::filters;
use crate::store::read_marks;
use crate::store::search::{self, Found};
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

const PAGE_SIZE: usize = 50;
const FORM_BODY_LIMIT: usize = 16 * 1024;
const TICK_PREFIX: &str = "id-";

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route(
            "/search/mark",
            post(mark).layer(DefaultBodyLimit::max(FORM_BODY_LIMIT)),
        )
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new()
        .route("/search", get(show))
        .route("/search/confirm", get(confirm))
        .merge(changes)
}

struct PageRequest {
    user_id: i64,
    before: Option<Cursor>,
    pick_all: bool,
    just_added: bool,
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let input = input_from(|name| params.get(name).cloned());
    let notice = notice_from(&params);
    let request = PageRequest {
        user_id: current.id,
        before: params.get("before").and_then(|raw| Cursor::parse(raw)),
        pick_all: params.get("pick").is_some_and(|pick| pick == "all"),
        just_added: params.get("filtered").is_some_and(|value| value == "1"),
    };
    let view = blocking(move || {
        let (outcome, rule) = search_outcome(&state, &input, &request)?;
        let pick_all =
            request.pick_all && matches!(&outcome, Outcome::Found(results) if results.total > 0);
        Ok(SearchView {
            input,
            notice,
            outcome,
            pick_all,
            rule,
        })
    })
    .await?;
    Ok(search_page(current.viewer, &view))
}

fn input_from(value: impl Fn(&str) -> Option<String>) -> SearchInput {
    SearchInput {
        q: value("q").unwrap_or_default(),
        utc_offset: value("utc_offset").unwrap_or_default(),
    }
}

fn notice_from(params: &HashMap<String, String>) -> Option<Notice> {
    let marked = params.get("marked")?;
    if marked == "none" {
        return Some(Notice::NothingPicked);
    }
    let read = parse_state(params.get("as")?)?;
    match marked.parse().ok()? {
        0 => Some(Notice::Unchanged { read }),
        count => Some(Notice::Marked { count, read }),
    }
}

fn parse_state(raw: &str) -> Option<bool> {
    match raw {
        "read" => Some(true),
        "unread" => Some(false),
        _ => None,
    }
}

fn state_name(read: bool) -> &'static str {
    if read { "read" } else { "unread" }
}

fn parse_query(input: &SearchInput) -> Result<SearchQuery, query::QueryError> {
    let offset = query::parse_utc_offset(&input.utc_offset);
    query::parse(&input.q, offset)
}

fn required_query(input: &SearchInput) -> Result<SearchQuery, StatusCode> {
    parse_query(input)
        .ok()
        .filter(|query| !query.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)
}

fn search_outcome(
    state: &AppState,
    input: &SearchInput,
    request: &PageRequest,
) -> rusqlite::Result<(Outcome, Option<RuleState>)> {
    let query = match parse_query(input) {
        Ok(query) if query.is_empty() => return Ok((Outcome::Syntax, None)),
        Ok(query) => query,
        Err(error) => return Ok((Outcome::Invalid(error), None)),
    };
    let conn = state.lock_db();
    let results = page_of_results(&conn, &query, request)?;
    let rule = rule_state(&conn, &query, &input.q, request)?;
    Ok((Outcome::Found(Box::new(results)), Some(rule)))
}

fn rule_state(
    conn: &Connection,
    query: &SearchQuery,
    raw: &str,
    request: &PageRequest,
) -> rusqlite::Result<RuleState> {
    if !query.is_rule() {
        return Ok(RuleState::DateOrState);
    }
    if let Some(rule) = filters::find(conn, request.user_id, raw)? {
        let just_added = request.just_added;
        return Ok(RuleState::Exists { rule, just_added });
    }
    if filters::count(conn, request.user_id)? >= filters::MAX_RULES {
        return Ok(RuleState::Full);
    }
    Ok(RuleState::Offered)
}

fn page_of_results(
    conn: &Connection,
    query: &SearchQuery,
    request: &PageRequest,
) -> rusqlite::Result<Results> {
    let found = search::found(conn, request.user_id, query)?;
    let skipped = page_start(&found, request.before.as_ref());
    let end = found.len().min(skipped + PAGE_SIZE);
    let shown = &found[skipped..end];
    let ids: Vec<i64> = shown.iter().map(|article| article.id).collect();
    let rows = search::rows(conn, request.user_id, &ids)?;
    let older = shown
        .last()
        .filter(|_| end < found.len())
        .map(|last| cursor_of(last).to_param());
    let before = request.before.as_ref().filter(|_| skipped > 0);
    Ok(Results {
        rows,
        terms: Terms {
            title: query.marked_terms(Field::Title),
            site: query.marked_terms(Field::Site),
            content: query.marked_terms(Field::Content),
        },
        total: found.len(),
        unread: found.iter().filter(|article| !article.is_read).count(),
        skipped,
        through: found.iter().map(|article| article.id).max().unwrap_or(0),
        before: before.map(Cursor::to_param).unwrap_or_default(),
        older,
        offers_read: !query.only_read(),
        offers_unread: !query.only_unread(),
    })
}

fn page_start(found: &[Found], before: Option<&Cursor>) -> usize {
    before
        .and_then(|cursor| found.iter().position(|article| is_older(article, cursor)))
        .unwrap_or(0)
}

fn is_older(article: &Found, cursor: &Cursor) -> bool {
    (article.published_at, article.id) < (cursor.published_at, cursor.id)
}

fn cursor_of(article: &Found) -> Cursor {
    Cursor {
        published_at: article.published_at,
        id: article.id,
    }
}

struct AllFound {
    user_id: i64,
    query: SearchQuery,
    through: i64,
    read: bool,
}

impl AllFound {
    fn to_change(&self, conn: &Connection) -> rusqlite::Result<Vec<Found>> {
        let mut found = search::found(conn, self.user_id, &self.query)?;
        found.retain(|article| article.id <= self.through && article.is_read != self.read);
        Ok(found)
    }
}

async fn confirm(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    let input = input_from(|name| params.get(name).cloned());
    let all = AllFound {
        user_id: current.id,
        query: required_query(&input)?,
        through: params
            .get("through")
            .and_then(|raw| raw.parse().ok())
            .ok_or(StatusCode::BAD_REQUEST)?,
        read: params
            .get("as")
            .and_then(|raw| parse_state(raw))
            .ok_or(StatusCode::BAD_REQUEST)?,
    };
    let (read, through) = (all.read, all.through);
    let found = blocking(move || all.to_change(&state.lock_db())).await?;
    if found.is_empty() {
        let target = input.url(&[("marked", "0"), ("as", state_name(read))]);
        return Ok(Redirect::to(&target).into_response());
    }
    let view = ConfirmView {
        input,
        read,
        through,
        count: found.len(),
        sites: count_by_site(found),
    };
    Ok(confirm_page(current.viewer, &view).into_response())
}

fn count_by_site(found: Vec<Found>) -> Vec<SiteCount> {
    let mut by_feed: BTreeMap<i64, SiteCount> = BTreeMap::new();
    for article in found {
        let site = by_feed.entry(article.feed_id).or_insert(SiteCount {
            name: article.site,
            count: 0,
        });
        site.count += 1;
    }
    let mut sites: Vec<SiteCount> = by_feed.into_values().collect();
    sites.sort_by(|a, b| (Reverse(a.count), &a.name).cmp(&(Reverse(b.count), &b.name)));
    sites
}

struct Form(Vec<(String, String)>);

impl Form {
    fn parse(body: &[u8]) -> Self {
        Self(url::form_urlencoded::parse(body).into_owned().collect())
    }

    fn get(&self, name: &str) -> Option<String> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }

    fn cursor(&self) -> Option<String> {
        Some(Cursor::parse(&self.get("before")?)?.to_param())
    }

    fn ids(&self) -> Vec<i64> {
        self.0
            .iter()
            .filter_map(|(key, _)| key.strip_prefix(TICK_PREFIX)?.parse().ok())
            .collect()
    }
}

async fn mark(
    current: CurrentUser,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Redirect, StatusCode> {
    let form = Form::parse(&body);
    let input = input_from(|name| form.get(name));
    let read = form
        .get("as")
        .and_then(|raw| parse_state(&raw))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let Some(through) = form.get("through") else {
        let picked = Picked {
            user_id: current.id,
            before: form.cursor().unwrap_or_default(),
            ids: form.ids(),
            read,
        };
        return mark_picked(state, &input, picked).await;
    };
    let all = AllFound {
        user_id: current.id,
        query: required_query(&input)?,
        through: through.parse().map_err(|_| StatusCode::BAD_REQUEST)?,
        read,
    };
    let changed = blocking(move || mark_all_found(&state, &all)).await?;
    let target = input.url(&[("marked", &changed.to_string()), ("as", state_name(read))]);
    Ok(Redirect::to(&target))
}

fn mark_all_found(state: &AppState, all: &AllFound) -> rusqlite::Result<usize> {
    let conn = state.lock_db();
    let ids: Vec<i64> = all
        .to_change(&conn)?
        .iter()
        .map(|article| article.id)
        .collect();
    read_marks::mark(&conn, all.user_id, &ids, all.read)
}

struct Picked {
    user_id: i64,
    before: String,
    ids: Vec<i64>,
    read: bool,
}

async fn mark_picked(
    state: AppState,
    input: &SearchInput,
    picked: Picked,
) -> Result<Redirect, StatusCode> {
    let Picked {
        user_id,
        before,
        ids,
        read,
    } = picked;
    let marked = if ids.is_empty() {
        "none".to_owned()
    } else {
        blocking(move || read_marks::mark(&state.lock_db(), user_id, &ids, read))
            .await?
            .to_string()
    };
    let target = input.url(&[
        ("before", &before),
        ("marked", &marked),
        ("as", state_name(read)),
    ]);
    Ok(Redirect::to(&target))
}
