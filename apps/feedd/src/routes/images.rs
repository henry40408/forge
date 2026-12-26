use crate::image_type::{ImageType, sniff};
use crate::sanitize;
use crate::state::AppState;
use crate::store::articles::{self, Article};
use crate::store::full_texts;
use crate::url_input::absolute_http_url;
use auth::CurrentUser;
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName, RETRY_AFTER,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::collections::HashMap;
use tokio::task;
use ui::Lang;
use url::Url;

const IMAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const CROSS_ORIGIN_RESOURCE_POLICY: HeaderName =
    HeaderName::from_static("cross-origin-resource-policy");
const PROXIED_TYPES: [ImageType; 6] = [
    ImageType::Png,
    ImageType::Gif,
    ImageType::Jpeg,
    ImageType::WebP,
    ImageType::Avif,
    ImageType::Svg,
];

pub fn router() -> Router<AppState> {
    Router::new().route("/images/{article_id}/{number}", get(image))
}

struct ImageRequest {
    user_id: i64,
    article_id: i64,
    number: usize,
    full: Option<i64>,
}

struct Proxied {
    kind: ImageType,
    bytes: Vec<u8>,
}

enum Failure {
    NotFound,
    BadGateway,
    Internal,
}

async fn image(
    State(state): State<AppState>,
    current: CurrentUser,
    path: Result<Path<(i64, usize)>, PathRejection>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Ok(Path((article_id, number))) = path else {
        return Failure::NotFound.into_response();
    };
    let Ok(full) = params.get("full").map(|raw| raw.parse()).transpose() else {
        return Failure::NotFound.into_response();
    };
    let Some(permit) = state.acquire_image_permit().await else {
        return busy();
    };
    let request = ImageRequest {
        user_id: current.id,
        article_id,
        number,
        full,
    };
    let result = task::spawn_blocking(move || {
        let _permit = permit;
        proxy(&state, &request)
    })
    .await
    .unwrap_or(Err(Failure::Internal));
    result.into_response()
}

fn proxy(state: &AppState, request: &ImageRequest) -> Result<Proxied, Failure> {
    let (source, referer) = image_source(state, request)?;
    let bytes = state
        .fetcher
        .get_image(&source, referer.as_deref())
        .map_err(|_| Failure::BadGateway)?;
    let kind = sniff(&bytes)
        .filter(|kind| PROXIED_TYPES.contains(kind))
        .ok_or(Failure::BadGateway)?;
    Ok(Proxied { kind, bytes })
}

fn image_source(
    state: &AppState,
    request: &ImageRequest,
) -> Result<(Url, Option<String>), Failure> {
    let article = find_article(state, request)
        .map_err(|_| Failure::Internal)?
        .ok_or(Failure::NotFound)?;
    let base = article_url(&article);
    let content = requested_content(state, request, article)?;
    let source = nth_image(&content, base.as_ref(), request.number).ok_or(Failure::NotFound)?;
    Ok((source, base.as_ref().map(origin_referer)))
}

fn find_article(state: &AppState, request: &ImageRequest) -> rusqlite::Result<Option<Article>> {
    let conn = state.lock_db();
    articles::find_for_user(&conn, request.user_id, request.article_id)
}

fn requested_content(
    state: &AppState,
    request: &ImageRequest,
    article: Article,
) -> Result<String, Failure> {
    let Some(fetched_at) = request.full else {
        return Ok(article.content);
    };
    full_texts::find(&state.lock_db(), request.user_id, request.article_id)
        .map_err(|_| Failure::Internal)?
        .filter(|full| full.fetched_at == fetched_at)
        .map(|full| full.content)
        .ok_or(Failure::NotFound)
}

pub(super) fn article_url(article: &Article) -> Option<Url> {
    article
        .summary
        .url
        .as_deref()
        .and_then(|raw| absolute_http_url(raw, None))
}

fn origin_referer(url: &Url) -> String {
    format!("{}/", url.origin().ascii_serialization())
}

fn nth_image(content: &str, base: Option<&Url>, number: usize) -> Option<Url> {
    let cleaned = sanitize::clean(content, base, Lang::En);
    sanitize::scan_images(&cleaned).into_iter().nth(number)
}

fn busy() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(CACHE_CONTROL, "no-store"), (RETRY_AFTER, "5")],
    )
        .into_response()
}

