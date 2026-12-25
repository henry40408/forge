use super::search_tests::{
    DEC_FIRST_UTC, HOUR, article, attribute, english, field, form, hidden_fields, numbered, page,
    reader, row_ids, search, set_read, site, tags, uri, visible,
};
use super::subscriptions::test_support::{
    App, anonymous, form_request, get, post_form, request, text,
};
use crate::state::now;
use crate::tests::{Sweep, sweep_request};
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use std::collections::BTreeMap;

const BODY_LIMIT: usize = 16 * 1024;

fn read_ids(app: &App) -> Vec<i64> {
    let conn = app.state.lock_db();
    let mut statement = conn
        .prepare("SELECT article_id FROM read_articles ORDER BY article_id")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn tick(id: i64) -> String {
    format!("id-{id}")
}

async fn post(app: &App, fields: &[(&str, &str)]) -> Response {
    app.send(post_form("alice", "/search/mark", fields)).await
}

fn redirect(response: &Response) -> BTreeMap<String, String> {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[LOCATION].to_str().unwrap();
    let query = location.strip_prefix("/search?").expect(location);
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn location_uri(response: &Response) -> String {
    response.headers()[LOCATION].to_str().unwrap().to_owned()
}

async fn submit(app: &App, fields: &[(String, String)], extra: &[(&str, &str)]) -> Response {
    let mut all: Vec<(&str, &str)> = fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    all.extend_from_slice(extra);
    post(app, &all).await
}

async fn picked_fields(app: &App, q: &str) -> Vec<(String, String)> {
    let html = page(app, &uri("/search", &[("q", q), ("pick", "all")])).await;
    hidden_fields(form(&html, "/search/confirm").expect("confirm form"))
}

async fn confirm_page(app: &App, picked: &[(String, String)], direction: &str) -> String {
    let mut pairs: Vec<(&str, &str)> = picked
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    pairs.push(("as", direction));
    page(app, &uri("/search/confirm", &pairs)).await
}

async fn confirm(app: &App, asked: &str, direction: &str) -> Response {
    let form = form(asked, "/search/mark").expect("mark form");
    assert!(form.contains(r#"method="post""#), "{form}");
    let fields = hidden_fields(form);
    if field(&fields, "as") == direction {
        return submit(app, &fields, &[]).await;
    }
    assert!(
        form.contains(&format!(r#"name="as" value="{direction}""#)),
        "{form}"
    );
    submit(app, &fields, &[("as", direction)]).await
}

fn two_readers() -> (App, i64, i64) {
    let (app, alice) = reader();
    let bob = app.add_user("bob");
    let alices = site(&app, alice, "Blog");
    let bobs = site(&app, bob, "Blog");
    (app, alices, bobs)
}

#[tokio::test]
async fn every_search_route_needs_a_login() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = tick(article(&app, feed, "secret", 10));
    let fields = [("q", "secret"), ("as", "read"), (id.as_str(), "on")];
    for path in [
        "/search?q=secret",
        "/search/confirm?q=secret&through=99&as=read",
    ] {
        let response = app.send(anonymous("GET", path)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        assert!(!text(response).await.contains(">secret<"), "{path}");
    }
    let mut stranger = form_request(request("alice", "POST", "/search/mark"), &fields);
    stranger.headers_mut().remove("remote-user");
    let response = app.send(stranger).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(read_ids(&app).is_empty());
}

#[tokio::test]
async fn without_a_session_every_search_route_goes_to_the_login_page() {
    let sweep = Sweep::password();
    sweep.execute(
        "INSERT INTO users (id, username, password_hash, is_admin) VALUES (1, 'alice', 'hash-a', 1)",
    );
    for (method, path) in [
        ("GET", "/search?q=a"),
        ("GET", "/search/confirm?q=a&through=1&as=read"),
        ("POST", "/search/mark"),
    ] {
        let response = sweep.answer(sweep_request(method, path)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{path}");
        assert_eq!(location_uri(&response), "/login", "{path}");
    }
}

#[tokio::test]
async fn a_cross_origin_post_is_refused_and_changes_nothing() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let unread = article(&app, feed, "alpha", 10);
    let read = article(&app, feed, "alpha read", 20);
    set_read(&app, read);
    let id = tick(unread);
    let other = tick(read);
    let cases: [&[(&str, &str)]; 4] = [
        &[("q", "alpha"), ("as", "read"), (&id, "on")],
        &[("q", "alpha"), ("as", "unread"), (&other, "on")],
        &[("q", "alpha"), ("as", "read"), ("through", "999")],
        &[("q", "alpha"), ("as", "unread"), ("through", "999")],
    ];
    for fields in cases {
        for origin in ["cross-site", "same-site"] {
            let mut forged = form_request(request("alice", "POST", "/search/mark"), fields);
            forged
                .headers_mut()
                .insert("sec-fetch-site", origin.parse().unwrap());
            let response = app.send(forged).await;
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{origin} {fields:?}"
            );
            assert_eq!(read_ids(&app), [read], "{origin} {fields:?}");
        }
    }
}

fn body_of_length(id: i64, length: usize) -> Request<Body> {
    let mut body = format!("q=alpha&as=read&id-{id}=on&id-");
    let zeros = length - body.len() - 1;
    body.push_str(&"0".repeat(zeros));
    body.push('9');
    assert_eq!(body.len(), length);
    request("alice", "POST", "/search/mark")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

#[tokio::test]
async fn malformed_ticks_are_skipped_and_repeated_ticks_count_once() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let picked = article(&app, feed, "alpha", 10);
    article(&app, feed, "alpha other", 20);
    let picked_tick = tick(picked);
    let response = post(
        &app,
        &[
            ("q", "alpha"),
            ("as", "read"),
            ("id-", "on"),
            ("id-abc", "on"),
            ("id-1.5", "on"),
            ("id-99999999999999999999", "on"),
            ("id", "2"),
            (&picked_tick, "on"),
            (&picked_tick, "on"),
        ],
    )
    .await;
    assert_eq!(
        redirect(&response),
        params(&[("q", "alpha"), ("marked", "1"), ("as", "read")])
    );
    assert_eq!(read_ids(&app), [picked]);
}

#[tokio::test]
async fn a_body_over_sixteen_kilobytes_is_refused_and_changes_nothing() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "alpha", 10);
    let response = app.send(body_of_length(id, BODY_LIMIT + 1)).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(read_ids(&app).is_empty());
    let response = app.send(body_of_length(id, BODY_LIMIT)).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(read_ids(&app), [id]);
}

#[tokio::test]
async fn bad_confirm_requests_are_rejected_and_change_nothing() {
    let long = "a".repeat(201);
    let cases: [&[(&str, &str)]; 11] = [
        &[("through", "99"), ("as", "read")],
        &[("q", ""), ("through", "99"), ("as", "read")],
        &[("q", "title:"), ("through", "99"), ("as", "read")],
        &[("q", &long), ("through", "99"), ("as", "read")],
        &[("q", "alpha"), ("as", "read")],
        &[("q", "alpha"), ("through", ""), ("as", "read")],
        &[("q", "alpha"), ("through", "abc"), ("as", "read")],
        &[("q", "alpha"), ("through", "1.5"), ("as", "read")],
        &[("q", "alpha"), ("through", "99")],
        &[("q", "alpha"), ("through", "99"), ("as", "")],
        &[("q", "alpha"), ("through", "99"), ("as", "deleted")],
    ];
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for pairs in cases {
        let response = app.send(get("alice", &uri("/search/confirm", pairs))).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{pairs:?}");
        assert!(read_ids(&app).is_empty(), "{pairs:?}");
    }
}

#[tokio::test]
async fn bad_mark_all_posts_are_rejected_and_change_nothing() {
    let long = "a".repeat(201);
    let cases: [&[(&str, &str)]; 8] = [
        &[("q", "alpha"), ("through", "")],
        &[("q", "alpha"), ("through", "abc")],
        &[("q", "alpha"), ("through", "1.5")],
        &[("q", "alpha"), ("through", "99999999999999999999")],
        &[("through", "99")],
        &[("q", ""), ("through", "99")],
        &[("q", "title:"), ("through", "99")],
        &[("q", &long), ("through", "99")],
    ];
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    let read = article(&app, feed, "alpha read", 20);
    set_read(&app, read);
    for case in cases {
        for direction in ["read", "unread"] {
            let mut fields = case.to_vec();
            fields.push(("as", direction));
            let response = post(&app, &fields).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{fields:?}");
            assert_eq!(read_ids(&app), [read], "{fields:?}");
        }
    }
}

#[tokio::test]
async fn an_unknown_direction_is_refused_and_changes_nothing() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "alpha", 10);
    let read = article(&app, feed, "alpha read", 20);
    set_read(&app, read);
    let id = tick(id);
    let other = tick(read);
    let cases: [&[(&str, &str)]; 3] = [
        &[("q", "alpha"), (&id, "on"), (&other, "on")],
        &[("q", "alpha"), ("as", "deleted"), (&id, "on")],
        &[("q", "alpha"), ("as", ""), ("through", "99")],
    ];
    for fields in cases {
        let response = post(&app, fields).await;
        assert!(response.status().is_client_error(), "{fields:?}");
        assert_eq!(read_ids(&app), [read], "{fields:?}");
    }
}

#[tokio::test]
async fn ticked_ids_of_another_user_are_ignored_in_both_directions() {
    let (app, alices, bobs) = two_readers();
    let mine = article(&app, alices, "alpha", 10);
    let theirs = article(&app, bobs, "alpha", 10);
    let theirs_read = article(&app, bobs, "alpha read", 20);
    set_read(&app, theirs_read);
    let mine_text = tick(mine);
    let theirs_text = tick(theirs);
    let theirs_read_text = tick(theirs_read);
    let response = post(
        &app,
        &[
            ("q", "alpha"),
            ("as", "read"),
            (&mine_text, "on"),
            (&theirs_text, "on"),
            ("id-999999", "on"),
        ],
    )
    .await;
    assert_eq!(
        redirect(&response),
        params(&[("q", "alpha"), ("marked", "1"), ("as", "read")])
    );
    assert_eq!(read_ids(&app), [mine, theirs_read]);
    let response = post(
        &app,
        &[("q", "alpha"), ("as", "unread"), (&theirs_read_text, "on")],
    )
    .await;
    assert_eq!(
        redirect(&response),
        params(&[("q", "alpha"), ("marked", "0"), ("as", "unread")])
    );
    assert_eq!(read_ids(&app), [mine, theirs_read]);
}

#[tokio::test]
async fn marking_all_found_never_reaches_another_users_articles() {
    let (app, alices, bobs) = two_readers();
    let mine = article(&app, alices, "alpha", 10);
    let theirs = article(&app, bobs, "alpha", 10);
    let theirs_read = article(&app, bobs, "alpha read", 20);
    set_read(&app, theirs_read);
    let response = post(
        &app,
        &[("q", "alpha"), ("as", "read"), ("through", "999999")],
    )
    .await;
    assert_eq!(redirect(&response)["marked"], "1");
    assert_eq!(read_ids(&app), [mine, theirs_read]);
    let response = post(
        &app,
        &[("q", "alpha"), ("as", "unread"), ("through", "999999")],
    )
    .await;
    assert_eq!(redirect(&response)["marked"], "1");
    assert_eq!(read_ids(&app), [theirs_read], "{theirs}");
}

#[tokio::test]
async fn ticked_rows_report_the_number_changed_in_both_directions() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 3);
    set_read(&app, ids[0]);
    let texts: Vec<String> = ids.iter().copied().map(tick).collect();
    let ticked: Vec<(&str, &str)> = texts.iter().map(|id| (id.as_str(), "on")).collect();
    let cases = [
        ("read", "2", ids.clone(), "已把 2 篇標為已讀。"),
        ("read", "0", ids.clone(), "這些文章原本就是已讀。"),
        ("unread", "3", Vec::new(), "已把 3 篇標為未讀。"),
        ("unread", "0", Vec::new(), "這些文章原本就是未讀。"),
    ];
    for (direction, marked, left_read, status) in cases {
        let mut fields = vec![("q", "post"), ("as", direction)];
        fields.extend(&ticked);
        let response = post(&app, &fields).await;
        let expected = params(&[("q", "post"), ("marked", marked), ("as", direction)]);
        assert_eq!(redirect(&response), expected, "{direction} {marked}");
        assert_eq!(read_ids(&app), left_read, "{direction} {marked}");
        let html = page(&app, &location_uri(&response)).await;
        assert!(html.contains(status), "{status}: {html}");
    }
}

