use super::{Admin, FORM_BODY_LIMIT, blocking, form_value, logs, rule_notice};
use crate::dns::name::Name;
use crate::lists::common::COMMON;
use crate::lists::parse::Action;
use crate::lists::refresh::AddError;
use crate::pages::filters::{
    FiltersView, Notice, Rejection, Spot, Typed, add_error, domain_error, filters_page,
    invalid_url, name_required, too_many_domains, update_error,
};
use crate::pages::logs::LogQuery;
use crate::state::{AppState, lock_db};
use crate::store;
use crate::store::lists::List;
use auth::{CurrentUser, require_same_origin};
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::collections::HashMap;
use url::Url;
use url::form_urlencoded::Serializer;

pub fn router() -> Router<AppState> {
    let changes = Router::new()
        .route("/rules", post(change_rule))
        .route("/lists", post(add_list))
        .route("/lists/{id}/update", post(update_list))
        .route("/lists/{id}/delete", post(delete_list))
        .route_layer(DefaultBodyLimit::max(FORM_BODY_LIMIT))
        .route_layer(middleware::from_fn(require_same_origin));
    Router::new()
        .route("/filters", get(show))
        .route("/rules", get(to_filters))
        .route("/lists", get(to_filters))
        .route("/lists/{id}/update", get(to_filters))
        .route("/lists/{id}/delete", get(to_filters))
        .merge(changes)
}

async fn to_filters() -> Redirect {
    Redirect::to("/filters")
}

async fn show(
    Admin(current): Admin,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let view = blocking(move || {
        let conn = lock_db(&state.db);
        let mut view = load_view(&conn)?;
        view.notice = notice(&conn, &state, &view.lists, &params)?;
        Ok(view)
    })
    .await?;
    Ok(filters_page(current.viewer, &view))
}

fn load_view(conn: &Connection) -> rusqlite::Result<FiltersView> {
    Ok(FiltersView {
        lists: store::lists::all(conn)?,
        own: store::domains::all(conn)?,
        notice: None,
        rejection: None,
    })
}

fn notice(
    conn: &Connection,
    state: &AppState,
    lists: &[List],
    params: &HashMap<String, String>,
) -> rusqlite::Result<Option<Notice>> {
    if let Some(list) = listed(lists, params.get("added")) {
        return Ok(Some(Notice::Added(list.name.clone())));
    }
    if let Some(list) = listed(lists, params.get("updated")).filter(|list| !list.failed) {
        return Ok(Some(Notice::Updated(list.name.clone())));
    }
    if let (Some(name), Some(id)) = (params.get("removed"), params.get("list"))
        && listed(lists, Some(id)).is_none()
    {
        return Ok(Some(Notice::Removed(name.clone())));
    }
    Ok(rule_notice(conn, state, params)?.map(Notice::Rule))
}

fn listed<'a>(lists: &'a [List], id: Option<&String>) -> Option<&'a List> {
    let id: i64 = id?.parse().ok()?;
    lists.iter().find(|list| list.id == id)
}

async fn rejected(
    current: &CurrentUser,
    state: AppState,
    rejection: Rejection,
) -> Result<Response, StatusCode> {
    let mut view = blocking(move || load_view(&lock_db(&state.db))).await?;
    view.rejection = Some(rejection);
    Ok((StatusCode::BAD_REQUEST, filters_page(current.viewer, &view)).into_response())
}

fn filters_redirect(code: &str, subject: &str) -> Response {
    let query = Serializer::new(String::new())
        .append_pair(code, subject)
        .finish();
    Redirect::to(&format!("/filters?{query}")).into_response()
}

enum Back {
    Filters,
    Logs(LogQuery),
}

impl Back {
    fn from_form(back: &str) -> Self {
        let (path, query) = back.split_once('?').unwrap_or((back, ""));
        if path != "/logs" {
            return Back::Filters;
        }
        let pairs: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
        Back::Logs(LogQuery::from_pairs(
            pairs.iter().map(|(k, v)| (k.as_ref(), v.as_ref())),
        ))
    }

    fn redirect(&self, code: &str, domain: &str) -> Response {
        match self {
            Back::Filters => filters_redirect(code, domain),
            Back::Logs(query) => {
                Redirect::to(&query.url_with(Some((code, domain)))).into_response()
            }
        }
    }
}

enum Change {
    Set(Action),
    Delete,
}

impl Change {
    fn from_form(kind: &str) -> Option<Self> {
        match kind {
            "allow" => Some(Change::Set(Action::Allow)),
            "block" => Some(Change::Set(Action::Block)),
            "delete" => Some(Change::Delete),
            _ => None,
        }
    }
}