impl IntoResponse for Proxied {
    fn into_response(self) -> Response {
        (
            [
                (CONTENT_TYPE, self.kind.mime()),
                (CONTENT_SECURITY_POLICY, IMAGE_CSP),
                (X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (CROSS_ORIGIN_RESOURCE_POLICY, "same-origin"),
                (CACHE_CONTROL, "private, max-age=86400"),
            ],
            self.bytes,
        )
            .into_response()
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self {
            Failure::NotFound => StatusCode::NOT_FOUND,
            Failure::BadGateway => StatusCode::BAD_GATEWAY,
            Failure::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, [(CACHE_CONTROL, "no-store")]).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::FetchError;
    use crate::net::test_server::{
        RecordedRequest, Reply as ServerReply, TestServer, chunked_response, redirect, response,
    };
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::test_support::{add_feed, add_user};
    use crate::worker;
    use axum::body::{Body, to_bytes};
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::header::HeaderMap;
    use axum::http::{Request, StatusCode};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::Semaphore;
    use tower::ServiceExt;

    const PROXY_PEER: &str = "10.0.0.1:4000";
    const FIVE_MIB: usize = 5 * 1024 * 1024;
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\npixels";
    const GIF: &[u8] = b"GIF89a-pixels";
    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0pixels";
    const WEBP: &[u8] = b"RIFF\x00\x00\x00\x00WEBPpixels";
    const AVIF: &[u8] = b"\x00\x00\x00\x10ftypavif\x00\x00\x00\x00";
    const ICO: &[u8] = b"\x00\x00\x01\x00\x01\x00pixels";
    const SVG_WITH_SCRIPT: &[u8] =
        b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
    const HTML: &[u8] = b"<html><script>alert(1)</script></html>";
    const ALLOWED_SAMPLES: [(&str, &[u8], &str); 6] = [
        ("/png", PNG, "image/png"),
        ("/gif", GIF, "image/gif"),
        ("/jpeg", JPEG, "image/jpeg"),
        ("/webp", WEBP, "image/webp"),
        ("/avif", AVIF, "image/avif"),
        ("/svg", SVG_WITH_SCRIPT, "image/svg+xml"),
    ];

    struct Reply {
        status: StatusCode,
        headers: HeaderMap,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> &str {
            self.headers[name].to_str().unwrap()
        }
    }

    struct App {
        state: AppState,
        router: Router,
        article_url: String,
    }

    impl App {
        fn new(server: &TestServer) -> App {
            let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
            let db = Arc::new(Mutex::new(conn));
            let peer: SocketAddr = PROXY_PEER.parse().unwrap();
            let auth =
                auth::Auth::new(Arc::clone(&db), vec![peer.ip()], crate::html::page).unwrap();
            let (worker, _receiver) = worker::channel();
            let state = AppState::new(auth, db, server.fetcher(), worker);
            let router = router()
                .with_state(state.clone())
                .layer(MockConnectInfo(peer));
            App {
                state,
                router,
                article_url: server.url("/post").to_string(),
            }
        }

        fn add_user(&self, username: &str) -> i64 {
            add_user(&self.state.lock_db(), username)
        }

        fn add_article(&self, owner: &str, content: &str) -> i64 {
            self.add_article_with_url(owner, Some(self.article_url.as_str()), content)
        }

        fn add_article_with_url(&self, owner: &str, url: Option<&str>, content: &str) -> i64 {
            let conn = self.state.lock_db();
            let user = add_user(&conn, owner);
            let feed = add_feed(&conn, user, &format!("https://{owner}.example/feed.xml"));
            let article = NewArticle {
                dedup_key: "post",
                title: "Post",
                url,
                published_at: 1,
                fetched_at: 1,
                content,
            };
            insert_new(&conn, feed, &article).unwrap();
            conn.last_insert_rowid()
        }

        async fn get_as(&self, user: &str, path: &str) -> Reply {
            send(self.router.clone(), Some(user), path).await
        }
    }

    async fn send(router: Router, user: Option<&str>, path: &str) -> Reply {
        let mut builder = Request::builder()
            .uri(path)
            .header("cookie", "__Host-session=secret");
        if let Some(user) = user {
            builder = builder.header("remote-user", user);
        }
        let response = router
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: to_bytes(body, usize::MAX).await.unwrap().to_vec(),
        }
    }

    fn image_tags(urls: &[Url]) -> String {
        urls.iter()
            .enumerate()
            .map(|(index, url)| format!("<img src=\"{url}\" alt=\"image {index}\">"))
            .collect()
    }

    fn png_server() -> TestServer {
        TestServer::start(|_| response("200 OK", &[("Content-Type", "text/plain")], PNG))
    }

    fn single_image_app(server: &TestServer) -> (App, i64) {
        let app = App::new(server);
        let id = app.add_article("alice", &image_tags(&[server.url("/a.png")]));
        (app, id)
    }

    fn assert_failure(reply: &Reply, status: StatusCode) {
        assert_eq!(reply.status, status);
        assert!(reply.body.is_empty());
        assert_eq!(reply.header("cache-control"), "no-store");
    }

    #[tokio::test]
    async fn subscriber_gets_the_image_with_hardening_headers() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, PNG);
        assert_eq!(reply.header("content-type"), "image/png");
        assert_eq!(
            reply.header("content-security-policy"),
            "default-src 'none'; style-src 'unsafe-inline'; sandbox"
        );
        assert_eq!(reply.header("x-content-type-options"), "nosniff");
        assert_eq!(reply.header("cross-origin-resource-policy"), "same-origin");
        assert_eq!(reply.header("cache-control"), "private, max-age=86400");
        assert!(reply.headers.get("content-disposition").is_none());
        assert_eq!(app.state.image_permits.available_permits(), 4);
    }

    #[tokio::test]
    async fn upstream_request_has_only_the_article_origin_as_referer() {
        let server = png_server();
        let app = App::new(&server);
        let id = app.add_article_with_url(
            "alice",
            Some("https://user:pw@blog.example:8443/post/1?token=x#y"),
            &image_tags(&[server.url("/a.png")]),
        );
        app.get_as("alice", &format!("/images/{id}/0")).await;
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/a.png");
        assert_eq!(
            requests[0].header("Referer"),
            Some("https://blog.example:8443/")
        );
        for name in ["Cookie", "Remote-User", "Authorization"] {
            assert_eq!(requests[0].header(name), None, "{name}");
        }
    }

    #[tokio::test]
    async fn article_without_a_url_sends_no_referer() {
        let server = png_server();
        let app = App::new(&server);
        let id = app.add_article_with_url("alice", None, &image_tags(&[server.url("/a.png")]));
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(server.requests()[0].header("Referer"), None);
    }

    #[tokio::test]
    async fn image_refused_without_the_article_origin_is_served_with_it() {
        let server = TestServer::start(|request| match request.header("Referer") {
            Some("https://blog.example/") => response("200 OK", &[], PNG),
            _ => response("403 Forbidden", &[], b""),
        });
        let app = App::new(&server);
        let id = app.add_article_with_url(
            "alice",
            Some("https://blog.example/post/1"),
            &image_tags(&[server.url("/a.png")]),
        );
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, PNG);
    }

    #[tokio::test]
    async fn request_without_remote_user_is_forbidden_and_nothing_is_fetched() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let reply = send(app.router.clone(), None, &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn non_subscriber_gets_404_and_nothing_is_fetched() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        app.add_user("bob");
        let path = format!("/images/{id}/0");
        let reply = app.get_as("bob", &path).await;
        assert_failure(&reply, StatusCode::NOT_FOUND);
        assert!(server.requests().is_empty());
        let owner = app.get_as("alice", &path).await;
        assert_eq!(owner.status, StatusCode::OK);
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn unknown_article_gets_404() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{}/0", id + 1)).await;
        assert_failure(&reply, StatusCode::NOT_FOUND);
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn number_out_of_range_gets_404() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/1")).await;
        assert_failure(&reply, StatusCode::NOT_FOUND);
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn malformed_path_parameters_get_404() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let paths = [
            format!("/images/{id}/-1"),
            format!("/images/{id}/abc"),
            format!("/images/{id}/99999999999999999999999"),
            "/images/abc/0".to_owned(),
            "/images/99999999999999999999999/0".to_owned(),
        ];
        for path in paths {
            let reply = app.get_as("alice", &path).await;
            assert_failure(&reply, StatusCode::NOT_FOUND);
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn url_query_parameter_cannot_choose_the_target() {
        let server = png_server();
        let (app, id) = single_image_app(&server);
        let evil = server.url("/evil.png");
        let path = format!("/images/{id}/0?url={evil}");
        let reply = app.get_as("alice", &path).await;
        assert_eq!(reply.status, StatusCode::OK);
        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/a.png"]);
    }

    #[tokio::test]
    async fn non_http_images_are_never_fetched_and_do_not_take_a_number() {
        let server = png_server();
        let app = App::new(&server);
        let content = format!(
            "<img src=\"mailto:a@example.com\"><img src=\"data:image/png;base64,AAAA\"><img src=\"javascript:alert(1)\"><img src=\"{}\"><img alt=\"no src\">",
            server.url("/real.png")
        );
        let id = app.add_article("alice", &content);
        let second = app.get_as("alice", &format!("/images/{id}/1")).await;
        assert_failure(&second, StatusCode::NOT_FOUND);
        assert!(server.requests().is_empty());
        let first = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(first.status, StatusCode::OK);
        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/real.png"]);
    }

    #[tokio::test]
    async fn relative_image_is_resolved_against_the_article_url() {
        let server = png_server();
        let app = App::new(&server);
        let id = app.add_article("alice", "<img src=\"../media/rel.png\" alt=\"r\">");
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(server.requests()[0].path, "/media/rel.png");
    }

    #[tokio::test]
    async fn image_numbers_match_the_page_when_a_note_holds_an_image() {
        let server = png_server();
        let app = App::new(&server);
        let content = "<p><abbr><span>a</span><div><img src=\"/note.png\" alt=\"note\"></div></abbr></p><img src=\"/after.png\" alt=\"after\">";
        let id = app.add_article("alice", content);
        let base = Url::parse(&app.article_url).unwrap();
        let page = crate::sanitize::sanitize_article(&crate::sanitize::ArticleHtml {
            html: content,
            base: Some(&base),
            article_id: id,
            full_text_at: None,
            lang: ui::Lang::ZhHant,
        });
        for (number, alt) in ["after", "note"].into_iter().enumerate() {
            let tag = format!("<img src=\"/images/{id}/{number}\" alt=\"{alt}\"");
            assert!(page.contains(&tag), "{tag}: {page}");
            app.get_as("alice", &format!("/images/{id}/{number}")).await;
        }
        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/after.png", "/note.png"]);
    }

    #[tokio::test]
    async fn each_allowed_type_is_served_with_its_sniffed_mime() {
        let server = TestServer::start(|request: &RecordedRequest| {
            let sample = ALLOWED_SAMPLES.iter().find(|s| s.0 == request.path);
            let body = sample.map_or(HTML, |s| s.1);
            response(
                "200 OK",
                &[("Content-Type", "application/octet-stream")],
                body,
            )
        });
        let app = App::new(&server);
        let urls: Vec<Url> = ALLOWED_SAMPLES.iter().map(|s| server.url(s.0)).collect();
        let id = app.add_article("alice", &image_tags(&urls));
        for (number, (_, body, mime)) in ALLOWED_SAMPLES.iter().enumerate() {
            let reply = app.get_as("alice", &format!("/images/{id}/{number}")).await;
            assert_eq!(reply.status, StatusCode::OK, "{mime}");
            assert_eq!(reply.header("content-type"), *mime);
            assert_eq!(reply.body, *body);
        }
    }

    #[tokio::test]
    async fn svg_is_served_with_sandbox_csp_and_nosniff() {
        let server = TestServer::start(|_| {
            response("200 OK", &[("Content-Type", "text/html")], SVG_WITH_SCRIPT)
        });
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.header("content-type"), "image/svg+xml");
        assert_eq!(
            reply.header("content-security-policy"),
            "default-src 'none'; style-src 'unsafe-inline'; sandbox"
        );
        assert_eq!(reply.header("x-content-type-options"), "nosniff");
        assert_eq!(reply.header("cross-origin-resource-policy"), "same-origin");
    }

    #[tokio::test]
    async fn html_claiming_to_be_a_png_is_rejected() {
        let server =
            TestServer::start(|_| response("200 OK", &[("Content-Type", "image/png")], HTML));
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_failure(&reply, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn icon_files_are_not_proxied() {
        let server = TestServer::start(|_| response("200 OK", &[], ICO));
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_failure(&reply, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn upstream_error_status_is_a_bad_gateway() {
        let server = TestServer::start(|_| response("404 Not Found", &[], b""));
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_failure(&reply, StatusCode::BAD_GATEWAY);
    }

    fn png_of_length(length: usize) -> Vec<u8> {
        let mut body = PNG.to_vec();
        body.resize(length, 0);
        body
    }

    #[tokio::test]
    async fn five_mebibytes_are_accepted() {
        let server = TestServer::start(|_| response("200 OK", &[], &png_of_length(FIVE_MIB)));
        let (app, id) = single_image_app(&server);
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body.len(), FIVE_MIB);
    }

    #[tokio::test]
    async fn one_byte_over_five_mebibytes_is_rejected_with_and_without_content_length() {
        let server = TestServer::start(|request| match request.path.as_str() {
            "/chunked" => chunked_response("200 OK", &[], &png_of_length(FIVE_MIB + 1)),
            _ => response("200 OK", &[], &png_of_length(FIVE_MIB + 1)),
        });
        let app = App::new(&server);
        let urls = [server.url("/length"), server.url("/chunked")];
        let id = app.add_article("alice", &image_tags(&urls));
        for number in 0..2 {
            let reply = app.get_as("alice", &format!("/images/{id}/{number}")).await;
            assert_failure(&reply, StatusCode::BAD_GATEWAY);
        }
    }

    #[tokio::test]
    async fn redirects_to_private_addresses_are_rejected() {
        let server = TestServer::start(|request| match request.path.as_str() {
            "/a" => redirect("http://10.1.2.3/x.png"),
            "/b" => redirect("http://[::1]:9/x.png"),
            _ => redirect("http://169.254.169.254/latest/meta-data"),
        });
        let app = App::new(&server);
        let urls = ["/a", "/b", "/c"].map(|path| server.url(path));
        let id = app.add_article("alice", &image_tags(&urls));
        for number in 0..3 {
            let reply = app.get_as("alice", &format!("/images/{id}/{number}")).await;
            assert_failure(&reply, StatusCode::BAD_GATEWAY);
        }
        assert_eq!(server.requests().len(), 3);
        for url in urls {
            let fetcher = app.state.fetcher.clone();
            let result = task::spawn_blocking(move || fetcher.get_image(&url, None));
            assert_eq!(result.await.unwrap(), Err(FetchError::Blocked));
        }
    }

    #[tokio::test]
    async fn private_image_address_is_rejected_without_connecting() {
        let server = png_server();
        let app = App::new(&server);
        let target = format!("http://127.0.0.1:{}/a.png", server.address().port());
        let id = app.add_article("alice", &format!("<img src=\"{target}\" alt=\"x\">"));
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_failure(&reply, StatusCode::BAD_GATEWAY);
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn exhausted_permits_answer_503_after_the_wait() {
        let server = png_server();
        let (mut app, id) = single_image_app(&server);
        app.state.image_permits = Arc::new(Semaphore::new(1));
        let held = app.state.acquire_image_permit().await;
        assert!(held.is_some());
        tokio::time::pause();
        app.router = router()
            .with_state(app.state.clone())
            .layer(MockConnectInfo(PROXY_PEER.parse::<SocketAddr>().unwrap()));
        let reply = app.get_as("alice", &format!("/images/{id}/0")).await;
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(reply.body.is_empty());
        assert_eq!(reply.header("cache-control"), "no-store");
        assert_eq!(reply.header("retry-after"), "5");
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn database_lock_is_free_while_the_image_is_being_fetched() {
        let server = TestServer::start(|_| ServerReply::Hang);
        let (app, id) = single_image_app(&server);
        let router = app.router.clone();
        let path = format!("/images/{id}/0");
        let pending = tokio::spawn(async move { send(router, Some("alice"), &path).await });
        for _ in 0..200 {
            if !server.requests().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(server.requests().len(), 1);
        assert!(app.state.db.try_lock().is_ok());
        let reply = pending.await.unwrap();
        assert_failure(&reply, StatusCode::BAD_GATEWAY);
        assert_eq!(app.state.image_permits.available_permits(), 4);
    }
}