#[tokio::test]
async fn posting_without_ticks_says_to_select_first() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for direction in ["read", "unread"] {
        let response = post(&app, &[("q", "alpha"), ("as", direction)]).await;
        let found = redirect(&response);
        assert_eq!(found["marked"], "none", "{direction}");
        assert_eq!(found["q"], "alpha", "{direction}");
        assert!(read_ids(&app).is_empty(), "{direction}");
        let html = page(&app, &location_uri(&response)).await;
        assert!(html.contains("請先勾選文章。"), "{html}");
    }
}

#[tokio::test]
async fn the_redirect_keeps_the_offset_and_returns_ticks_to_their_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = tick(article(&app, feed, "a & b", 10));
    let response = post(
        &app,
        &[
            ("q", "a & b"),
            ("utc_offset", "480"),
            ("before", "50.7"),
            ("as", "read"),
            (&id, "on"),
        ],
    )
    .await;
    let expected = params(&[
        ("q", "a & b"),
        ("utc_offset", "480"),
        ("before", "50.7"),
        ("marked", "1"),
        ("as", "read"),
    ]);
    assert_eq!(redirect(&response), expected);
    let response = post(
        &app,
        &[
            ("q", "a & b"),
            ("utc_offset", "-300"),
            ("as", "unread"),
            ("through", "999"),
        ],
    )
    .await;
    let expected = params(&[
        ("q", "a & b"),
        ("utc_offset", "-300"),
        ("marked", "1"),
        ("as", "unread"),
    ]);
    assert_eq!(redirect(&response), expected);
}

