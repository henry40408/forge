mod articles;
mod favicons;
mod filters;
#[cfg(test)]
mod filters_tests;
mod full_text;
#[cfg(test)]
mod full_text_images_tests;
#[cfg(test)]
mod full_text_tests;
mod images;
mod search;
#[cfg(test)]
mod search_marking_tests;
#[cfg(test)]
mod search_tests;
mod sites;
pub(crate) mod subscriptions;

use crate::state::AppState;
use axum::Router;
use axum::extract::Request;
use axum::http::header::{
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName, HeaderValue, REFERRER_POLICY, VARY,
};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use ui::PAGE_CSP;

pub fn router(state: AppState) -> Router {
    let auth = state.auth.clone();
    let app = Router::new()
        .merge(articles::router())
        .merge(full_text::router())
        .merge(sites::router())
        .merge(search::router())
        .merge(filters::router())
        .merge(subscriptions::router())
        .merge(favicons::router())
        .merge(images::router())
        .merge(ui::router())
        .with_state(state);
    auth.protect(app).layer(middleware::from_fn(page_headers))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, StatusCode> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            forge_log::log!("database error: {error}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
        Err(error) => {
            forge_log::log!("background task error: {error}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

fn form_value(body: &[u8], name: &str) -> String {
    url::form_urlencoded::parse(body)
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

async fn page_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if is_html(response.headers()) {
        set_default(&mut response, CONTENT_SECURITY_POLICY, PAGE_CSP);
        set_default(&mut response, REFERRER_POLICY, "no-referrer");
        set_default(&mut response, VARY, "Accept-Language");
    }
    response
}

fn is_html(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"))
}

fn set_default(response: &mut Response, name: HeaderName, value: &'static str) {
    response
        .headers_mut()
        .entry(name)
        .or_insert(HeaderValue::from_static(value));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Fetcher;
    use crate::worker;
    use axum::body::Body;
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
    use axum::http::{Request, StatusCode};
    use axum::middleware;
    use axum::response::{Html, IntoResponse};
    use axum::routing::{get, post};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    fn test_router() -> Router {
        let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let auth = auth::Auth::new(Arc::clone(&db), Vec::new(), crate::html::page).unwrap();
        let (worker, _receiver) = worker::channel();
        router(AppState::new(
            auth,
            db,
            Fetcher::without_discovery(),
            worker,
        ))
    }

    async fn send(router: Router, request: Request<Body>) -> Response {
        router.oneshot(request).await.unwrap()
    }

    fn get_request(path: &str) -> Request<Body> {
        Request::builder().uri(path).body(Body::empty()).unwrap()
    }

    fn html_router() -> Router {
        Router::new()
            .route("/", get(|| async { Html("<p>x</p>") }))
            .route(
                "/custom",
                get(|| async {
                    (
                        [(CONTENT_SECURITY_POLICY, "default-src 'self'")],
                        Html("<p>x</p>"),
                    )
                        .into_response()
                }),
            )
            .layer(middleware::from_fn(page_headers))
    }

    #[tokio::test]
    async fn html_responses_get_page_csp_and_no_referrer() {
        let response = send(html_router(), get_request("/")).await;
        assert_eq!(response.headers()[CONTENT_SECURITY_POLICY], PAGE_CSP);
        assert_eq!(response.headers()[REFERRER_POLICY], "no-referrer");
    }

    #[tokio::test]
    async fn feedd_pages_allow_only_self_scripts() {
        let response = send(html_router(), get_request("/")).await;
        let csp = response.headers()[CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self'"));
        assert_eq!(csp, PAGE_CSP);
    }

    #[tokio::test]
    async fn login_page_keeps_script_free_auth_csp() {
        let router = test_router().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
        let response = send(router, get_request("/login")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let csp = response.headers()[CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert_eq!(csp, auth::PAGE_CSP);
        assert!(!csp.contains("script-src 'self'"));
    }

    #[tokio::test]
    async fn existing_csp_is_not_overwritten() {
        let response = send(html_router(), get_request("/custom")).await;
        assert_eq!(
            response.headers()[CONTENT_SECURITY_POLICY],
            "default-src 'self'"
        );
    }

    #[tokio::test]
    async fn stylesheet_carries_no_html_csp() {
        let response = send(test_router(), get_request(&ui::style_href())).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], "text/css; charset=utf-8");
        assert_eq!(
            response.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(response.headers().get(CONTENT_SECURITY_POLICY).is_none());
    }

    #[tokio::test]
    async fn local_time_script_is_served_as_javascript_without_html_csp() {
        let response = send(test_router(), get_request(&ui::local_time_href())).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            response.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(response.headers().get(CONTENT_SECURITY_POLICY).is_none());
    }

    #[tokio::test]
    async fn reading_position_script_is_served_as_javascript_without_html_csp() {
        let response = send(test_router(), get_request(&ui::reading_position_href())).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            response.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(response.headers().get(CONTENT_SECURITY_POLICY).is_none());
    }

    fn same_origin_router() -> Router {
        Router::new()
            .route("/", post(|| async {}))
            .layer(middleware::from_fn(auth::require_same_origin))
    }

    fn post_request(site: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/")
            .header("sec-fetch-site", site)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn cross_site_post_is_forbidden() {
        let response = send(same_origin_router(), post_request("cross-site")).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn same_origin_post_is_allowed() {
        let response = send(same_origin_router(), post_request("same-origin")).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn refresh_on_return_script_is_served_as_javascript_without_html_csp() {
        let response = send(test_router(), get_request(&ui::refresh_on_return_href())).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            response.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(response.headers().get(CONTENT_SECURITY_POLICY).is_none());
    }
}
