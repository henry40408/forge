use crate::checks::events::ReportKind;
use crate::state::{AppState, lock_db};
use crate::store::checks::{self, Reported, Signal};
use crate::store::reports::{self, LogState};
use axum::Router;
use axum::body::{Body, HttpBody};
use axum::extract::{Request, State};
use axum::http::header::{ALLOW, CACHE_CONTROL, RETRY_AFTER};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;
use uuid::fmt::Hyphenated;

const PREFIX: &str = "/ping/";
const WINDOW: Duration = Duration::from_secs(60);
const PER_WINDOW: usize = 60;
const BODY_LIMIT: usize = 1024 * 1024;
const LOG_KEPT: usize = 10 * 1024;

#[derive(Default)]
pub struct Rates {
    recent: Mutex<HashMap<i64, VecDeque<Instant>>>,
}

impl Rates {
    pub fn allows(&self, check: i64, now: Instant) -> Result<(), u64> {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        if !recent.contains_key(&check) {
            recent.retain(|_, times| {
                times
                    .back()
                    .is_some_and(|last| now.saturating_duration_since(*last) < WINDOW)
            });
        }
        let times = recent.entry(check).or_default();
        while times
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) >= WINDOW)
        {
            times.pop_front();
        }
        if times.len() >= PER_WINDOW {
            let age = now.saturating_duration_since(times[0]);
            return Err((WINDOW - age).as_millis().div_ceil(1000) as u64);
        }
        times.push_back(now);
        Ok(())
    }

    #[cfg(test)]
    pub fn kept(&self) -> usize {
        let recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.len()
    }
}

struct Incoming {
    uuid: Uuid,
    signal: Signal,
}

#[derive(Clone, Copy)]
struct Applied {
    check: i64,
    report: i64,
}

enum Refusal {
    NotFound,
    TooMany(u64),
    Internal,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Refusal::NotFound => not_found_response(),
            Refusal::TooMany(seconds) => (
                StatusCode::TOO_MANY_REQUESTS,
                [(RETRY_AFTER, seconds.to_string())],
                "too many requests",
            )
                .into_response(),
            Refusal::Internal => {
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
            }
        }
    }
}

struct Log {
    tail: Vec<u8>,
    state: LogState,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(PREFIX, any(not_found))
        .route(
            "/ping/{*rest}",
            get(handle)
                .post(handle)
                .head(method_not_allowed)
                .fallback(method_not_allowed),
        )
        .route_layer(map_response(no_store))
        .with_state(state)
}

pub fn guard(app: Router) -> Router {
    app.layer(from_fn(hide_report_addresses))
}

async fn hide_report_addresses(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if parse(path).is_some() || !holds_uuid(path.as_bytes()) {
        return next.run(request).await;
    }
    no_store(not_found_response()).await
}

fn holds_uuid(path: &[u8]) -> bool {
    (0..path.len()).any(|start| starts_with_uuid(&path[start..]))
}

fn starts_with_uuid(mut rest: &[u8]) -> bool {
    let mut text = [0; Hyphenated::LENGTH];
    for byte in &mut text {
        let Some((decoded, tail)) = decode_next(rest) else {
            return false;
        };
        *byte = decoded;
        rest = tail;
    }
    Uuid::try_parse_ascii(&text).is_ok()
}

fn decode_next(text: &[u8]) -> Option<(u8, &[u8])> {
    let (&first, tail) = text.split_first()?;
    let escaped = (first == b'%').then(|| escaped_byte(tail)).flatten();
    Some(escaped.map_or((first, tail), |byte| (byte, &tail[2..])))
}

fn escaped_byte(text: &[u8]) -> Option<u8> {
    let digit = |at: usize| char::from(*text.get(at)?).to_digit(16);
    u8::try_from(digit(0)? * 16 + digit(1)?).ok()
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn not_found_response() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn not_found() -> Response {
    not_found_response()
}

async fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(ALLOW, "GET, POST")],
        "method not allowed",
    )
        .into_response()
}

