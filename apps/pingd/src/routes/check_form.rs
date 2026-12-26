use super::{Id, blocking, changes, checked_name, form_value, not_found};
use crate::checks::Plan;
use crate::pages::NAME_TAKEN;
use crate::pages::check_form::{
    Duration, Fields, FormError, FormView, Kind, TOO_MANY, Target, check_form_page,
};
use crate::state::{AppState, lock_db};
use crate::store::checks::Check;
use crate::store::{Saved, checks, projects};
use crate::time::cron::{self, Cron};
use crate::time::schedule::Schedule;
use crate::time::span::{self, DAY, HOUR, MINUTE, SpanError};
use auth::CurrentUser;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use ui::Lang;

const DEFAULT_CRON: &str = "0 3 * * *";
const DEFAULT_ZONE: &str = "Asia/Taipei";
const SECOND_UNITS: [&str; 6] = ["秒", "s", "sec", "secs", "second", "seconds"];

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/projects/{id}/new", post(create))
        .route("/checks/{id}/edit", post(save));
    Router::new()
        .route("/projects/{id}/new", get(show_new))
        .route("/checks/{id}/edit", get(show_edit))
        .merge(changes(posts))
}

async fn show_new(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let project = blocking(move || projects::find(&lock_db(&state.db), user, id)).await?;
    if project.is_none() {
        return Ok(not_found(current.viewer));
    }
    let view = form_view(Target::New { project: id }, defaults(current.viewer.lang));
    Ok(check_form_page(current.viewer, &view).into_response())
}

async fn show_edit(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let check = blocking(move || checks::find(&lock_db(&state.db), user, id)).await?;
    let Some(check) = check else {
        return Ok(not_found(current.viewer));
    };
    let fields = fields_of(&check, current.viewer.lang);
    let target = Target::Edit {
        check: id,
        name: check.name,
    };
    Ok(check_form_page(current.viewer, &form_view(target, fields)).into_response())
}

fn form_view(target: Target, fields: Fields) -> FormView {
    let zones = match fields.kind {
        Kind::Every => Vec::new(),
        Kind::Cron => cron::zone_names(),
    };
    FormView {
        target,
        fields,
        errors: Vec::new(),
        preview: Vec::new(),
        zones,
    }
}

fn defaults(lang: Lang) -> Fields {
    Fields {
        name: String::new(),
        kind: Kind::Every,
        every: span::show(DAY, lang),
        cron: DEFAULT_CRON.to_owned(),
        zone: DEFAULT_ZONE.to_owned(),
        grace: span::show(HOUR, lang),
        limit: span::show(HOUR, lang),
    }
}

fn fields_of(check: &Check, lang: Lang) -> Fields {
    let plan = &check.subject.plan;
    let mut fields = Fields {
        name: check.name.clone(),
        grace: typed_span(plan.grace, lang),
        limit: typed_span(plan.run_limit, lang),
        ..defaults(lang)
    };
    match &plan.schedule {
        Schedule::Every(every) => fields.every = typed_span(*every, lang),
        Schedule::Cron { cron, zone } => {
            fields.kind = Kind::Cron;
            fields.cron = cron.text().to_owned();
            fields.zone = zone.iana_name().unwrap_or(DEFAULT_ZONE).to_owned();
        }
    }
    fields
}

fn typed_span(seconds: i64, lang: Lang) -> String {
    let shown = span::show(seconds, lang);
    if span::parse(&shown) == Ok(seconds) {
        return shown;
    }
    let parts = [
        seconds / DAY * DAY,
        seconds % DAY / HOUR * HOUR,
        seconds % HOUR / MINUTE * MINUTE,
    ];
    let shown: Vec<String> = parts
        .into_iter()
        .filter(|&part| part > 0)
        .map(|part| span::show(part, lang))
        .collect();
    shown.join(" ")
}

#[derive(Clone, Copy)]
enum Action {
    Switch,
    Preview,
    Save,
}

struct Submitted {
    action: Action,
    fields: Fields,
}

fn kind_of(value: &str) -> Option<Kind> {
    match value {
        "every" => Some(Kind::Every),
        "cron" => Some(Kind::Cron),
        _ => None,
    }
}

fn read(body: &[u8]) -> Submitted {
    let value = |name: &str| form_value(body, name);
    let switch = kind_of(&value("switch"));
    let action = match switch {
        Some(_) => Action::Switch,
        None if value("do") == "preview" => Action::Preview,
        None => Action::Save,
    };
    let kind = switch
        .or_else(|| kind_of(&value("kind")))
        .unwrap_or(Kind::Every);
    Submitted {
        action,
        fields: Fields {
            name: value("name"),
            kind,
            every: value("every"),
            cron: value("cron"),
            zone: value("zone"),
            grace: value("grace"),
            limit: value("limit"),
        },
    }
}

fn duration(typed: &str, which: Duration) -> Result<i64, FormError> {
    span::parse(typed).map_err(|error| match error {
        SpanError::Unreadable if !is_below_a_minute(typed) => {
            FormError::Unreadable(which, typed.to_owned())
        }
        _ => FormError::OutOfRange(which),
    })
}

fn is_below_a_minute(typed: &str) -> bool {
    let typed = typed.trim();
    let rest = typed.trim_start_matches(|c: char| c.is_ascii_digit());
    let count = typed[..typed.len() - rest.len()].parse::<i64>();
    let unit = rest.trim_start().to_lowercase();
    count.is_ok_and(|count| count < span::SHORTEST) && SECOND_UNITS.contains(&unit.as_str())
}

