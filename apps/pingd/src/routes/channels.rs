use super::{Id, blocking, changes, checked_name, form_value, has_code, not_found};
use crate::notify::Tested;
use crate::pages::channels::{
    BAD_TOPIC, BAD_USER_KEY, ChannelForm, ChannelsView, Notice, TOO_MANY, channels_page, is_set_up,
};
use crate::pages::{NAME_TAKEN, Rejected};
use crate::state::{AppState, lock_db};
use crate::store::channels::{Channel, NewChannel, Problem, Row, Service};
use crate::store::{Saved, channels, checks, projects, settings};
use auth::CurrentUser;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use ui::{Lang, Text};

const MAX_TOPIC: usize = 64;
const USER_KEY_LENGTH: usize = 30;

pub fn router() -> Router<AppState> {
    let posts = Router::new()
        .route("/projects/{id}/channels", post(add))
        .route("/channels/{id}/test", post(test))
        .route("/channels/{id}/delete", post(delete));
    Router::new()
        .route("/projects/{id}/channels", get(show))
        .merge(changes(posts))
}

struct Asked {
    user: i64,
    project: i64,
    service: Option<Service>,
    now: i64,
}

async fn show(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let view = blocking(move || {
        let asked = Asked {
            user,
            project: id,
            service: params.get("kind").and_then(|kind| service_of(kind)),
            now: state.clock.wall(),
        };
        let Some(mut view) = load_view(&lock_db(&state.db), &asked)? else {
            return Ok(None);
        };
        view.notice = notice(&view, &params);
        Ok(Some(view))
    })
    .await?;
    let Some(view) = view else {
        return Ok(not_found(current.viewer));
    };
    Ok(channels_page(current.viewer, &view).into_response())
}

fn load_view(conn: &Connection, asked: &Asked) -> rusqlite::Result<Option<ChannelsView>> {
    let Some(project) = projects::find(conn, asked.user, asked.project)? else {
        return Ok(None);
    };
    let settings = settings::load(conn)?;
    let service = asked.service.unwrap_or_else(|| {
        [Service::Ntfy, Service::Pushover]
            .into_iter()
            .find(|&service| is_set_up(&settings, service))
            .unwrap_or(Service::Ntfy)
    });
    Ok(Some(ChannelsView {
        rows: channels::rows(conn, project.id)?,
        has_checks: !checks::list(conn, project.id, asked.now)?.is_empty(),
        project,
        settings,
        form: ChannelForm {
            service,
            name: String::new(),
            target: String::new(),
            apply: true,
        },
        error: None,
        notice: None,
        answers_form: false,
    }))
}

fn service_of(kind: &str) -> Option<Service> {
    match kind {
        "ntfy" => Some(Service::Ntfy),
        "pushover" => Some(Service::Pushover),
        _ => None,
    }
}

fn notice(view: &ChannelsView, params: &HashMap<String, String>) -> Option<Notice> {
    let listed = |key: &str| -> Option<&Row> {
        let id: i64 = params.get(key)?.parse().ok()?;
        view.rows.iter().find(|row| row.channel.id == id)
    };
    if let Some(row) = listed("added") {
        return Some(Notice::Added(row.channel.name.clone()));
    }
    if let Some(row) = listed("tested") {
        return test_notice(view, row, params);
    }
    has_code(params, "deleted").then_some(Notice::Deleted)
}

fn test_notice(view: &ChannelsView, row: &Row, params: &HashMap<String, String>) -> Option<Notice> {
    let channel = &row.channel;
    match params.get("result")?.as_str() {
        "ok" if channel.problem.is_none() => Some(Notice::TestSent(channel.name.clone())),
        "failed" => {
            let problem = Problem::from_code(params.get("why")?.parse().ok()?)?;
            Some(Notice::TestFailed(channel.name.clone(), problem))
        }
        "soon" => Some(Notice::TestTooSoon),
        "unset" if !is_set_up(&view.settings, channel.service) => {
            Some(Notice::TestNotSetUp(channel.service))
        }
        _ => None,
    }
}

fn checked_target(service: Service, typed: &str) -> Result<&str, Text> {
    let target = typed.trim();
    let (is_valid, refusal) = match service {
        Service::Ntfy => {
            let is_topic = (1..=MAX_TOPIC).contains(&target.len())
                && target
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
            (is_topic, BAD_TOPIC)
        }
        Service::Pushover => {
            let is_key = target.len() == USER_KEY_LENGTH
                && target.bytes().all(|byte| byte.is_ascii_alphanumeric());
            (is_key, BAD_USER_KEY)
        }
    };
    if !is_valid {
        return Err(refusal);
    }
    Ok(target)
}

