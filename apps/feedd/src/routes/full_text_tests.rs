use super::search_tests::{page, row_ids, search};
use super::subscriptions::test_support::{App, get, request, text};
use crate::net::test_server::{Reply, TestServer, redirect, response};
use crate::state::now;
use crate::store::articles::{NewArticle, insert_new};
use crate::store::test_support::add_feed;
use axum::body::Body;
use axum::http::header::{HeaderValue, LOCATION};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;
use tokio::sync::Semaphore;

const FEED_CONTENT: &str =
    "<p>axolotl summary from the feed, long enough to be shown as the excerpt on a home card.</p>";
const SIGNAL_WAIT: Duration = Duration::from_secs(5);
const PERMIT_PROBE: Duration = Duration::from_millis(100);
const POLL_STEP: Duration = Duration::from_millis(10);
const POLL_LIMIT: usize = 500;
const HOUR: i64 = 3600;
const LONG_WAIT: Duration = Duration::from_secs(24 * 3600);
const TAGS_OVER_LIMIT: usize = 10_001;

struct Reading {
    server: TestServer,
    app: App,
    user: i64,
    article: i64,
}

fn paragraphs() -> String {
    "<p>The pangolin curls into a ball, and its scales overlap like the tiles of a roof, which keeps it safe.</p>"
        .repeat(8)
}

fn article_html(body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Post</title></head><body><nav><a href="/">Start</a></nav><article><h1>Post</h1>{body}</article></body></html>"#
    )
}

fn html_reply(body: &str) -> Reply {
    response(
        "200 OK",
        &[("Content-Type", "text/html; charset=utf-8")],
        body.as_bytes(),
    )
}

fn full_page() -> Reply {
    html_reply(&article_html(&paragraphs()))
}

fn reading(handler: impl Fn() -> Reply + Send + 'static) -> Reading {
    let server = TestServer::start(move |_| handler());
    let app = App::with_fetcher(server.fetcher());
    let user = app.add_user("alice");
    let url = server.url("/post").to_string();
    let article = add_article(&app, user, Some(&url));
    Reading {
        server,
        app,
        user,
        article,
    }
}

fn add_article(app: &App, user: i64, url: Option<&str>) -> i64 {
    let conn = app.state.lock_db();
    let serial: i64 = conn
        .query_row("SELECT count(*) FROM feeds", [], |row| row.get(0))
        .unwrap();
    let feed = add_feed(&conn, user, &format!("https://f{serial}.example/feed.xml"));
    let published_at = now() - HOUR;
    let new = NewArticle {
        dedup_key: "post",
        title: "Post",
        url,
        published_at,
        fetched_at: published_at,
        content: FEED_CONTENT,
    };
    assert!(insert_new(&conn, feed, &new).unwrap());
    conn.last_insert_rowid()
}

fn post(user: &str, uri: &str) -> Request<Body> {
    request(user, "POST", uri).body(Body::empty()).unwrap()
}

fn cross_site(user: &str, uri: &str) -> Request<Body> {
    let mut request = post(user, uri);
    request
        .headers_mut()
        .insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    request
}

fn fetch_uri(article: i64) -> String {
    format!("/articles/{article}/full-text")
}

fn delete_uri(article: i64) -> String {
    format!("/articles/{article}/full-text/delete")
}

fn location(response: &Response) -> &str {
    response.headers()[LOCATION].to_str().unwrap()
}

async fn fetch_full_text(reading: &Reading) -> Response {
    let uri = fetch_uri(reading.article);
    reading.app.send(post("alice", &uri)).await
}

async fn switch_back(reading: &Reading) -> Response {
    let uri = delete_uri(reading.article);
    reading.app.send(post("alice", &uri)).await
}

async fn article_page(app: &App, article: i64, query: &str) -> String {
    let uri = format!("/articles/{article}{query}");
    let response = app.send(get("alice", &uri)).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    text(response).await
}

async fn shown(reading: &Reading) -> String {
    article_page(&reading.app, reading.article, "").await
}

fn fetch_form(article: i64) -> String {
    format!(
        r#"<form method="post" action="/articles/{article}/full-text" data-replace-page="full-text"><button type="submit">抓取全文</button></form>"#
    )
}

fn delete_form(article: i64) -> String {
    format!(
        r#"<p class="meta">這是從原網頁抓取的全文，可能不完整。</p><form method="post" action="/articles/{article}/full-text/delete" data-replace-page="full-text"><button type="submit">改回 feed 的內容</button></form>"#
    )
}

