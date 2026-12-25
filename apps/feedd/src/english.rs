use crate::full_text::FullTextError;
use crate::level::Level;
use crate::net::{FetchError, Fetcher};
use crate::opml::OpmlError;
use crate::pages::home::{HomeView, home_page};
use crate::pages::subscriptions::{ImportSummary, Messages, SubscriptionRow, manage_page};
use crate::routes::subscriptions::test_support::{App, form_request, get_in, request_in, text};
use crate::routes::subscriptions::tests::{RSS_LINK, site_with_feed_link};
use crate::state::now;
use crate::store::articles::{self, NewArticle};
use crate::store::levels;
use crate::store::read_marks;
use crate::store::subscriptions::Subscription;
use crate::store::test_support::add_feed;
use crate::tests::{Sweep, body_text, sweep_request_in, with_session};
use auth::Viewer;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{ACCEPT_LANGUAGE, CONTENT_TYPE, VARY};
use axum::http::request::Builder;
use axum::http::{Request, StatusCode};
use rusqlite::params;
use std::net::SocketAddr;
use ui::Lang;

const NOW: i64 = 1_700_000_000;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const PROXY: &str = "10.0.0.1:4000";
const OLDER_ARTICLES: i64 = 51;

fn english() -> Viewer {
    Viewer {
        can_log_out: false,
        is_admin: false,
        lang: Lang::En,
    }
}