#[tokio::test]
async fn marking_the_whole_last_page_shows_the_first_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 130);
    let cursor = format!("31.{}", ids[30]);
    let path = uri("/search", &[("q", "is:unread"), ("before", &cursor)]);
    let last = page(&app, &path).await;
    let shown = row_ids(&last);
    assert_eq!(shown.len(), 30);
    let fields = hidden_fields(form(&last, "/search/mark").expect("bulk form"));
    let texts: Vec<String> = shown.iter().copied().map(tick).collect();
    let mut ticks: Vec<(&str, &str)> = vec![("as", "read")];
    ticks.extend(texts.iter().map(|id| (id.as_str(), "on")));
    let response = submit(&app, &fields, &ticks).await;
    assert_eq!(redirect(&response)["before"], cursor);
    let html = page(&app, &location_uri(&response)).await;
    let expected: Vec<i64> = ids[80..].iter().rev().copied().collect();
    assert_eq!(row_ids(&html), expected);
    assert!(html.contains("已把 30 篇標為已讀。"));
    assert!(visible(&html).contains("找到 100 篇文章，這是第 1 到 50 篇。"));
}

#[tokio::test]
async fn confirming_marks_everything_found_across_pages_in_both_directions() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 70);
    let other = article(&app, feed, "unrelated", 500);
    set_read(&app, ids[0]);
    let picked = picked_fields(&app, "post").await;
    let asked = confirm_page(&app, &picked, "read").await;
    assert!(asked.contains("<h1>全部標為已讀</h1>"), "{asked}");
    assert!(
        visible(&asked).contains("把符合「post」的 69 篇未讀文章標為已讀？"),
        "{asked}"
    );
    assert!(asked.contains("標為已讀</button>"), "{asked}");
    assert!(visible(&asked).contains("它們會立刻從首頁移出。之後才抓到的文章不受影響。"));
    assert!(!visible(&asked).contains("來自"), "{asked}");
    assert_eq!(read_ids(&app), [ids[0]]);
    let response = confirm(&app, &asked, "read").await;
    assert_eq!(
        redirect(&response),
        params(&[("q", "post"), ("marked", "69"), ("as", "read")])
    );
    assert_eq!(read_ids(&app), ids);
    let html = page(&app, &location_uri(&response)).await;
    assert!(html.contains("已把 69 篇標為已讀。"), "{html}");

    set_read(&app, other);
    let picked = picked_fields(&app, "post").await;
    let asked = confirm_page(&app, &picked, "unread").await;
    assert!(asked.contains("<h1>全部標為未讀</h1>"), "{asked}");
    assert!(
        visible(&asked).contains("把符合「post」的 70 篇已讀文章標為未讀？"),
        "{asked}"
    );
    assert!(visible(&asked).contains(
        "最近 14 天內發布、而且沒有被過濾的，會重新有機會出現在首頁。之後才抓到的文章不受影響。"
    ));
    let response = confirm(&app, &asked, "unread").await;
    assert_eq!(redirect(&response)["marked"], "70");
    assert_eq!(read_ids(&app), [other]);
}