async fn handle(State(state): State<AppState>, request: Request) -> Response {
    match respond(state, request).await {
        Ok(()) => "OK".into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn respond(state: AppState, request: Request) -> Result<(), Refusal> {
    let (uuid, kind, exit_code) = parse(request.uri().path()).ok_or(Refusal::NotFound)?;
    let body_follows = !request.body().is_end_stream();
    let signal = Signal {
        kind,
        exit_code,
        body_follows,
    };
    let incoming = Incoming { uuid, signal };
    let applied = apply(state.clone(), incoming).await?;
    if !body_follows {
        return Ok(());
    }
    let kept = tokio::spawn(keep_log(state, applied, request.into_body()));
    kept.await.map_err(|error| {
        forge_log::log!("background task error: {error}");
        Refusal::Internal
    })?
}

fn parse(path: &str) -> Option<(Uuid, ReportKind, Option<u8>)> {
    let rest = path.strip_prefix(PREFIX)?;
    let (uuid, (kind, exit_code)) = match rest.split_once('/') {
        None => (rest, (ReportKind::Done, None)),
        Some((uuid, ending)) => (uuid, parse_ending(ending)?),
    };
    Some((Uuid::try_parse(uuid).ok()?, kind, exit_code))
}

fn parse_ending(ending: &str) -> Option<(ReportKind, Option<u8>)> {
    match ending {
        "start" => Some((ReportKind::Start, None)),
        "fail" => Some((ReportKind::Fail, None)),
        _ => parse_exit_code(ending).map(of_exit_code),
    }
}

fn parse_exit_code(text: &str) -> Option<u8> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn of_exit_code(code: u8) -> (ReportKind, Option<u8>) {
    match code {
        0 => (ReportKind::Done, None),
        _ => (ReportKind::Fail, Some(code)),
    }
}

async fn apply(state: AppState, incoming: Incoming) -> Result<Option<Applied>, Refusal> {
    blocking(move || {
        let mut conn = lock_db(&state.db);
        let Some(check) = checks::id_of(&conn, incoming.uuid)? else {
            return Ok(Err(Refusal::NotFound));
        };
        if let Err(seconds) = state.rates.allows(check, Instant::now()) {
            return Ok(Err(Refusal::TooMany(seconds)));
        }
        let now = state.clock.settle(&mut conn)?;
        let reported = checks::report(&mut conn, check, incoming.signal, now)?;
        state.notifier.wake();
        Ok(match reported {
            None => Err(Refusal::NotFound),
            Some(Reported::Start) => Ok(None),
            Some(Reported::End(report)) => Ok(Some(Applied { check, report })),
        })
    })
    .await?
}

async fn keep_log(state: AppState, applied: Option<Applied>, body: Body) -> Result<(), Refusal> {
    let log = read_log(body).await;
    let Some(applied) = applied else {
        return Ok(());
    };
    blocking(move || {
        let conn = lock_db(&state.db);
        if reports::is_of(&conn, applied.report, applied.check)? {
            reports::add_log(&conn, applied.report, &log.tail, log.state)?;
        }
        Ok(())
    })
    .await
}

async fn read_log(mut body: Body) -> Log {
    let declared = body.size_hint().exact();
    let mut tail = VecDeque::new();
    let mut length = 0;
    loop {
        let frame = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await;
        let data = match frame {
            Some(Ok(frame)) => frame.into_data().unwrap_or_default(),
            Some(Err(_)) => return log(tail, LogState::CutOff),
            None => break,
        };
        length += data.len();
        if length > BODY_LIMIT {
            return log(VecDeque::new(), LogState::TooLarge);
        }
        keep_tail(&mut tail, &data);
    }
    let complete = declared.is_none_or(|declared| declared == length as u64);
    let state = if complete {
        LogState::Complete
    } else {
        LogState::CutOff
    };
    log(tail, state)
}

fn keep_tail(tail: &mut VecDeque<u8>, data: &[u8]) {
    let data = &data[data.len().saturating_sub(LOG_KEPT)..];
    let excess = (tail.len() + data.len()).saturating_sub(LOG_KEPT);
    tail.drain(..excess);
    tail.extend(data);
}

fn log(tail: VecDeque<u8>, state: LogState) -> Log {
    Log {
        tail: tail.into(),
        state,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, Refusal> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            forge_log::log!("database error: {error}");
            Err(Refusal::Internal)
        }
        Err(error) => {
            forge_log::log!("background task error: {error}");
            Err(Refusal::Internal)
        }
    }
}