fn stored_text(app: &App, sql: &str, article: i64) -> String {
    app.state
        .lock_db()
        .query_row(sql, [article], |row| row.get(0))
        .unwrap()
}

fn feed_content(app: &App, article: i64) -> String {
    stored_text(app, "SELECT content FROM articles WHERE id = ?1", article)
}

fn full_content(app: &App, article: i64) -> String {
    stored_text(
        app,
        "SELECT content FROM full_texts WHERE article_id = ?1",
        article,
    )
}

fn searchable(app: &App, article: i64) -> String {
    stored_text(
        app,
        "SELECT text FROM article_texts WHERE article_id = ?1",
        article,
    )
}

fn assert_nothing_stored(reading: &Reading) {
    assert_eq!(reading.app.count("full_texts"), 0);
}

fn free_permits(reading: &Reading) -> usize {
    reading.app.state.full_text_permits.available_permits()
}

async fn assert_failed_fetch(reading: &Reading, code: &str, reason: &str) {
    let before = searchable(&reading.app, reading.article);
    let response = fetch_full_text(reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let id = reading.article;
    assert_eq!(
        location(&response),
        format!("/articles/{id}?error={code}#full-text")
    );
    let html = article_page(&reading.app, id, &format!("?error={code}")).await;
    let alert = format!(r#"<p role="alert" id="full-text">抓不到全文：{reason}</p>"#);
    let expected = format!("{FEED_CONTENT}{alert}{}", fetch_form(id));
    assert!(html.contains(&expected), "{html}");
    assert_eq!(feed_content(&reading.app, id), FEED_CONTENT);
    assert_eq!(searchable(&reading.app, id), before);
    assert_nothing_stored(reading);
    assert_eq!(free_permits(reading), 2);
}

#[tokio::test]
async fn an_article_without_full_text_offers_the_fetch_button_above_the_original_link() {
    let reading = reading(full_page);
    let html = shown(&reading).await;
    let url = reading.server.url("/post");
    let expected = format!(
        r#"{FEED_CONTENT}{}<p><a href="{url}""#,
        fetch_form(reading.article)
    );
    assert!(html.contains(&expected), "{html}");
}

#[tokio::test]
async fn an_article_with_long_feed_content_offers_the_button_too() {
    let reading = reading(full_page);
    reading
        .app
        .state
        .lock_db()
        .execute(
            "UPDATE articles SET content = ?1",
            [paragraphs().repeat(20)],
        )
        .unwrap();
    let html = shown(&reading).await;
    assert!(html.contains(&fetch_form(reading.article)), "{html}");
}

#[tokio::test]
async fn a_successful_fetch_redirects_to_the_article() {
    let reading = reading(full_page);
    let response = fetch_full_text(&reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        location(&response),
        format!("/articles/{}", reading.article)
    );
}

#[tokio::test]
async fn a_fetched_article_shows_the_full_text_and_the_way_back() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    let html = shown(&reading).await;
    assert!(html.contains("pangolin"), "{html}");
    assert!(!html.contains("axolotl"), "{html}");
    let url = reading.server.url("/post");
    let expected = format!(r#"{}<p><a href="{url}""#, delete_form(reading.article));
    assert!(html.contains(&expected), "{html}");
    assert!(!html.contains(&fetch_form(reading.article)));
}

#[tokio::test]
async fn a_fetch_stores_one_full_text_beside_the_unchanged_feed_content() {
    let reading = reading(full_page);
    let started = now();
    fetch_full_text(&reading).await;
    assert_eq!(reading.app.count("full_texts"), 1);
    assert!(full_content(&reading.app, reading.article).contains("pangolin"));
    assert_eq!(feed_content(&reading.app, reading.article), FEED_CONTENT);
    let fetched_at: i64 = reading
        .app
        .state
        .lock_db()
        .query_row("SELECT fetched_at FROM full_texts", [], |row| row.get(0))
        .unwrap();
    assert!((started..=now()).contains(&fetched_at), "{fetched_at}");
}

#[tokio::test]
async fn showing_a_stored_full_text_does_not_ask_the_origin_again() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    shown(&reading).await;
    shown(&reading).await;
    assert_eq!(reading.server.requests().len(), 1);
}

#[tokio::test]
async fn fetching_again_replaces_the_stored_full_text() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    reading
        .app
        .state
        .lock_db()
        .execute("UPDATE full_texts SET content = '<p>stale</p>'", [])
        .unwrap();
    let response = fetch_full_text(&reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(reading.app.count("full_texts"), 1);
    assert!(full_content(&reading.app, reading.article).contains("pangolin"));
}

#[tokio::test]
async fn a_redirected_page_is_fetched_and_stored() {
    let server = TestServer::start(|request| match request.path.as_str() {
        "/post" => redirect("/moved"),
        _ => full_page(),
    });
    let app = App::with_fetcher(server.fetcher());
    let user = app.add_user("alice");
    let article = add_article(&app, user, Some(server.url("/post").as_str()));
    let response = app.send(post("alice", &fetch_uri(article))).await;
    assert_eq!(location(&response), format!("/articles/{article}"));
    assert!(full_content(&app, article).contains("pangolin"));
}

#[tokio::test]
async fn fetching_does_not_mark_the_article_read() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    switch_back(&reading).await;
    assert_eq!(reading.app.count("read_articles"), 0);
}