#[tokio::test]
async fn an_article_fetched_after_the_search_page_stays_unread() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 3);
    let picked = picked_fields(&app, "post").await;
    let late = article(&app, feed, "post late", 1);
    let asked = confirm_page(&app, &picked, "read").await;
    assert!(visible(&asked).contains("的 3 篇未讀文章"), "{asked}");
    let response = confirm(&app, &asked, "read").await;
    assert_eq!(redirect(&response)["marked"], "3");
    assert_eq!(read_ids(&app), ids, "{late}");
}

#[tokio::test]
async fn an_article_fetched_after_the_confirm_page_stays_unread() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 3);
    let picked = picked_fields(&app, "post").await;
    let asked = confirm_page(&app, &picked, "read").await;
    let late = article(&app, feed, "post late", 100);
    let response = confirm(&app, &asked, "read").await;
    assert_eq!(redirect(&response)["marked"], "3");
    assert_eq!(read_ids(&app), ids, "{late}");
}

#[tokio::test]
async fn confirming_uses_the_offset_of_the_search_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let inside = article(&app, feed, "inside", DEC_FIRST_UTC - 4 * HOUR);
    article(&app, feed, "outside", DEC_FIRST_UTC + 20 * HOUR);
    let path = uri(
        "/search",
        &[
            ("q", "date:2026-12-01"),
            ("utc_offset", "480"),
            ("pick", "all"),
        ],
    );
    let html = page(&app, &path).await;
    let picked = hidden_fields(form(&html, "/search/confirm").expect("confirm form"));
    let asked = confirm_page(&app, &picked, "read").await;
    let response = confirm(&app, &asked, "read").await;
    assert_eq!(redirect(&response)["marked"], "1");
    assert_eq!(read_ids(&app), [inside]);
}

