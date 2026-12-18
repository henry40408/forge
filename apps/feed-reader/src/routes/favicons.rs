use crate::state::AppState;
use crate::store::favicons;
use auth::CurrentUser;
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderValue, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::fmt::Display;

const FAVICON_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const FAVICON_CACHE: &str = "private, max-age=604800";

pub fn router() -> Router<AppState> {
    Router::new().route("/favicons/{feed_id}", get(favicon))
}

async fn favicon(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, StatusCode> {
    let Ok(Path(feed_id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let found = favicons::find_for_user(&state.lock_db(), current.id, feed_id)
        .map_err(internal_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let content_type = HeaderValue::try_from(found.content_type).map_err(internal_error)?;
    let headers = [
        (CONTENT_TYPE, content_type),
        (
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(FAVICON_CSP),
        ),
        (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (CACHE_CONTROL, HeaderValue::from_static(FAVICON_CACHE)),
    ];
    Ok((headers, found.body).into_response())
}

fn internal_error(error: impl Display) -> StatusCode {
    eprintln!("favicon error: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

#[cfg(test)]
mod tests {
    use super::super::subscriptions::test_support::{App, anonymous, get};
    use super::*;
    use crate::store::favicons::Icon;
    use crate::store::feeds::FeedFields;
    use crate::store::subscriptions::subscribe;
    use axum::body::to_bytes;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nicon";

    fn add_feed_with_icon(app: &App, subscriber: Option<i64>, icon: Option<Icon<'_>>) -> i64 {
        let conn = app.state.lock_db();
        let fields = FeedFields {
            url: "https://example.com/feed.xml",
            title: "Feed",
            site_url: "https://example.com/",
            icon_url: None,
            etag: None,
            last_modified: None,
        };
        let feed_id = crate::store::feeds::find_or_insert(&conn, &fields).unwrap();
        if let Some(user_id) = subscriber {
            subscribe(&conn, user_id, feed_id, 0).unwrap();
        }
        if let Some(icon) = icon {
            favicons::store(&conn, feed_id, icon, 9).unwrap();
        }
        feed_id
    }

    fn png_icon() -> Option<Icon<'static>> {
        Some(Icon {
            content_type: "image/png",
            body: PNG,
        })
    }

    #[tokio::test]
    async fn subscriber_receives_the_stored_icon_with_locked_down_headers() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed_with_icon(&app, Some(alice), png_icon());
        let response = app
            .send(get("alice", &format!("/favicons/{feed}?v=9")))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers[CONTENT_TYPE], "image/png");
        assert_eq!(
            headers[CONTENT_SECURITY_POLICY],
            "default-src 'none'; style-src 'unsafe-inline'; sandbox"
        );
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[CACHE_CONTROL], "private, max-age=604800");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body, PNG);
    }

    #[tokio::test]
    async fn non_subscriber_gets_not_found() {
        let app = App::new();
        let alice = app.add_user("alice");
        app.add_user("bob");
        let feed = add_feed_with_icon(&app, Some(alice), png_icon());
        let response = app.send(get("bob", &format!("/favicons/{feed}"))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn feed_nobody_subscribes_to_gets_not_found() {
        let app = App::new();
        app.add_user("alice");
        let feed = add_feed_with_icon(&app, None, png_icon());
        let response = app.send(get("alice", &format!("/favicons/{feed}"))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn subscriber_without_icon_gets_not_found() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = add_feed_with_icon(&app, Some(alice), None);
        let response = app.send(get("alice", &format!("/favicons/{feed}"))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn malformed_and_unknown_ids_get_not_found() {
        let app = App::new();
        app.add_user("alice");
        for path in ["/favicons/abc", "/favicons/-1x", "/favicons/999"] {
            let response = app.send(get("alice", path)).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[tokio::test]
    async fn anonymous_visitor_is_redirected_to_setup() {
        let app = App::new();
        let response = app.send(anonymous("GET", "/favicons/1")).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
    }
}