#[tokio::test]
async fn a_fetch_returns_its_permit() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    assert_eq!(free_permits(&reading), 2);
}

#[tokio::test]
async fn a_fetch_waits_for_a_free_permit_before_asking_the_origin() {
    let reading = reading(full_page);
    let permits = Arc::clone(&reading.app.state.full_text_permits);
    let held = permits.acquire_many_owned(2).await.unwrap();
    let pending = fetch_full_text(&reading);
    tokio::pin!(pending);
    let early = tokio::time::timeout(PERMIT_PROBE, &mut pending).await;
    assert!(early.is_err());
    assert!(reading.server.requests().is_empty());
    drop(held);
    assert_eq!(pending.await.status(), StatusCode::SEE_OTHER);
    assert_eq!(reading.app.count("full_texts"), 1);
}

#[tokio::test]
async fn a_permit_is_held_while_the_page_is_downloaded() {
    let shared: Arc<OnceLock<Arc<Semaphore>>> = Arc::default();
    let free_during_download = Arc::new(AtomicUsize::new(usize::MAX));
    let seen = Arc::clone(&shared);
    let free = Arc::clone(&free_during_download);
    let reading = reading(move || {
        let permits = seen.get().unwrap().available_permits();
        free.store(permits, Ordering::SeqCst);
        full_page()
    });
    assert!(
        shared
            .set(Arc::clone(&reading.app.state.full_text_permits))
            .is_ok()
    );
    fetch_full_text(&reading).await;
    assert_eq!(free_during_download.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_permit_has_no_time_limit() {
    let reading = reading(full_page);
    let permits = Arc::clone(&reading.app.state.full_text_permits);
    let _held = permits.acquire_many_owned(2).await.unwrap();
    let waited = tokio::time::timeout(LONG_WAIT, fetch_full_text(&reading)).await;
    assert!(waited.is_err());
}

#[tokio::test]
async fn an_error_status_is_explained_above_the_button() {
    let reading = reading(|| response("404 Not Found", &[], b""));
    assert_failed_fetch(&reading, "status-404", "伺服器回應 HTTP 404").await;
}

#[tokio::test]
async fn a_private_address_is_explained_and_never_contacted() {
    let server = TestServer::start(|_| full_page());
    let app = App::with_fetcher(server.fetcher());
    let user = app.add_user("alice");
    let url = format!("http://127.0.0.1:{}/post", server.address().port());
    let article = add_article(&app, user, Some(&url));
    let reading = Reading {
        server,
        app,
        user,
        article,
    };
    assert_failed_fetch(&reading, "blocked", "位址不允許（私有或本機網路）").await;
    assert!(reading.server.requests().is_empty());
}

#[tokio::test]
async fn an_address_that_is_not_a_web_page_is_explained() {
    let reading = reading(|| {
        response(
            "200 OK",
            &[("Content-Type", "application/pdf")],
            article_html(&paragraphs()).as_bytes(),
        )
    });
    assert_failed_fetch(&reading, "not-page", "這個網址不是網頁").await;
}

#[tokio::test]
async fn a_page_with_too_many_tags_is_explained() {
    let reading = reading(|| html_reply(&article_html(&"<br>".repeat(TAGS_OVER_LIMIT))));
    assert_failed_fetch(&reading, "too-complex", "網頁太複雜").await;
}

#[tokio::test]
async fn a_page_without_text_is_explained() {
    let reading = reading(|| html_reply("<!DOCTYPE html><html><body></body></html>"));
    assert_failed_fetch(&reading, "no-text", "網頁裡找不到文章內容").await;
}

#[tokio::test]
async fn a_processing_error_code_is_not_explained_as_a_feed_error() {
    let reading = reading(full_page);
    let html = article_page(&reading.app, reading.article, "?error=internal").await;
    let alert = r#"<p role="alert" id="full-text">抓不到全文：處理網頁時發生內部錯誤</p>"#;
    assert!(html.contains(alert), "{html}");
}

#[tokio::test]
async fn unknown_and_hostile_error_values_show_nothing() {
    let reading = reading(full_page);
    let plain = shown(&reading).await;
    let queries = [
        "?error=",
        "?error=nope",
        "?error=status-",
        "?error=status-abc",
        "?error=status-99999999",
        "?error=not-page%20",
        "?error=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "?error=%22%3E%3Cimg%20src%3Dx%20onerror%3Dalert(2)%3E",
    ];
    for query in queries {
        let html = article_page(&reading.app, reading.article, query).await;
        assert_eq!(html, plain, "{query}");
    }
}

#[tokio::test]
async fn no_alert_is_shown_over_a_stored_full_text() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    let html = article_page(&reading.app, reading.article, "?error=timeout").await;
    assert!(!html.contains(r#"role="alert""#), "{html}");
    assert!(!html.contains("抓不到全文"), "{html}");
}

#[tokio::test]
async fn switching_back_redirects_and_shows_the_feed_content_again() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    let response = switch_back(&reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        location(&response),
        format!("/articles/{}", reading.article)
    );
    let html = shown(&reading).await;
    assert!(html.contains(FEED_CONTENT), "{html}");
    assert!(html.contains(&fetch_form(reading.article)), "{html}");
    assert!(!html.contains("pangolin"), "{html}");
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn switching_back_without_a_stored_full_text_only_redirects() {
    let reading = reading(full_page);
    let response = switch_back(&reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        location(&response),
        format!("/articles/{}", reading.article)
    );
    assert!(reading.server.requests().is_empty());
}

#[tokio::test]
async fn an_article_without_an_http_address_cannot_be_fetched() {
    let reading = reading(full_page);
    for url in [
        None,
        Some("mailto:a@example.com"),
        Some("ftp://example.com/a"),
    ] {
        let article = add_article(&reading.app, reading.user, url);
        let html = article_page(&reading.app, article, "").await;
        assert!(!html.contains("/full-text"), "{url:?}: {html}");
        assert!(!html.contains("抓取全文"), "{url:?}: {html}");
        let response = reading.app.send(post("alice", &fetch_uri(article))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{url:?}");
    }
    assert!(reading.server.requests().is_empty());
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn another_users_article_cannot_be_fetched() {
    let reading = reading(full_page);
    reading.app.add_user("bob");
    let uri = fetch_uri(reading.article);
    let response = reading.app.send(post("bob", &uri)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(reading.server.requests().is_empty());
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn another_users_full_text_cannot_be_removed() {
    let reading = reading(full_page);
    reading.app.add_user("bob");
    fetch_full_text(&reading).await;
    let uri = delete_uri(reading.article);
    let response = reading.app.send(post("bob", &uri)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(reading.app.count("full_texts"), 1);
    assert!(searchable(&reading.app, reading.article).contains("pangolin"));
}

#[tokio::test]
async fn bad_and_unknown_article_ids_are_not_found() {
    let reading = reading(full_page);
    let unknown = (reading.article + 1).to_string();
    for id in ["abc", "99999999999999999999999", "-1", unknown.as_str()] {
        for uri in [
            format!("/articles/{id}/full-text"),
            format!("/articles/{id}/full-text/delete"),
        ] {
            let response = reading.app.send(post("alice", &uri)).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
    }
    assert!(reading.server.requests().is_empty());
}

#[tokio::test]
async fn unsubscribing_during_the_download_gives_not_found_and_stores_nothing() {
    let shared: Arc<OnceLock<Arc<Mutex<Connection>>>> = Arc::default();
    let seen = Arc::clone(&shared);
    let reading = reading(move || {
        let conn = seen.get().unwrap().lock().unwrap();
        conn.execute("DELETE FROM feeds", []).unwrap();
        full_page()
    });
    assert!(shared.set(Arc::clone(&reading.app.state.db)).is_ok());
    let response = fetch_full_text(&reading).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(reading.server.requests().len(), 1);
    assert_eq!(reading.app.count("articles"), 0);
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn the_database_is_not_locked_during_the_download() {
    let shared: Arc<OnceLock<Arc<Mutex<Connection>>>> = Arc::default();
    let was_free = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&shared);
    let free = Arc::clone(&was_free);
    let reading = reading(move || {
        let lock = seen.get().unwrap().try_lock();
        free.store(lock.is_ok(), Ordering::SeqCst);
        full_page()
    });
    assert!(shared.set(Arc::clone(&reading.app.state.db)).is_ok());
    let response = fetch_full_text(&reading).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(was_free.load(Ordering::SeqCst));
}

#[tokio::test]
async fn leaving_the_page_during_the_download_still_stores_the_full_text() {
    let (arrived, arrival) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let reading = reading(move || {
        let _ = arrived.send(());
        let _ = released.recv_timeout(SIGNAL_WAIT);
        full_page()
    });
    let arrival = tokio::task::spawn_blocking(move || arrival.recv_timeout(SIGNAL_WAIT));
    tokio::select! {
        _ = fetch_full_text(&reading) => panic!("answered before the origin did"),
        seen = arrival => seen.unwrap().unwrap(),
    }
    release.send(()).unwrap();
    for _ in 0..POLL_LIMIT {
        if reading.app.count("full_texts") == 1 {
            return;
        }
        tokio::time::sleep(POLL_STEP).await;
    }
    panic!("the full text was not stored");
}

#[tokio::test]
async fn a_cross_site_fetch_is_refused() {
    let reading = reading(full_page);
    let uri = fetch_uri(reading.article);
    let response = reading.app.send(cross_site("alice", &uri)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(reading.server.requests().is_empty());
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn a_cross_site_switch_back_is_refused() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    let uri = delete_uri(reading.article);
    let response = reading.app.send(cross_site("alice", &uri)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(reading.app.count("full_texts"), 1);
}

#[tokio::test]
async fn reading_and_prefetching_never_fetch() {
    let reading = reading(full_page);
    let article = format!("/articles/{}", reading.article);
    let fetch = fetch_uri(reading.article);
    for method in ["GET", "HEAD"] {
        for uri in [article.as_str(), fetch.as_str()] {
            for header in [None, Some("sec-purpose"), Some("purpose")] {
                let mut builder = request("alice", method, uri);
                if let Some(name) = header {
                    builder = builder.header(name, "prefetch");
                }
                reading.app.send(builder.body(Body::empty()).unwrap()).await;
            }
        }
    }
    assert!(reading.server.requests().is_empty());
    assert_nothing_stored(&reading);
}

#[tokio::test]
async fn search_finds_what_the_page_shows() {
    let reading = reading(full_page);
    let id = reading.article;
    fetch_full_text(&reading).await;
    let full = page(&reading.app, &search("pangolin")).await;
    assert_eq!(row_ids(&full), [id]);
    let summary = page(&reading.app, &search("axolotl")).await;
    assert!(row_ids(&summary).is_empty(), "{summary}");
}

#[tokio::test]
async fn search_finds_the_feed_words_again_after_switching_back() {
    let reading = reading(full_page);
    let id = reading.article;
    fetch_full_text(&reading).await;
    switch_back(&reading).await;
    let summary = page(&reading.app, &search("axolotl")).await;
    assert_eq!(row_ids(&summary), [id]);
    let full = page(&reading.app, &search("pangolin")).await;
    assert!(row_ids(&full).is_empty(), "{full}");
}

#[tokio::test]
async fn the_home_card_keeps_the_feed_excerpt() {
    let reading = reading(full_page);
    fetch_full_text(&reading).await;
    let response = reading.app.send(get("alice", "/")).await;
    let home = text(response).await;
    assert!(
        home.contains("axolotl summary from the feed, long enough"),
        "{home}"
    );
    assert!(!home.contains("pangolin"), "{home}");
}

#[tokio::test]
async fn scripts_from_the_fetched_page_never_reach_the_reader() {
    let reading = reading(|| {
        let hostile = r#"<script>alert(1)</script><p onclick="alert(2)">text <a href="javascript:alert(3)">link</a> <img src="https://img.example.net/a.png" onerror="alert(4)" alt="a"></p>"#;
        html_reply(&article_html(&format!("{}{hostile}", paragraphs())))
    });
    fetch_full_text(&reading).await;
    let html = shown(&reading).await;
    assert!(html.contains("pangolin"), "{html}");
    assert!(!html.contains("alert("), "{html}");
    assert!(!html.contains("img.example.net"), "{html}");
}