#[tokio::test]
async fn nothing_to_change_skips_the_confirm_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "alpha", 10);
    let through = id.to_string();
    let cases = [
        ("unread", through.as_str(), "這些文章原本就是未讀。"),
        ("read", "0", "這些文章原本就是已讀。"),
    ];
    for (direction, through, status) in cases {
        let path = uri(
            "/search/confirm",
            &[
                ("q", "alpha"),
                ("utc_offset", "480"),
                ("through", through),
                ("as", direction),
            ],
        );
        let response = app.send(get("alice", &path)).await;
        assert!(response.status().is_redirection(), "{direction}");
        let location = location_uri(&response);
        let query = location.strip_prefix("/search?").expect(&location);
        let found: BTreeMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        let expected = params(&[
            ("q", "alpha"),
            ("utc_offset", "480"),
            ("marked", "0"),
            ("as", direction),
        ]);
        assert_eq!(found, expected, "{direction}");
        let html = page(&app, &location).await;
        assert!(html.contains(status), "{status}: {html}");
    }
}

fn sites_with_counts(app: &App, alice: i64, counts: &[(&str, i64)]) {
    for (name, count) in counts {
        let feed = site(app, alice, name);
        for number in 0..*count {
            article(app, feed, &format!("common {name} {number}"), number);
        }
    }
}