fn schedule(fields: &Fields, now: i64) -> Result<Schedule, Vec<FormError>> {
    if fields.kind == Kind::Every {
        return duration(&fields.every, Duration::Every)
            .map(Schedule::Every)
            .map_err(|error| vec![error]);
    }
    let text = fields.cron.split_whitespace().collect::<Vec<_>>().join(" ");
    let cron = Cron::parse(&text).ok_or_else(|| FormError::Cron(fields.cron.clone()));
    let zone = cron::zone(fields.zone.trim()).ok_or_else(|| FormError::Zone(fields.zone.clone()));
    let (cron, zone) = match (cron, zone) {
        (Ok(cron), Ok(zone)) => (cron, zone),
        (cron, zone) => return Err([cron.err(), zone.err()].into_iter().flatten().collect()),
    };
    if cron.next(&zone, now).is_none() {
        return Err(vec![FormError::NeverMatches(fields.cron.clone())]);
    }
    Ok(Schedule::Cron { cron, zone })
}

fn checked(fields: &Fields, now: i64) -> Result<(String, Plan), Vec<FormError>> {
    let name = checked_name(&fields.name).map_err(FormError::Name);
    let schedule = schedule(fields, now);
    let grace = duration(&fields.grace, Duration::Grace);
    let limit = duration(&fields.limit, Duration::Limit);
    match (name, schedule, grace, limit) {
        (Ok(name), Ok(schedule), Ok(grace), Ok(run_limit)) => Ok((
            name,
            Plan {
                schedule,
                grace,
                run_limit,
            },
        )),
        (name, schedule, grace, limit) => {
            let mut errors: Vec<FormError> = name.err().into_iter().collect();
            errors.extend(schedule.err().into_iter().flatten());
            errors.extend([grace.err(), limit.err()].into_iter().flatten());
            Err(errors)
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    New { project: i64 },
    Edit { check: i64 },
}

struct Submission {
    user: i64,
    place: Place,
    body: Bytes,
}

enum Outcome {
    Saved(String),
    Shown(StatusCode, Box<FormView>),
    Gone,
}

async fn create(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(current, state, (Place::New { project: id }, body)).await
}

async fn save(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    submit(current, state, (Place::Edit { check: id }, body)).await
}

async fn submit(
    current: CurrentUser,
    state: AppState,
    (place, body): (Place, Bytes),
) -> Result<Response, StatusCode> {
    let submission = Submission {
        user: current.id,
        place,
        body,
    };
    let outcome = blocking(move || {
        let mut conn = lock_db(&state.db);
        handle(&mut conn, &state, &submission)
    })
    .await?;
    Ok(match outcome {
        Outcome::Saved(to) => Redirect::to(&to).into_response(),
        Outcome::Shown(status, view) => {
            (status, check_form_page(current.viewer, &view)).into_response()
        }
        Outcome::Gone => not_found(current.viewer),
    })
}

struct Found {
    target: Target,
    ended_at: Option<i64>,
}

fn find(conn: &Connection, user: i64, place: Place) -> rusqlite::Result<Option<Found>> {
    Ok(match place {
        Place::New { project } => projects::find(conn, user, project)?.map(|_| Found {
            target: Target::New { project },
            ended_at: None,
        }),
        Place::Edit { check } => checks::find(conn, user, check)?.map(|found| Found {
            target: Target::Edit {
                check,
                name: found.name,
            },
            ended_at: found.subject.times.ended_at,
        }),
    })
}

fn handle(
    conn: &mut Connection,
    state: &AppState,
    submission: &Submission,
) -> rusqlite::Result<Outcome> {
    let place = submission.place;
    let Some(found) = find(conn, submission.user, place)? else {
        return Ok(Outcome::Gone);
    };
    let now = state.clock.wall();
    let Submitted { action, fields } = read(&submission.body);
    let mut view = form_view(found.target, fields);
    match action {
        Action::Switch => {}
        Action::Preview => match schedule(&view.fields, now) {
            Ok(schedule) => view.preview = schedule.preview(found.ended_at, now),
            Err(errors) => view.errors = errors,
        },
        Action::Save => match checked(&view.fields, now) {
            Ok((name, plan)) => {
                let error = match store_check(conn, (state, place), (&name, &plan))? {
                    Saved::Id(id) => return Ok(saved_outcome(state, place, id)),
                    Saved::NameTaken => FormError::Name(NAME_TAKEN),
                    Saved::TooMany => FormError::Form(TOO_MANY),
                    Saved::Gone => return Ok(Outcome::Gone),
                };
                view.errors = vec![error];
            }
            Err(errors) => view.errors = errors,
        },
    }
    let status = if view.errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    Ok(Outcome::Shown(status, Box::new(view)))
}

fn store_check(
    conn: &mut Connection,
    (state, place): (&AppState, Place),
    (name, plan): (&str, &Plan),
) -> rusqlite::Result<Saved> {
    match place {
        Place::New { project } => checks::add(conn, project, name, plan),
        Place::Edit { check } => {
            let now = state.clock.settle(conn)?;
            checks::edit(conn, check, (name, plan), now)
        }
    }
}

fn saved_outcome(state: &AppState, place: Place, id: i64) -> Outcome {
    state.alarm.wake();
    state.notifier.wake();
    let code = match place {
        Place::New { .. } => "added",
        Place::Edit { .. } => "saved",
    };
    Outcome::Saved(format!("/checks/{id}?{code}=1"))
}
