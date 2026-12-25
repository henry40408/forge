use super::subscriptions::test_support::{App, get, request, text};
use crate::net::test_server::{TestServer, response};
use crate::store::articles::{NewArticle, insert_new};
use crate::store::test_support::add_feed;
use axum::body::{Body, to_bytes};
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use rusqlite::params;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\npixels";
const FETCHED_AT: i64 = 1_700_000_100;
const ARTICLE_URL: &str = "https://blog.example:8443/posts/one";

struct Pictures {
    server: TestServer,
    app: App,
    article: i64,
}

struct Answer {
    status: StatusCode,
    cache: String,
    body: Vec<u8>,
}

fn image_tag(src: &str) -> String {
    format!(r#"<p><img src="{src}" alt="picture"></p>"#)
}

fn png_server() -> TestServer {
    TestServer::start(|_| response("200 OK", &[], PNG))
}

fn pictures_at(article_url: &str, full_content: impl Fn(&TestServer) -> String) -> Pictures {
    let server = png_server();
    let app = App::with_fetcher(server.fetcher());
    let user = app.add_user("alice");
    let feed_content = image_tag(server.url("/feed.png").as_str());
    let article = {
        let conn = app.state.lock_db();
        let feed = add_feed(&conn, user, "https://example.com/feed.xml");
        let new = NewArticle {
            dedup_key: "post",
            title: "Post",
            url: Some(article_url),
            published_at: 1,
            fetched_at: 1,
            content: &feed_content,
        };
        assert!(insert_new(&conn, feed, &new).unwrap());
        conn.last_insert_rowid()
    };
    let pictures = Pictures {
        server,
        app,
        article,
    };
    let full = full_content(&pictures.server);
    store_full_text(&pictures, &full, FETCHED_AT);
    pictures
}

fn pictures() -> Pictures {
    pictures_at(ARTICLE_URL, |server| {
        image_tag(server.url("/full.png").as_str())
    })
}

fn store_full_text(pictures: &Pictures, content: &str, fetched_at: i64) {
    pictures
        .app
        .state
        .lock_db()
        .execute(
            "INSERT OR REPLACE INTO full_texts (article_id, content, fetched_at) VALUES (?1, ?2, ?3)",
            params![pictures.article, content, fetched_at],
        )
        .unwrap();
}

async fn answer_as(pictures: &Pictures, user: &str, uri: &str) -> Answer {
    let response = pictures.app.send(get(user, uri)).await;
    let status = response.status();
    let cache = response
        .headers()
        .get(CACHE_CONTROL)
        .map(|value| value.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Answer {
        status,
        cache,
        body: body.to_vec(),
    }
}

async fn answer(pictures: &Pictures, uri: &str) -> Answer {
    answer_as(pictures, "alice", uri).await
}

fn requested_paths(pictures: &Pictures) -> Vec<String> {
    let requests = pictures.server.requests();
    requests.into_iter().map(|request| request.path).collect()
}

async fn assert_not_found(pictures: &Pictures, uri: &str) {
    let found = answer(pictures, uri).await;
    assert_eq!(found.status, StatusCode::NOT_FOUND, "{uri}");
    assert_eq!(found.cache, "no-store", "{uri}");
    assert!(found.body.is_empty(), "{uri}");
}

async fn article_page(pictures: &Pictures) -> String {
    let uri = format!("/articles/{}", pictures.article);
    text(pictures.app.send(get("alice", &uri)).await).await
}

#[tokio::test]
async fn the_full_text_page_names_its_images_by_fetch_time() {
    let pictures = pictures();
    let html = article_page(&pictures).await;
    let id = pictures.article;
    let tag =
        format!(r#"<img src="/images/{id}/0?full={FETCHED_AT}" alt="picture" loading="lazy">"#);
    assert!(html.contains(&tag), "{html}");
    assert_eq!(html.matches("/images/").count(), 1, "{html}");
}

#[tokio::test]
async fn an_image_with_the_fetch_time_comes_from_the_full_text() {
    let pictures = pictures();
    let uri = format!("/images/{}/0?full={FETCHED_AT}", pictures.article);
    let found = answer(&pictures, &uri).await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(found.body, PNG);
    assert_eq!(found.cache, "private, max-age=86400");
    assert_eq!(requested_paths(&pictures), ["/full.png"]);
}

#[tokio::test]
async fn an_image_without_the_fetch_time_comes_from_the_feed_while_full_text_is_shown() {
    let pictures = pictures();
    let uri = format!("/images/{}/0", pictures.article);
    let found = answer(&pictures, &uri).await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(requested_paths(&pictures), ["/feed.png"]);
}

#[tokio::test]
async fn feed_image_numbers_do_not_count_full_text_images() {
    let pictures = pictures_at(ARTICLE_URL, |server| {
        let one = image_tag(server.url("/one.png").as_str());
        let two = image_tag(server.url("/two.png").as_str());
        format!("{one}{two}")
    });
    let id = pictures.article;
    assert_not_found(&pictures, &format!("/images/{id}/1")).await;
    assert!(requested_paths(&pictures).is_empty());
    let second = answer(&pictures, &format!("/images/{id}/1?full={FETCHED_AT}")).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(requested_paths(&pictures), ["/two.png"]);
}

#[tokio::test]
async fn an_image_number_beyond_the_full_text_is_not_found() {
    let pictures = pictures();
    let uri = format!("/images/{}/1?full={FETCHED_AT}", pictures.article);
    assert_not_found(&pictures, &uri).await;
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn a_wrong_fetch_time_is_not_found() {
    let pictures = pictures();
    let id = pictures.article;
    for full in [0, FETCHED_AT - 1, FETCHED_AT + 1, -FETCHED_AT] {
        assert_not_found(&pictures, &format!("/images/{id}/0?full={full}")).await;
    }
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn the_address_of_an_older_full_text_is_not_found() {
    let pictures = pictures();
    let newer = image_tag(pictures.server.url("/newer.png").as_str());
    store_full_text(&pictures, &newer, FETCHED_AT + 60);
    let uri = format!("/images/{}/0?full={FETCHED_AT}", pictures.article);
    assert_not_found(&pictures, &uri).await;
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn a_fetch_time_that_is_not_a_number_is_not_found() {
    let pictures = pictures();
    let id = pictures.article;
    for full in ["", "abc", "1700000100x", "1.5", "99999999999999999999999"] {
        assert_not_found(&pictures, &format!("/images/{id}/0?full={full}")).await;
    }
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn a_full_text_image_is_not_found_after_switching_back() {
    let pictures = pictures();
    let id = pictures.article;
    let delete = request("alice", "POST", &format!("/articles/{id}/full-text/delete"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        pictures.app.send(delete).await.status(),
        StatusCode::SEE_OTHER
    );
    assert_not_found(&pictures, &format!("/images/{id}/0?full={FETCHED_AT}")).await;
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn another_users_full_text_image_is_not_found() {
    let pictures = pictures();
    pictures.app.add_user("bob");
    let uri = format!("/images/{}/0?full={FETCHED_AT}", pictures.article);
    let found = answer_as(&pictures, "bob", &uri).await;
    assert_eq!(found.status, StatusCode::NOT_FOUND);
    assert!(requested_paths(&pictures).is_empty());
}

#[tokio::test]
async fn a_full_text_image_request_has_only_the_article_origin_as_referer() {
    let pictures = pictures();
    let uri = format!("/images/{}/0?full={FETCHED_AT}", pictures.article);
    answer(&pictures, &uri).await;
    let requests = pictures.server.requests();
    assert_eq!(
        requests[0].header("Referer"),
        Some("https://blog.example:8443/")
    );
    assert_eq!(requests[0].header("Cookie"), None);
}

#[tokio::test]
async fn a_relative_full_text_image_is_resolved_against_the_article_url() {
    let pictures = pictures_at(ARTICLE_URL, |_| image_tag("../media/rel.png"));
    let article_url = pictures.server.url("/posts/one").to_string();
    pictures
        .app
        .state
        .lock_db()
        .execute("UPDATE articles SET url = ?1", [article_url])
        .unwrap();
    let uri = format!("/images/{}/0?full={FETCHED_AT}", pictures.article);
    let found = answer(&pictures, &uri).await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(requested_paths(&pictures), ["/media/rel.png"]);
}

#[tokio::test]
async fn markup_in_a_stored_full_text_is_cleaned_when_shown() {
    let pictures = pictures_at(ARTICLE_URL, |_| {
        r#"<p onclick="alert(1)">kept</p><script>alert(2)</script><iframe src="https://evil.example/"></iframe><p><img src="https://img.example.net/a.png" onerror="alert(3)" alt="a"></p>"#.to_owned()
    });
    let html = article_page(&pictures).await;
    assert!(html.contains("<p>kept</p>"), "{html}");
    assert!(!html.contains("alert("), "{html}");
    assert!(!html.contains("evil.example"), "{html}");
    assert!(!html.contains("img.example.net"), "{html}");
}