async fn asked_about_common(app: &App) -> String {
    let picked = picked_fields(app, "common").await;
    confirm_page(app, &picked, "read").await
}

fn assert_in_order(shown: &str, lines: &[(&str, &str)]) {
    let mut rest = shown;
    for (name, count) in lines {
        let (_, after_name) = rest
            .split_once(name)
            .unwrap_or_else(|| panic!("{name}: {shown}"));
        let after_count = after_name.trim_start();
        assert!(after_count.starts_with(count), "{name} {count}: {shown}");
        rest = after_count;
    }
}

#[tokio::test]
async fn the_confirm_page_names_both_of_two_sites() {
    let (app, alice) = reader();
    sites_with_counts(&app, alice, &[("Small", 1), ("Large", 3)]);
    let shown = visible(&asked_about_common(&app).await);
    assert!(shown.contains("來自 2 個網站："), "{shown}");
    assert_in_order(&shown, &[("Large", "3 篇"), ("Small", "1 篇")]);
    assert!(!shown.contains("還有"), "{shown}");
}

#[tokio::test]
async fn the_confirm_page_lists_the_five_largest_sites_and_counts_the_rest() {
    let (app, alice) = reader();
    sites_with_counts(
        &app,
        alice,
        &[
            ("Golf", 1),
            ("Echo", 2),
            ("Delta", 3),
            ("Charlie", 3),
            ("Bravo", 4),
            ("Alpha", 5),
            ("Foxtrot", 1),
        ],
    );
    let shown = visible(&asked_about_common(&app).await);
    assert!(shown.contains("來自 7 個網站："), "{shown}");
    assert_in_order(
        &shown,
        &[
            ("Alpha", "5 篇"),
            ("Bravo", "4 篇"),
            ("Charlie", "3 篇"),
            ("Delta", "3 篇"),
            ("Echo", "2 篇"),
        ],
    );
    assert!(shown.contains("還有 2 個網站"), "{shown}");
    assert!(
        !shown.contains("Foxtrot") && !shown.contains("Golf"),
        "{shown}"
    );
}

#[tokio::test]
async fn sites_with_nothing_to_change_are_not_counted() {
    let (app, alice) = reader();
    sites_with_counts(&app, alice, &[("Open", 2)]);
    let done = site(&app, alice, "Done");
    let read = article(&app, done, "common done", 5);
    set_read(&app, read);
    let shown = visible(&asked_about_common(&app).await);
    assert!(shown.contains("的 2 篇未讀文章"), "{shown}");
    assert!(
        !shown.contains("來自") && !shown.contains("Done"),
        "{shown}"
    );
}

#[tokio::test]
async fn the_confirm_page_escapes_the_query_and_site_names() {
    let (app, alice) = reader();
    let first = site(&app, alice, "<i>One</i>");
    let second = site(&app, alice, "Two & \"Co\"");
    article(&app, first, "<b>x</b>", 10);
    article(&app, second, "<b>x</b>", 20);
    let picked = picked_fields(&app, "<b>x</b>").await;
    let asked = confirm_page(&app, &picked, "read").await;
    assert!(
        !asked.contains("<b>x") && !asked.contains("<i>One"),
        "{asked}"
    );
    assert!(asked.contains("&lt;b&gt;x&lt;/b&gt;"), "{asked}");
    assert!(asked.contains("&lt;i&gt;One&lt;/i&gt;"), "{asked}");
    assert!(asked.contains("Two &amp; &quot;Co&quot;"), "{asked}");
}