struct Submitted {
    asked: Asked,
    lang: Lang,
    body: Bytes,
}

enum Added {
    Channel(i64),
    Rejected(Box<ChannelsView>),
    UnknownKind,
    Gone,
}

async fn add(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let submitted = Submitted {
        asked: Asked {
            user: current.id,
            project: id,
            service: service_of(&form_value(&body, "kind")),
            now: state.clock.wall(),
        },
        lang: current.viewer.lang,
        body,
    };
    let added = blocking(move || add_channel(&mut lock_db(&state.db), &submitted)).await?;
    Ok(match added {
        Added::Channel(channel) => {
            Redirect::to(&format!("/projects/{id}/channels?added={channel}")).into_response()
        }
        Added::Rejected(view) => {
            let page = channels_page(current.viewer, &view);
            (StatusCode::BAD_REQUEST, page).into_response()
        }
        Added::UnknownKind => StatusCode::BAD_REQUEST.into_response(),
        Added::Gone => not_found(current.viewer),
    })
}

fn add_channel(conn: &mut Connection, submitted: &Submitted) -> rusqlite::Result<Added> {
    let Some(mut view) = load_view(conn, &submitted.asked)? else {
        return Ok(Added::Gone);
    };
    let Some(service) = submitted.asked.service else {
        return Ok(Added::UnknownKind);
    };
    view.answers_form = true;
    view.form.name = form_value(&submitted.body, "name");
    view.form.target = form_value(&submitted.body, "target");
    view.form.apply = !form_value(&submitted.body, "apply").is_empty();
    if !is_set_up(&view.settings, service) {
        return Ok(Added::Rejected(Box::new(view)));
    }
    let checked = checked_name(&view.form.name)
        .map_err(|error| (error, Some("name")))
        .and_then(|name| {
            let target = checked_target(service, &view.form.target)
                .map_err(|error| (error, Some("target")))?;
            Ok((name, target))
        });
    let (error, field) = match checked {
        Ok((name, target)) => {
            let channel = NewChannel {
                project_id: submitted.asked.project,
                name: &name,
                service,
                target,
                lang: submitted.lang,
                enable_everywhere: view.form.apply,
            };
            match channels::add(conn, &channel)? {
                Saved::Id(id) => return Ok(Added::Channel(id)),
                Saved::NameTaken => (NAME_TAKEN, Some("name")),
                Saved::TooMany => (TOO_MANY, None),
                Saved::Gone => return Ok(Added::Gone),
            }
        }
        Err(refused) => refused,
    };
    view.error = Some(Rejected {
        error,
        field,
        typed: view.form.name.clone(),
    });
    Ok(Added::Rejected(Box::new(view)))
}

async fn find(state: &AppState, user: i64, id: i64) -> Result<Option<Channel>, StatusCode> {
    let db = state.db.clone();
    blocking(move || channels::find(&lock_db(&db), user, id)).await
}

async fn test(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let Some(channel) = find(&state, current.id, id).await? else {
        return Ok(not_found(current.viewer));
    };
    let project = channel.project_id;
    let tested = state.notifier.test(channel).await.map_err(|error| {
        forge_log::log!("database error: {error}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let result = match tested {
        Tested::Delivered => "ok".to_owned(),
        Tested::Failed(problem) => format!("failed&why={}", problem.code()),
        Tested::TooSoon => "soon".to_owned(),
        Tested::NotSetUp => "unset".to_owned(),
    };
    let to = format!("/projects/{project}/channels?tested={id}&result={result}");
    Ok(Redirect::to(&to).into_response())
}

async fn delete(
    current: CurrentUser,
    Id(id): Id,
    State(state): State<AppState>,
) -> Result<Response, StatusCode> {
    let user = current.id;
    let project = blocking(move || {
        let conn = lock_db(&state.db);
        let Some(channel) = channels::find(&conn, user, id)? else {
            return Ok(None);
        };
        channels::delete(&conn, id)?;
        Ok(Some(channel.project_id))
    })
    .await?;
    let Some(project) = project else {
        return Ok(not_found(current.viewer));
    };
    let to = format!("/projects/{project}/channels?deleted=1");
    Ok(Redirect::to(&to).into_response())
}
