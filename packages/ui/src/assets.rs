use axum::Router;
use axum::extract::RawQuery;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

const STYLE: &str = include_str!("../static/style.css");
const LOCAL_TIME: &str = include_str!("../static/local-time.js");
const READING_POSITION: &str = include_str!("../static/reading-position.js");
const REFRESH_ON_RETURN: &str = include_str!("../static/refresh-on-return.js");
const PICK_ROWS: &str = include_str!("../static/pick-rows.js");
const REPLACE_PAGE: &str = include_str!("../static/replace-page.js");
const STYLE_VERSION: u64 = content_version(STYLE.as_bytes());
const LOCAL_TIME_VERSION: u64 = content_version(LOCAL_TIME.as_bytes());
const READING_POSITION_VERSION: u64 = content_version(READING_POSITION.as_bytes());
const REFRESH_ON_RETURN_VERSION: u64 = content_version(REFRESH_ON_RETURN.as_bytes());
const PICK_ROWS_VERSION: u64 = content_version(PICK_ROWS.as_bytes());
const REPLACE_PAGE_VERSION: u64 = content_version(REPLACE_PAGE.as_bytes());
const VERSIONED: &str = "public, max-age=31536000, immutable";
const UNVERSIONED: &str = "no-cache";

pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/ui/style.css", get(style))
        .route("/ui/local-time.js", get(local_time))
        .route("/ui/reading-position.js", get(reading_position))
        .route("/ui/refresh-on-return.js", get(refresh_on_return))
        .route("/ui/pick-rows.js", get(pick_rows))
        .route("/ui/replace-page.js", get(replace_page))
}

pub fn style_href() -> String {
    format!("/ui/style.css?{}", style_query())
}

pub fn local_time_href() -> String {
    format!("/ui/local-time.js?{}", local_time_query())
}

pub fn reading_position_href() -> String {
    format!("/ui/reading-position.js?{}", reading_position_query())
}

pub fn refresh_on_return_href() -> String {
    format!("/ui/refresh-on-return.js?{}", refresh_on_return_query())
}

pub fn pick_rows_href() -> String {
    format!("/ui/pick-rows.js?{}", pick_rows_query())
}

pub fn replace_page_href() -> String {
    format!("/ui/replace-page.js?{}", replace_page_query())
}

fn style_query() -> String {
    format!("v={STYLE_VERSION:016x}")
}

fn local_time_query() -> String {
    format!("v={LOCAL_TIME_VERSION:016x}")
}

fn reading_position_query() -> String {
    format!("v={READING_POSITION_VERSION:016x}")
}

fn refresh_on_return_query() -> String {
    format!("v={REFRESH_ON_RETURN_VERSION:016x}")
}

fn pick_rows_query() -> String {
    format!("v={PICK_ROWS_VERSION:016x}")
}

fn replace_page_query() -> String {
    format!("v={REPLACE_PAGE_VERSION:016x}")
}

const fn content_version(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        index += 1;
    }
    hash
}

async fn style(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &style_query());
    static_file("text/css; charset=utf-8", STYLE, cache)
}

async fn local_time(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &local_time_query());
    static_file("text/javascript; charset=utf-8", LOCAL_TIME, cache)
}

async fn reading_position(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &reading_position_query());
    static_file("text/javascript; charset=utf-8", READING_POSITION, cache)
}

async fn refresh_on_return(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &refresh_on_return_query());
    static_file("text/javascript; charset=utf-8", REFRESH_ON_RETURN, cache)
}

async fn pick_rows(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &pick_rows_query());
    static_file("text/javascript; charset=utf-8", PICK_ROWS, cache)
}

async fn replace_page(RawQuery(query): RawQuery) -> Response {
    let cache = cache_policy(query, &replace_page_query());
    static_file("text/javascript; charset=utf-8", REPLACE_PAGE, cache)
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

    fn file_version(name: &str) -> String {
        let path = format!("{}/static/{name}", env!("CARGO_MANIFEST_DIR"));
        format!("{:016x}", content_version(&std::fs::read(path).unwrap()))
    }

    #[test]
    fn content_version_is_fnv_1a() {
        assert_eq!(content_version(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(content_version(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(content_version(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn any_content_change_changes_the_version() {
        assert_ne!(content_version(b"a{}"), content_version(b"a{ }"));
    }

    #[test]
    fn hrefs_carry_the_version_of_the_files_on_disk() {
        assert_eq!(
            style_href(),
            format!("/ui/style.css?v={}", file_version("style.css"))
        );
        assert_eq!(
            local_time_href(),
            format!("/ui/local-time.js?v={}", file_version("local-time.js"))
        );
        assert_eq!(
            reading_position_href(),
            format!(
                "/ui/reading-position.js?v={}",
                file_version("reading-position.js")
            )
        );
        assert_eq!(
            refresh_on_return_href(),
            format!(
                "/ui/refresh-on-return.js?v={}",
                file_version("refresh-on-return.js")
            )
        );
        assert_eq!(
            pick_rows_href(),
            format!("/ui/pick-rows.js?v={}", file_version("pick-rows.js"))
        );
        assert_eq!(
            replace_page_href(),
            format!("/ui/replace-page.js?v={}", file_version("replace-page.js"))
        );
    }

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
        let script = reading_position(RawQuery(Some(reading_position_query()))).await;
        assert_eq!(script.headers()[CACHE_CONTROL], VERSIONED);
        let script = refresh_on_return(RawQuery(Some(refresh_on_return_query()))).await;
        assert_eq!(script.headers()[CACHE_CONTROL], VERSIONED);
        let script = pick_rows(RawQuery(Some(pick_rows_query()))).await;
        assert_eq!(script.headers()[CACHE_CONTROL], VERSIONED);
        let script = replace_page(RawQuery(Some(replace_page_query()))).await;
        assert_eq!(script.headers()[CACHE_CONTROL], VERSIONED);
        for query in [None, Some("v=0".to_owned()), Some(local_time_query())] {
            let response = style(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
            let response = reading_position(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
            let response = refresh_on_return(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
            let response = pick_rows(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
            let response = replace_page(RawQuery(query.clone())).await;
            assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED, "{query:?}");
        }
        let response = local_time(RawQuery(Some(reading_position_query()))).await;
        assert_eq!(response.headers()[CACHE_CONTROL], UNVERSIONED);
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

    #[tokio::test]
    async fn reading_position_serves_the_script_as_javascript() {
        let response = reading_position(RawQuery(None)).await;
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/reading-position.js");
        assert_eq!(body, std::fs::read(file).unwrap());
    }

    #[tokio::test]
    async fn refresh_on_return_serves_the_script_as_javascript() {
        let response = refresh_on_return(RawQuery(None)).await;
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/refresh-on-return.js");
        assert_eq!(body, std::fs::read(file).unwrap());
    }
}
