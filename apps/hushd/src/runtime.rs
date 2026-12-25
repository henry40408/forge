use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use tokio::runtime::Handle;
use tower::ServiceExt;

pub fn on_runtime(pages: Router, runtime: Handle) -> Router {
    Router::new().fallback(move |request: Request| pass(runtime.clone(), pages.clone(), request))
}

async fn pass(runtime: Handle, pages: Router, request: Request) -> Response {
    let Ok(Ok(response)) = runtime.spawn(pages.oneshot(request)).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    response
}
