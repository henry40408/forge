use crate::state::AppState;
use axum::Router;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

const STYLE: &str = include_str!("../../static/style.css");
const LOCAL_TIME: &str = include_str!("../../static/local-time.js");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/style.css", get(style))
        .route("/local-time.js", get(local_time))
}

async fn style() -> Response {
    static_file("text/css; charset=utf-8", STYLE)
}

async fn local_time() -> Response {
    static_file("text/javascript; charset=utf-8", LOCAL_TIME)
}

fn static_file(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (CONTENT_TYPE, content_type),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (CACHE_CONTROL, "public, max-age=3600"),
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
        let response = style().await;
        assert_eq!(response.headers()[CONTENT_TYPE], "text/css; charset=utf-8");
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(response.headers()[CACHE_CONTROL], "public, max-age=3600");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/style.css");
        assert_eq!(body, std::fs::read(file).unwrap());
    }

    #[tokio::test]
    async fn local_time_serves_the_script_as_javascript() {
        let response = local_time().await;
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