#[tokio::test]
async fn the_confirm_page_is_english_in_both_directions() {
    let (app, alice) = reader();
    sites_with_counts(
        &app,
        alice,
        &[("A", 1), ("B", 1), ("C", 1), ("D", 1), ("E", 1), ("F", 1)],
    );
    let ask = |direction| {
        uri(
            "/search/confirm",
            &[("q", "common"), ("through", "999"), ("as", direction)],
        )
    };
    let html = english(&app, &ask("read")).await;
    let shown = visible(&html);
    for line in [
        "Mark all as read",
        "Articles matching \"common\" to mark as read: 6.",
        "Sites: 6",
        "Articles: 1",
        "More sites: 1",
        "They leave the home page at once. Articles fetched later are not affected.",
        "Mark as read",
        "Back",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    assert_eq!(
        redirect(&post(&app, &[("q", "common"), ("as", "read"), ("through", "999")]).await)["marked"],
        "6"
    );
    let shown = visible(&english(&app, &ask("unread")).await);
    for line in [
        "Mark all as unread",
        "Articles matching \"common\" to mark as unread: 6.",
        "Those from the last 14 days that are not filtered may appear on the home page again. Articles fetched later are not affected.",
        "Mark as unread",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
}

#[tokio::test]
async fn marked_articles_leave_the_home_page_at_once() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let current = now();
    let ticked = article(&app, feed, "ticked story", current - HOUR);
    article(&app, feed, "swept story", current - 2 * HOUR);
    article(&app, feed, "kept story", current - 3 * HOUR);
    let home = page(&app, "/").await;
    assert!(home.contains("ticked story") && home.contains("swept story"));
    let id = tick(ticked);
    post(&app, &[("q", "story"), ("as", "read"), (&id, "on")]).await;
    let home = page(&app, "/").await;
    assert!(!home.contains("ticked story"), "{home}");
    assert!(home.contains("swept story"));
    let picked = picked_fields(&app, "swept").await;
    let asked = confirm_page(&app, &picked, "read").await;
    confirm(&app, &asked, "read").await;
    let home = page(&app, "/").await;
    assert!(!home.contains("swept story"), "{home}");
    assert!(home.contains("kept story"));
    let results = page(&app, &search("story")).await;
    assert_eq!(row_ids(&results).len(), 3);
}

#[tokio::test]
async fn opening_an_article_marked_read_records_the_opening() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "alpha", 10);
    set_read(&app, id);
    let response = app.send(get("alice", &format!("/articles/{id}"))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let opened: Option<i64> = app
        .state
        .lock_db()
        .query_row("SELECT opened_at FROM read_articles", [], |row| row.get(0))
        .unwrap();
    assert!(opened.is_some());
}

#[tokio::test]
async fn ticked_rows_are_marked_whatever_the_query_says() {
    for q in ["", "\""] {
        let (app, alice) = reader();
        let feed = site(&app, alice, "Blog");
        let id = article(&app, feed, "alpha", 10);
        let html = page(&app, &search("alpha")).await;
        let tick = tags(&html, "input")
            .into_iter()
            .find(|tag| attribute(tag, "aria-label").as_deref() == Some("選取：alpha"))
            .expect("row checkbox");
        let name = attribute(tick, "name").expect("name");
        let value = attribute(tick, "value").unwrap_or_else(|| "on".to_owned());
        let response = post(&app, &[("q", q), ("as", "read"), (&name, &value)]).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{q:?}");
        assert_eq!(read_ids(&app), [id], "{q:?}");
    }
}

#[tokio::test]
async fn the_confirm_page_keeps_search_current_in_the_nav() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    let picked = picked_fields(&app, "alpha").await;
    let html = confirm_page(&app, &picked, "read").await;
    assert!(
        html.contains(r#"<a href="/search" aria-current="page">搜尋</a>"#),
        "{html}"
    );
}
