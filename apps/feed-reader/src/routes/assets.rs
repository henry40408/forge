use crate::assets::{LOCAL_TIME, STYLE, local_time_query, style_query};
use crate::state::AppState;
use axum::Router;
use axum::extract::RawQuery;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

const VERSIONED: &str = "public, max-age=31536000, immutable";
const UNVERSIONED: &str = "no-cache";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/style.css", get(style))
        .route("/local-time.js", get(local_time))
}

async fn style(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &style_query());
    static_file("text/css; charset=utf-8", STYLE, cache)
}

async fn local_time(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &local_time_query());
    static_file("text/javascript; charset=utf-8", LOCAL_TIME, cache)
}

fn cache_policy(query: Option<String>, current: &str) -> &'static str {
    if query.as_deref() == Some(current) {
        return VERSIONED;
    }
    UNVERSIONED
}

fn static_file(content_type: &'static str, body: &'static str, cache: &'static str) -> Response {
    (
        [
            (CONTENT_TYPE, content_type),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[tokio::test]
    async fn style_serves_the_file_as_css() {
        let response = style(RawQuery(None)).await;
        assert_eq!(response.headers()[CONTENT_TYPE], "text/css; charset=utf-8");
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/style.css");
        assert_eq!(body, std::fs::read(file).unwrap());
    }

    #[tokio::test]
    async fn only_the_current_version_is_cached_for_a_year() {
        let current = style(RawQuery(Some(style_query()))).await;
        assert_eq!(current.headers()[CACHE_CONTROL], VERSIONED);
        let script = local_time(RawQuery(Some(local_time_query()))).await;
        assert_eq!(script.headers()[CACHE_CONTROL], VERSIONED);
        for query in [None, Some("v=0".to_owned()), Some(local_time_query())] {
            let response = style(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
        }
    }

    #[test]
    fn visited_links_keep_the_unread_color_and_read_items_stay_gray() {
        let visited = STYLE.find("a:visited{color:LinkText}").unwrap();
        let read = STYLE.find("ul.list li.read a{color:#767676}").unwrap();
        assert!(visited < read);
    }

    #[tokio::test]
    async fn local_time_serves_the_script_as_javascript() {
        let response = local_time(RawQuery(None)).await;
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/local-time.js");
        assert_eq!(body, std::fs::read(file).unwrap());
    }
}