fn assert_english_page(html: &str) {
    assert!(html.contains(r#"<html lang="en">"#), "{html}");
    ui::assert_no_chinese(html);
    ui::assert_contract(html);
}

fn visible_text(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for character in html.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }
    text
}

fn dated(
    status: &str,
    error: Option<&str>,
    checked: Option<i64>,
    published: Option<i64>,
) -> Subscription {
    Subscription {
        feed_id: 1,
        feed_url: "https://example.com/feed.xml".into(),
        title: "Example Notes".into(),
        site_url: "https://example.com/".into(),
        fetch_status: status.into(),
        fetch_error: error.map(Into::into),
        checked_at: checked,
        last_published_at: published,
        level: Level::Auto,
        is_less: false,
    }
}

fn row(subscription: Subscription) -> SubscriptionRow {
    SubscriptionRow {
        subscription,
        favicon_version: None,
    }
}

fn leveled(level: Level, is_less: bool) -> SubscriptionRow {
    let mut subscription = dated("ok", None, None, None);
    subscription.level = level;
    subscription.is_less = is_less;
    row(subscription)
}

fn manage(rows: &[SubscriptionRow], messages: &Messages) -> String {
    let html = manage_page(english(), rows, messages, NOW).0;
    assert_english_page(&html);
    html
}

fn alice_feed(app: &App) -> (i64, i64) {
    let user = app.add_user("alice");
    let feed = add_feed(&app.state.lock_db(), user, "https://example.com/feed.xml");
    (user, feed)
}

fn new_article<'a>(key: &'a str, title: &'a str, published_at: i64) -> NewArticle<'a> {
    NewArticle {
        dedup_key: key,
        title,
        url: None,
        published_at,
        fetched_at: 0,
        content: "",
    }
}

fn store_article(app: &App, feed: i64, article: &NewArticle) -> i64 {
    let conn = app.state.lock_db();
    articles::insert_new(&conn, feed, article).unwrap();
    conn.query_row(
        "SELECT id FROM articles WHERE feed_id = ?1 AND dedup_key = ?2",
        params![feed, article.dedup_key],
        |row| row.get(0),
    )
    .unwrap()
}

async fn english_page(app: &App, uri: &str) -> String {
    let page = text(app.send(get_in("alice", uri, Lang::En)).await).await;
    assert_english_page(&page);
    page
}

async fn rejected_english(app: &App, url: &str) -> String {
    let request = form_request(
        request_in("alice", "POST", "/subscriptions", Lang::En),
        &[("url", url)],
    );
    let response = app.send(request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let page = text(response).await;
    assert_english_page(&page);
    page
}

fn raw_get(uri: &str) -> Builder {
    Request::builder()
        .uri(uri)
        .header("remote-user", "alice")
        .header("sec-fetch-site", "same-origin")
        .extension(ConnectInfo(PROXY.parse::<SocketAddr>().unwrap()))
}

#[test]
fn subscription_states_show_the_fetch_status_in_english() {
    let cases = [
        (
            dated("ok", None, None, None),
            r#"<div class="meta"><div>OK</div>"#,
        ),
        (
            dated("failed", Some("status-503"), None, None),
            r#"<span class="error">Failed: The server answered HTTP 503</span>"#,
        ),
        (
            dated("failed", Some("找不到主機"), None, None),
            r#"<span class="error">Failed</span>"#,
        ),
        (
            dated("pending", None, None, None),
            "<div>Waiting for the first check</div>",
        ),
    ];
    for (subscription, expected) in cases {
        let html = manage(&[row(subscription)], &Messages::default());
        assert!(html.contains(expected), "{expected}");
    }
}

#[test]
fn subscription_state_line_shows_both_times_in_english() {
    let cases = [
        (
            dated("ok", None, Some(NOW - 27 * MINUTE), Some(NOW - 2 * HOUR)),
            "OK · checked 27 min ago · updated 2 hr ago",
        ),
        (
            dated(
                "failed",
                Some("status-503"),
                Some(NOW - 27 * MINUTE),
                Some(NOW - 2 * HOUR),
            ),
            "Failed: The server answered HTTP 503 · checked 27 min ago · updated 2 hr ago",
        ),
        (
            dated("ok", None, Some(NOW - 27 * MINUTE), None),
            "OK · checked 27 min ago · no articles yet",
        ),
    ];
    for (subscription, line) in cases {
        let html = manage(&[row(subscription)], &Messages::default());
        assert!(visible_text(&html).contains(line), "{line}");
    }
}

#[test]
fn levels_name_the_stored_level_and_what_auto_means_now() {
    let cases = [
        (Level::Auto, false, "Level: Auto (now Normal)"),
        (Level::Auto, true, "Level: Auto (now Less)"),
        (Level::Now, false, "Level: Always"),
        (Level::Normal, false, "Level: Normal"),
        (Level::Less, false, "Level: Less"),
        (Level::Saved, false, "Level: Archive"),
    ];
    for (level, is_less, line) in cases {
        let html = manage(&[leveled(level, is_less)], &Messages::default());
        assert!(html.contains(&format!("<div>{line}</div>")), "{line}");
    }
}

#[test]
fn import_notice_counts_with_and_without_skipped_items() {
    let cases = [
        (
            ImportSummary {
                imported: 2,
                skipped: 0,
            },
            "Subscriptions imported: 2.",
        ),
        (
            ImportSummary {
                imported: 4,
                skipped: 2,
            },
            "Subscriptions imported: 4. Skipped: 2 (invalid URL, duplicate in the file, or already subscribed).",
        ),
    ];
    for (summary, notice) in cases {
        let messages = Messages {
            import_summary: Some(summary),
            ..Messages::default()
        };
        let html = manage(&[], &messages);
        assert!(
            html.contains(&format!(r#"<p role="status">{notice}</p>"#)),
            "{notice}"
        );
    }
}

#[test]
fn every_opml_error_has_an_english_message() {
    let cases = [
        (OpmlError::TooLarge, "The file is larger than 1 MB"),
        (OpmlError::TooManyItems, "More than 1000 entries"),
        (OpmlError::Doctype, "OPML must not contain a DTD"),
        (OpmlError::Invalid, "Not a valid OPML file"),
    ];
    for (error, message) in cases {
        assert_eq!(error.message(Lang::En), message);
    }
}

#[test]
fn every_fetch_error_has_an_english_message_and_survives_its_code() {
    let cases = [
        (
            FetchError::Blocked,
            "Address not allowed (private or local network)",
            "blocked",
        ),
        (FetchError::Timeout, "Connection timed out", "timeout"),
        (FetchError::Connect, "Could not connect", "connect"),
        (FetchError::HostNotFound, "Host not found", "host-not-found"),
        (
            FetchError::TooManyRedirects,
            "Too many redirects",
            "too-many-redirects",
        ),
        (FetchError::Tls, "TLS error", "tls"),
        (
            FetchError::Status(503),
            "The server answered HTTP 503",
            "status-503",
        ),
        (
            FetchError::TooLarge,
            "The content is too large",
            "too-large",
        ),
        (FetchError::NotFeed, "Not an RSS or Atom feed", "not-feed"),
        (
            FetchError::InvalidXml,
            "Could not parse the XML",
            "invalid-xml",
        ),
        (
            FetchError::NoFeedFound,
            "No RSS or Atom feed found on the page",
            "no-feed-found",
        ),
        (
            FetchError::Internal,
            "Internal error while processing the feed",
            "internal",
        ),
    ];
    for (error, message, code) in cases {
        assert_eq!(error.message(Lang::En), message, "{code}");
        assert_eq!(error.code(), code);
        let restored = FetchError::from_code(code).unwrap();
        assert_eq!(restored.message(Lang::En), message, "{code}");
    }
}

#[tokio::test]
async fn home_with_articles_marks_the_read_one_with_a_space_before_read() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let current = now();
    let read = store_article(
        &app,
        feed,
        &new_article("read", "Read Morning", current - HOUR),
    );
    store_article(
        &app,
        feed,
        &new_article("unread", "Fresh Evening", current - 2 * HOUR),
    );
    let opened = app
        .send(get_in("alice", &format!("/articles/{read}"), Lang::En))
        .await;
    assert_eq!(opened.status(), StatusCode::OK);
    let page = english_page(&app, "/").await;
    assert!(page.contains("<h1>Home</h1>"));
    assert!(page.contains("Fresh Evening"));
    assert!(page.contains(r#"<span class="visually-hidden"> (read)</span>"#));
    assert!(page.contains(
        "A new batch every 10 minutes. Read articles leave after 10 to 20 minutes. Find the rest in <a href=\"/subscriptions\">Subscriptions</a>."
    ));
}

#[tokio::test]
async fn home_without_subscriptions_points_to_subscriptions() {
    let app = App::new();
    app.add_user("alice");
    let page = english_page(&app, "/").await;
    assert!(page.contains(
        "No subscriptions yet. Paste a feed URL or import an OPML file in <a href=\"/subscriptions\">Subscriptions</a>."
    ));
}

#[tokio::test]
async fn home_with_nothing_due_says_so() {
    let app = App::new();
    let (user, feed) = alice_feed(&app);
    let current = now();
    let old = store_article(&app, feed, &new_article("old", "Old Post", current - HOUR));
    read_marks::open(&app.state.lock_db(), user, old, current - 3 * HOUR).unwrap();
    let page = english_page(&app, "/").await;
    assert!(page.contains(
        "Nothing to show right now. New subscriptions appear once they are fetched. For other articles, open a site in <a href=\"/subscriptions\">Subscriptions</a>."
    ));
}

#[tokio::test]
async fn home_with_every_subscription_archived_says_so() {
    let app = App::new();
    let (user, feed) = alice_feed(&app);
    levels::set(&app.state.lock_db(), user, feed, Level::Saved).unwrap();
    let page = english_page(&app, "/").await;
    assert!(page.contains(
        "All subscriptions are set to Archive. Change their level in <a href=\"/subscriptions\">Subscriptions</a>."
    ));
}

#[tokio::test]
async fn site_without_articles_says_so_and_links_its_manage_page() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let page = english_page(&app, &format!("/sites/{feed}")).await;
    assert!(page.contains("No articles yet."));
    assert!(page.contains(&format!(
        r#">Search this site</a> · <a href="/subscriptions#feed-{feed}">Subscriptions</a>"#
    )));
    assert!(!page.contains("Older articles"));
}

#[tokio::test]
async fn site_names_untitled_articles_in_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let current = now();
    store_article(&app, feed, &new_article("blank", "  ", current - HOUR));
    let page = english_page(&app, &format!("/sites/{feed}")).await;
    assert!(page.contains("(untitled)"));
    assert!(!page.contains("Older articles"));
}

#[tokio::test]
async fn site_with_older_articles_links_to_them_in_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let current = now();
    for index in 0..OLDER_ARTICLES {
        let key = format!("older-{index}");
        store_article(
            &app,
            feed,
            &new_article(&key, "Older Post", current - index),
        );
    }
    let page = english_page(&app, &format!("/sites/{feed}")).await;
    assert!(page.contains(r#"<nav aria-label="Pages">"#));
    assert!(page.contains(">Older articles</a></nav>"));
}

#[tokio::test]
async fn article_with_missing_images_and_a_footnote_is_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let content = r##"<p>Claim<sup id="r1"><a href="#n1">1</a></sup>.</p><p><img src="data:image/png;base64,AAAA" alt="Chart"></p><p><img src="data:image/png;base64,AAAA"></p><ol><li id="n1"><p>Source. <a href="#r1">↩</a></p></li></ol>"##;
    let article = NewArticle {
        url: Some("https://example.com/post"),
        content,
        ..new_article("images", "Image Notes", now() - HOUR)
    };
    let id = store_article(&app, feed, &article);
    let page = english_page(&app, &format!("/articles/{id}")).await;
    assert!(page.contains("[Image: Chart]"));
    assert!(page.contains("[Image unavailable]"));
    assert!(page.contains(r#"<span class="visually-hidden">Footnote </span>1"#));
}

#[tokio::test]
async fn untitled_article_has_a_placeholder_title_and_an_original_link() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let article = NewArticle {
        url: Some("https://example.com/post"),
        ..new_article("blank", "  ", now() - HOUR)
    };
    let id = store_article(&app, feed, &article);
    let page = english_page(&app, &format!("/articles/{id}")).await;
    assert!(page.contains("(untitled)"));
    assert!(page.contains("Read the original"));
}

#[tokio::test]
async fn empty_subscriptions_page_says_so() {
    let app = App::new();
    app.add_user("alice");
    let page = english_page(&app, "/subscriptions").await;
    assert!(page.contains("<h1>Subscriptions</h1>"));
    assert!(page.contains("<p>No subscriptions yet.</p>"));
}

#[tokio::test]
async fn unsubscribe_page_is_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let page = english_page(&app, &format!("/subscriptions/{feed}/delete")).await;
    assert!(page.contains("<h1>Unsubscribe</h1>"));
    assert!(page.contains("Articles from this website will disappear from your lists."));
    assert!(page.contains(r#"<a href="/subscriptions">Back</a>"#));
}

#[tokio::test]
async fn invalid_and_already_subscribed_urls_are_explained_in_english() {
    let app = App::new();
    alice_feed(&app);
    let invalid = rejected_english(&app, "ftp://example.com/feed").await;
    assert!(invalid.contains(r#"<p role="alert">Invalid URL. Enter an http or https URL.</p>"#));
    let duplicate = rejected_english(&app, "https://example.com/feed.xml").await;
    assert!(duplicate.contains(r#"<p role="alert">You already subscribe to this feed</p>"#));
}

#[tokio::test]
async fn navigation_labels_are_english_for_a_user() {
    let app = App::new();
    app.add_user("alice");
    let page = english_page(&app, "/").await;
    for label in [">Home</a>", ">Subscriptions</a>"] {
        assert!(page.contains(label), "{label}");
    }
    assert!(!page.contains(">Users</a>"));
}

#[tokio::test]
async fn admin_navigation_and_sign_out_are_english() {
    let sweep = Sweep::password();
    sweep.execute(
        "INSERT INTO users (id, username, password_hash, is_admin) VALUES (1, 'alice', 'hash-a', 1)",
    );
    sweep.add_session("english-admin", 1);
    let request = with_session(sweep_request_in("GET", "/", Lang::En), "english-admin");
    let page = body_text(sweep.answer(request).await).await;
    assert_english_page(&page);
    assert!(page.contains(">Account</a>"));
    assert!(page.contains(">Users</a>"));
    assert!(page.contains("Sign out"));
}

#[tokio::test]
async fn login_page_is_english_and_varies_by_language() {
    let sweep = Sweep::password();
    let response = sweep
        .answer(sweep_request_in("GET", "/login", Lang::En))
        .await;
    assert_eq!(response.headers()[VARY], "Accept-Language");
    let page = body_text(response).await;
    assert_english_page(&page);
    assert!(page.contains("Sign in"));
    assert!(page.contains("Username"));
}

#[tokio::test]
async fn feedd_page_and_html_error_page_vary_by_language() {
    let app = App::new();
    app.add_user("alice");
    let page = app.send(get_in("alice", "/", Lang::En)).await;
    assert_eq!(page.headers()[VARY], "Accept-Language");
    let rejected = app
        .send(form_request(
            request_in("alice", "POST", "/subscriptions", Lang::En),
            &[("url", "ftp://example.com/feed")],
        ))
        .await;
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert_eq!(rejected.headers()[VARY], "Accept-Language");
}

#[tokio::test]
async fn a_request_without_accept_language_gets_english() {
    let app = App::new();
    app.add_user("alice");
    let request = raw_get("/").body(Body::empty()).unwrap();
    let page = text(app.send(request).await).await;
    assert_english_page(&page);
    assert!(page.contains("<h1>Home</h1>"));
}

#[tokio::test]
async fn chinese_requests_for_zh_hant_stay_traditional_chinese() {
    let app = App::new();
    app.add_user("alice");
    let page = text(app.send(get_in("alice", "/", Lang::ZhHant)).await).await;
    assert!(page.contains(r#"<html lang="zh-Hant">"#));
    assert!(page.contains("<h1>首頁</h1>"));
}

#[tokio::test]
async fn zh_cn_requests_get_traditional_chinese() {
    let app = App::new();
    app.add_user("alice");
    let request = raw_get("/")
        .header(ACCEPT_LANGUAGE, "zh-CN")
        .body(Body::empty())
        .unwrap();
    let page = text(app.send(request).await).await;
    assert!(page.contains(r#"<html lang="zh-Hant">"#));
    assert!(page.contains("<h1>首頁</h1>"));
}

#[tokio::test]
async fn a_failed_fetch_is_explained_in_english() {
    let app = App::new();
    app.add_user("alice");
    let page = rejected_english(&app, "http://192.168.1.1/feed").await;
    assert!(page.contains(r#"<p role="alert">Address not allowed (private or local network)</p>"#));
}

#[tokio::test]
async fn a_duplicate_found_after_the_fetch_is_explained_in_english() {
    let server = site_with_feed_link(RSS_LINK);
    let app = App::with_fetcher(Fetcher::with_test_origin(server.address()));
    let user = app.add_user("alice");
    let feed_url = server.url("/feed.xml");
    add_feed(&app.state.lock_db(), user, feed_url.as_str());
    let page = rejected_english(&app, server.url("/").as_str()).await;
    assert!(page.contains(r#"<p role="alert">You already subscribe to this feed</p>"#));
}

#[tokio::test]
async fn a_rejected_opml_import_is_explained_in_english() {
    let app = App::new();
    app.add_user("alice");
    let body = "--part\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.opml\"\r\n\r\nnot opml\r\n--part--\r\n";
    let request = request_in("alice", "POST", "/subscriptions/import", Lang::En)
        .header(CONTENT_TYPE, "multipart/form-data; boundary=part")
        .body(Body::from(body))
        .unwrap();
    let response = app.send(request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let page = text(response).await;
    assert_english_page(&page);
    assert!(page.contains(r#"<p role="alert">Not a valid OPML file</p>"#));
}

#[test]
fn subscriptions_page_puts_each_english_text_in_its_place() {
    let html = manage(&[], &Messages::default());
    let cases = [
        ("<h2>", "Subscribe", "</h2>"),
        (r#"<button type="submit">"#, "Subscribe", "</button>"),
        ("<h2>", "Your subscriptions", "</h2>"),
        (r#"download="subscriptions.opml">"#, "Export OPML", "</a>"),
        ("<label>", "OPML file", r#"<input type="file""#),
        (r#"<button type="submit">"#, "Import", "</button>"),
        ("<label>", "Website or feed URL", r#"<input type="text""#),
        (
            r#"<p class="meta" id="url-help">"#,
            "Paste a website or feed URL. For a website, the first RSS or Atom feed on the page is used.",
            "</p>",
        ),
        (
            r#"<p class="meta">"#,
            "Always: in every batch; sites take turns when there are more than 30. Normal: takes turns. Less: takes turns, with about 1/7 as many articles as Normal. Archive: never on the home page. Auto: Normal at first; becomes Less when you have been subscribed for 28 days and opened none of the articles from the last 28 days; opening one brings it back.",
            "</p>",
        ),
    ];
    for (open, label, close) in cases {
        assert!(html.contains(&format!("{open}{label}{close}")), "{label}");
    }
}

#[test]
fn long_chinese_texts_keep_their_wording() {
    let viewer = Viewer {
        lang: Lang::ZhHant,
        ..english()
    };
    let manage = manage_page(viewer, &[], &Messages::default(), NOW).0;
    assert!(manage.contains(
        r#"<p class="meta">立即：每一批都有，超過 30 個時輪流。正常：輪流出現。較少：輪流出現，篇數約是正常的 1/7。只收藏：不出現在首頁。自動：平常是正常；訂閱滿 28 天，而且最近 28 天的文章都沒打開過，就變成較少；打開 1 篇就恢復。</p>"#
    ));
    let home = home_page(viewer, &HomeView::Cards(Vec::new()), NOW).0;
    assert!(home.contains(
        r#"<p class="meta">每 10 分鐘換一批，讀過的 10 到 20 分鐘後移出。其他文章在<a href="/subscriptions">管理訂閱</a>。</p>"#
    ));
    assert_eq!(
        FetchError::Internal.message(Lang::ZhHant),
        "處理 feed 時發生內部錯誤"
    );
}

fn article_with_address(app: &App, feed: i64) -> i64 {
    let article = NewArticle {
        url: Some("https://example.com/post"),
        content: "<p>Summary.</p>",
        ..new_article("full-text", "Full Text Notes", now() - HOUR)
    };
    store_article(app, feed, &article)
}

#[test]
fn every_full_text_error_has_an_english_message_and_survives_its_code() {
    let cases = [
        (
            FullTextError::Fetch(FetchError::Status(503)),
            "The server answered HTTP 503",
            "status-503",
        ),
        (
            FullTextError::Fetch(FetchError::Timeout),
            "Connection timed out",
            "timeout",
        ),
        (
            FullTextError::NotPage,
            "The address is not a web page",
            "not-page",
        ),
        (
            FullTextError::TooComplex,
            "The page is too complex",
            "too-complex",
        ),
        (
            FullTextError::NoText,
            "No article text found on the page",
            "no-text",
        ),
        (
            FullTextError::Internal,
            "Internal error while processing the page",
            "internal",
        ),
    ];
    for (error, message, code) in cases {
        assert_eq!(error.message(Lang::En), message, "{code}");
        assert_eq!(error.code(), code);
        assert_eq!(FullTextError::from_code(code), Some(error));
    }
    assert_eq!(FullTextError::from_code("nope"), None);
}

#[tokio::test]
async fn the_full_text_button_is_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let id = article_with_address(&app, feed);
    let page = english_page(&app, &format!("/articles/{id}")).await;
    assert!(page.contains(r#"<button type="submit">Get the full text</button>"#));
}

#[tokio::test]
async fn a_failed_full_text_fetch_is_explained_on_the_article_in_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let id = article_with_address(&app, feed);
    let cases = [
        ("status-404", "The server answered HTTP 404"),
        ("not-page", "The address is not a web page"),
        ("too-complex", "The page is too complex"),
        ("no-text", "No article text found on the page"),
        ("internal", "Internal error while processing the page"),
    ];
    for (code, reason) in cases {
        let page = english_page(&app, &format!("/articles/{id}?error={code}")).await;
        let alert =
            format!(r#"<p role="alert" id="full-text">Could not get the full text: {reason}</p>"#);
        assert!(page.contains(&alert), "{code}");
    }
}

#[tokio::test]
async fn a_shown_full_text_is_explained_in_english() {
    let app = App::new();
    let (_user, feed) = alice_feed(&app);
    let id = article_with_address(&app, feed);
    app.state
        .lock_db()
        .execute(
            "INSERT INTO full_texts (article_id, content, fetched_at) VALUES (?1, '<p>Whole.</p>', 1)",
            [id],
        )
        .unwrap();
    let page = english_page(&app, &format!("/articles/{id}")).await;
    assert!(page.contains("Full text taken from the original page. It may be incomplete."));
    assert!(page.contains(r#"<button type="submit">Show the feed version</button>"#));
}