async fn change_rule(
    Admin(current): Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let Some(change) = Change::from_form(&form_value(&body, "kind")) else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let back = Back::from_form(&form_value(&body, "back"));
    let typed = form_value(&body, "domain");
    let lang = current.viewer.lang;
    let domain = match Name::own_domain(&typed) {
        Ok(domain) => domain,
        Err(error) => {
            let message = domain_error(error, lang);
            return rejected_rule(&current, state, back, (typed, message)).await;
        }
    };
    let code = match change {
        Change::Set(_) => "ruled",
        Change::Delete => "unruled",
    };
    let name = domain.to_string();
    let worker = state.clone();
    let applied = blocking(move || apply_change(&worker, &domain, &change)).await?;
    if !applied {
        let message = too_many_domains(lang);
        return rejected_rule(&current, state, back, (typed, message)).await;
    }
    Ok(back.redirect(code, &name))
}

fn apply_change(state: &AppState, domain: &Name, change: &Change) -> rusqlite::Result<bool> {
    let mut conn = lock_db(&state.db);
    match change {
        Change::Set(action) => {
            if !store::domains::set(&mut conn, domain, *action)? {
                return Ok(false);
            }
        }
        Change::Delete => {
            store::domains::delete(&conn, domain)?;
        }
    }
    let own = store::domains::all(&conn)?;
    state.dns.set_rules(state.dns.rules().with_own(&own));
    Ok(true)
}

async fn rejected_rule(
    current: &CurrentUser,
    state: AppState,
    back: Back,
    (domain, message): (String, String),
) -> Result<Response, StatusCode> {
    match back {
        Back::Logs(query) => {
            let page = logs::rejected(current, state, query, message).await?;
            Ok((StatusCode::BAD_REQUEST, page).into_response())
        }
        Back::Filters => {
            let typed = Typed {
                domain,
                ..Typed::default()
            };
            let rejection = Rejection {
                spot: Spot::Domain,
                message,
                typed,
            };
            rejected(current, state, rejection).await
        }
    }
}

async fn add_list(
    Admin(current): Admin,
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let common_url = form_value(&body, "common");
    let common = COMMON.iter().find(|common| common.url == common_url);
    let (spot, typed) = match common {
        Some(common) => (
            Spot::CommonLists,
            Typed {
                name: common.name.to_owned(),
                url: common.url.to_owned(),
                ..Typed::default()
            },
        ),
        None => (
            Spot::AddList,
            Typed {
                name: form_value(&body, "name").trim().to_owned(),
                url: form_value(&body, "url").trim().to_owned(),
                ..Typed::default()
            },
        ),
    };
    let lang = current.viewer.lang;
    let message = if typed.name.is_empty() {
        name_required(lang)
    } else if !is_web_url(&typed.url) {
        invalid_url(lang)
    } else {
        match state.lists.add(&typed.name, &typed.url).await {
            Ok(id) => return Ok(filters_redirect("added", &id.to_string())),
            Err(AddError::Database) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
            Err(error) => add_error(&error, &typed.name, lang),
        }
    };
    let rejection = Rejection {
        spot,
        message,
        typed,
    };
    rejected(&current, state, rejection).await
}

fn is_web_url(typed: &str) -> bool {
    Url::parse(typed).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

async fn update_list(
    Admin(current): Admin,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, StatusCode> {
    let Ok(Path(id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let error = match state.lists.update(id).await {
        Ok(true) => return Ok(filters_redirect("updated", &id.to_string())),
        Ok(false) => return Ok(Redirect::to("/filters").into_response()),
        Err(AddError::Database) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
        Err(error) => error,
    };
    let worker = state.clone();
    let lists = blocking(move || store::lists::all(&lock_db(&worker.db))).await?;
    let name = lists
        .into_iter()
        .find(|list| list.id == id)
        .map(|list| list.name)
        .unwrap_or_default();
    let rejection = Rejection {
        spot: Spot::Lists,
        message: update_error(&error, &name, current.viewer.lang),
        typed: Typed::default(),
    };
    rejected(&current, state, rejection).await
}

async fn delete_list(
    Admin(_): Admin,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, StatusCode> {
    let Ok(Path(id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let deleted = state
        .lists
        .delete(id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(name) = deleted else {
        return Ok(Redirect::to("/filters").into_response());
    };
    let query = Serializer::new(String::new())
        .append_pair("removed", &name)
        .append_pair("list", &id.to_string())
        .finish();
    Ok(Redirect::to(&format!("/filters?{query}")).into_response())
}
