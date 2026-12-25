use super::search_tests::{
    HOUR, article, attribute, english, href, numbered, page, reader, row_ids, search, set_read,
    site, tags, uri, visible,
};
use super::subscriptions::test_support::{
    App, anonymous, form_request, get, get_in, post_form, request, text,
};
use crate::state::now;
use crate::tests::{Sweep, sweep_request};
use axum::http::StatusCode;
use axum::http::header::LOCATION;
use axum::response::Response;
use std::collections::BTreeMap;
use ui::{Lang, escape};

const LIMIT: usize = 100;

async fn post_add(app: &App, user: &str, fields: &[(&str, &str)]) -> Response {
    app.send(post_form(user, "/filters", fields)).await
}

fn rule_id(app: &App, user: i64, rule: &str) -> i64 {
    app.state
        .lock_db()
        .query_row(
            "SELECT id FROM filter_rules WHERE user_id = ?1 AND query = ?2",
            rusqlite::params![user, rule],
            |row| row.get(0),
        )
        .unwrap_or_else(|error| panic!("no rule {rule}: {error}"))
}

fn stored_rules(app: &App) -> Vec<String> {
    let conn = app.state.lock_db();
    let mut statement = conn
        .prepare("SELECT query FROM filter_rules ORDER BY id")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

async fn add_rule(app: &App, user: &str, rule: &str) {
    let response = post_add(app, user, &[("q", rule)]).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "{rule}");
    let target = location(&response);
    assert!(target.ends_with("&filtered=1"), "{rule}: {target}");
}

async fn fill_rules(app: &App, user: &str, count: usize) {
    for number in 0..count {
        add_rule(app, user, &format!("word{number:03}")).await;
    }
}

async fn post_delete(app: &App, user: &str, id: &str) -> Response {
    let path = format!("/filters/{id}/delete");
    app.send(post_form(user, &path, &[])).await
}

async fn delete_rule(app: &App, id: i64) {
    let response = post_delete(app, "alice", &id.to_string()).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
}

fn location(response: &Response) -> String {
    response.headers()[LOCATION].to_str().unwrap().to_owned()
}

fn parts(target: &str) -> (String, BTreeMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let pairs = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    (path.to_owned(), pairs)
}

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn assert_redirect(response: &Response, path: &str, pairs: &[(&str, &str)]) {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(parts(&location(response)), (path.to_owned(), params(pairs)));
}

fn blog_with(titles: &[&str]) -> (App, i64, i64, Vec<i64>) {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = titles
        .iter()
        .map(|title| article(&app, feed, title, now() - HOUR))
        .collect();
    (app, alice, feed, ids)
}

#[tokio::test]
async fn adding_a_rule_redirects_to_its_search_marked_as_filtered() {
    let (app, _alice, _feed, _ids) = blog_with(&["alpha beta"]);
    let response = post_add(&app, "alice", &[("q", "title:beta")]).await;
    assert_redirect(
        &response,
        "/search",
        &[("q", "title:beta"), ("filtered", "1")],
    );
    assert_eq!(stored_rules(&app), ["title:beta"]);
}

#[tokio::test]
async fn a_rule_is_stored_and_redirected_with_its_whitespace_collapsed() {
    let (app, _alice) = reader();
    let response = post_add(&app, "alice", &[("q", "  title:beta \t\r\n  rc ")]).await;
    assert_redirect(
        &response,
        "/search",
        &[("q", "title:beta rc"), ("filtered", "1")],
    );
    assert_eq!(stored_rules(&app), ["title:beta rc"]);
}

#[tokio::test]
async fn adding_an_existing_rule_redirects_as_filtered_and_stores_it_once() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "title:beta rc").await;
    let response = post_add(&app, "alice", &[("q", "title:beta   rc")]).await;
    assert_redirect(
        &response,
        "/search",
        &[("q", "title:beta rc"), ("filtered", "1")],
    );
    assert_eq!(stored_rules(&app), ["title:beta rc"]);
}

#[tokio::test]
async fn adding_without_a_query_redirects_to_the_plain_search_page() {
    let (app, _alice) = reader();
    let cases: [&[(&str, &str)]; 3] = [&[], &[("q", "")], &[("q", "  \t ")]];
    for fields in cases {
        let response = post_add(&app, "alice", fields).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{fields:?}");
        assert_eq!(location(&response), "/search", "{fields:?}");
    }
    assert!(stored_rules(&app).is_empty());
}

#[tokio::test]
async fn a_query_with_an_error_is_not_added() {
    let (app, _alice) = reader();
    let long = "a".repeat(201);
    for q in ["\"open", "title:beta OR", long.as_str()] {
        let response = post_add(&app, "alice", &[("q", q)]).await;
        assert_redirect(&response, "/search", &[("q", q)]);
    }
    assert!(stored_rules(&app).is_empty());
}

#[tokio::test]
async fn a_query_with_a_date_or_state_condition_is_not_added() {
    let (app, _alice) = reader();
    for q in [
        "date:2026-12-01",
        "-date:<2026-12-01",
        "is:read",
        "title:beta -is:unread",
    ] {
        let response = post_add(&app, "alice", &[("q", q)]).await;
        assert_redirect(&response, "/search", &[("q", q)]);
    }
    assert!(stored_rules(&app).is_empty());
}

#[tokio::test]
async fn quoted_text_that_looks_like_a_state_condition_may_be_a_rule() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "title:\"is is:read\"").await;
    assert_eq!(stored_rules(&app), ["title:\"is is:read\""]);
}

#[tokio::test]
async fn a_rule_of_200_characters_may_be_added() {
    let (app, _alice) = reader();
    let rule = "字".repeat(200);
    add_rule(&app, "alice", &rule).await;
    assert_eq!(stored_rules(&app), [rule]);
}

#[tokio::test]
async fn the_101st_rule_is_not_added() {
    let (app, _alice) = reader();
    fill_rules(&app, "alice", LIMIT).await;
    let response = post_add(&app, "alice", &[("q", "one-more")]).await;
    assert_redirect(&response, "/search", &[("q", "one-more")]);
    assert_eq!(app.count("filter_rules"), LIMIT as i64);
}

#[tokio::test]
async fn adding_an_existing_rule_to_a_full_list_still_redirects_as_filtered() {
    let (app, _alice) = reader();
    fill_rules(&app, "alice", LIMIT).await;
    let response = post_add(&app, "alice", &[("q", "word000")]).await;
    assert_redirect(&response, "/search", &[("q", "word000"), ("filtered", "1")]);
}

#[tokio::test]
async fn another_users_full_list_does_not_limit_this_user() {
    let (app, _alice) = reader();
    app.add_user("bob");
    fill_rules(&app, "bob", LIMIT).await;
    add_rule(&app, "alice", "mine").await;
}

#[tokio::test]
async fn a_cross_origin_add_is_refused_and_stores_nothing() {
    let (app, _alice) = reader();
    for origin in ["cross-site", "same-site"] {
        let mut forged = form_request(request("alice", "POST", "/filters"), &[("q", "beta")]);
        forged
            .headers_mut()
            .insert("sec-fetch-site", origin.parse().unwrap());
        let response = app.send(forged).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}");
    }
    assert!(stored_rules(&app).is_empty());
}

#[tokio::test]
async fn a_cross_origin_delete_is_refused_and_keeps_the_rule() {
    let (app, alice) = reader();
    add_rule(&app, "alice", "beta").await;
    let path = format!("/filters/{}/delete", rule_id(&app, alice, "beta"));
    for origin in ["cross-site", "same-site"] {
        let mut forged = form_request(request("alice", "POST", &path), &[]);
        forged
            .headers_mut()
            .insert("sec-fetch-site", origin.parse().unwrap());
        let response = app.send(forged).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}");
    }
    assert_eq!(stored_rules(&app), ["beta"]);
}

#[tokio::test]
async fn every_filter_route_needs_a_login() {
    let (app, alice) = reader();
    add_rule(&app, "alice", "secret").await;
    let delete = format!("/filters/{}/delete", rule_id(&app, alice, "secret"));
    let seen = app.send(anonymous("GET", "/filters")).await;
    assert_eq!(seen.status(), StatusCode::FORBIDDEN);
    assert!(!text(seen).await.contains("secret"));
    for path in ["/filters", delete.as_str()] {
        let mut stranger = form_request(request("alice", "POST", path), &[("q", "other")]);
        stranger.headers_mut().remove("remote-user");
        let response = app.send(stranger).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(stored_rules(&app), ["secret"]);
}

#[tokio::test]
async fn without_a_session_every_filter_route_goes_to_the_login_page() {
    let sweep = Sweep::password();
    sweep.execute(
        "INSERT INTO users (id, username, password_hash, is_admin) VALUES (1, 'alice', 'hash-a', 1)",
    );
    for (method, path) in [
        ("GET", "/filters"),
        ("POST", "/filters"),
        ("POST", "/filters/1/delete"),
    ] {
        let response = sweep.answer(sweep_request(method, path)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{path}");
        assert_eq!(location(&response), "/login", "{path}");
    }
}

#[tokio::test]
async fn an_add_body_over_the_limit_is_refused() {
    let (app, _alice) = reader();
    let huge = "a".repeat(16 * 1024);
    let response = post_add(&app, "alice", &[("q", &huge)]).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(stored_rules(&app).is_empty());
}

#[tokio::test]
async fn deleting_a_rule_redirects_with_its_query() {
    let (app, alice) = reader();
    let rule = "title:\"a & b\" 100%";
    add_rule(&app, "alice", rule).await;
    let id = rule_id(&app, alice, rule).to_string();
    let response = post_delete(&app, "alice", &id).await;
    assert_redirect(&response, "/filters", &[("deleted", rule)]);
    assert!(stored_rules(&app).is_empty());
}

fn assert_back_to_the_list(response: &Response) {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(response), "/filters");
}

#[tokio::test]
async fn deleting_another_users_rule_keeps_it_and_shows_no_notice() {
    let (app, alice) = reader();
    app.add_user("bob");
    add_rule(&app, "alice", "beta").await;
    let id = rule_id(&app, alice, "beta").to_string();
    assert_back_to_the_list(&post_delete(&app, "bob", &id).await);
    assert_eq!(stored_rules(&app), ["beta"]);
}

#[tokio::test]
async fn deleting_a_rule_that_is_gone_returns_to_the_list_without_a_notice() {
    let (app, alice) = reader();
    add_rule(&app, "alice", "beta").await;
    let id = rule_id(&app, alice, "beta");
    delete_rule(&app, id).await;
    for id in [id.to_string().as_str(), "999", "0", "-1"] {
        assert_back_to_the_list(&post_delete(&app, "alice", id).await);
    }
}

#[tokio::test]
async fn deleting_a_non_number_rule_is_not_found() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "beta").await;
    for id in ["abc", "1x", "1.5", "99999999999999999999"] {
        let response = post_delete(&app, "alice", id).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{id}");
    }
    assert_eq!(stored_rules(&app), ["beta"]);
}

fn main_of(html: &str) -> &str {
    let (_, rest) = html.split_once("<main").expect("main");
    rest.split_once("</main>").expect("main end").0
}

fn delete_form(id: i64, label: &str, rule: &str) -> String {
    let colon = if label == "Delete" { ": " } else { "：" };
    format!(
        r#"<form method="post" action="/filters/{id}/delete"><div class="group"><button type="submit">{label}<span class="visually-hidden">{colon}{rule}</span></button></div></form>"#
    )
}

#[tokio::test]
async fn the_filters_page_without_rules_says_there_are_none() {
    let (app, _alice) = reader();
    let html = page(&app, "/filters").await;
    assert!(html.contains("<title>過濾規則</title>"), "{html}");
    assert!(html.contains(
        r#"<h1>過濾規則</h1><p>符合任何一條規則的文章不出現在首頁，但在網站頁和搜尋仍然找得到。要新增規則，先<a href="/search">搜尋</a>想過濾的文章。</p><p>還沒有過濾規則。</p>"#
    ), "{html}");
    assert!(!main_of(&html).contains("<ul"), "{html}");
    assert!(!html.contains(r#"role="status""#), "{html}");
}

#[tokio::test]
async fn a_rule_row_links_its_search_and_shows_its_count_and_delete_button() {
    let (app, alice, _feed, _ids) = blog_with(&["alpha beta", "gamma beta", "delta"]);
    add_rule(&app, "alice", "title:beta").await;
    let id = rule_id(&app, alice, "title:beta");
    let html = page(&app, "/filters").await;
    let link = href("/search", &[("q", "title:beta")]);
    let form = delete_form(id, "刪除", "title:beta");
    let row = format!(
        r#"<ul class="list cells"><li id="rule-{id}"><div><a href="{link}"><code>title:beta</code></a></div><div class="meta">過濾了 2 篇</div>{form}</li></ul>"#
    );
    assert!(html.contains(&row), "{row}\n{html}");
    assert!(!html.contains("還沒有過濾規則"), "{html}");
}

#[tokio::test]
async fn a_rule_without_matches_counts_zero() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "nothing").await;
    let html = page(&app, "/filters").await;
    assert!(html.contains("過濾了 0 篇"), "{html}");
}

#[tokio::test]
async fn each_rule_counts_its_own_articles_even_when_they_overlap() {
    let (app, _alice, _feed, _ids) = blog_with(&["alpha beta", "gamma beta", "delta"]);
    add_rule(&app, "alice", "beta").await;
    add_rule(&app, "alice", "alpha").await;
    let shown = visible(&page(&app, "/filters").await);
    assert!(shown.contains("alpha過濾了 1 篇"), "{shown}");
    assert!(shown.contains("beta過濾了 2 篇"), "{shown}");
}

#[tokio::test]
async fn rules_are_listed_newest_first() {
    let (app, _alice) = reader();
    for rule in ["zulu", "alpha", "mike"] {
        add_rule(&app, "alice", rule).await;
    }
    let html = page(&app, "/filters").await;
    let at = |rule: &str| html.find(&format!("<code>{rule}</code>")).expect(rule);
    assert!(
        at("mike") < at("alpha") && at("alpha") < at("zulu"),
        "{html}"
    );
}

#[tokio::test]
async fn rule_links_carry_the_encoded_query() {
    let (app, _alice) = reader();
    let rule = "site:\"A & B\" 50% #1 a+b";
    add_rule(&app, "alice", rule).await;
    let html = page(&app, "/filters").await;
    let target = tags(main_of(&html), "a")
        .into_iter()
        .filter_map(|tag| attribute(tag, "href"))
        .find(|target| target.starts_with("/search?"))
        .expect("rule link");
    assert_eq!(
        parts(&target),
        ("/search".to_owned(), params(&[("q", rule)]))
    );
    assert!(!target.contains(['"', ' ', '#']), "{target}");
}

#[tokio::test]
async fn rules_are_escaped_on_the_filters_page() {
    let (app, _alice) = reader();
    let rule = "<i> \"q\" a&amp";
    add_rule(&app, "alice", rule).await;
    let html = page(&app, "/filters").await;
    let shown = escape(rule);
    assert!(html.contains(&format!("<code>{shown}</code>")), "{html}");
    assert!(
        html.contains(&format!(
            r#"<span class="visually-hidden">：{shown}</span>"#
        )),
        "{html}"
    );
    assert!(!html.contains("<i>"), "{html}");
}

#[tokio::test]
async fn the_filters_page_lists_only_the_users_own_rules() {
    let (app, _alice) = reader();
    app.add_user("bob");
    add_rule(&app, "alice", "mine").await;
    add_rule(&app, "bob", "theirs").await;
    let html = page(&app, "/filters").await;
    assert!(html.contains("<code>mine</code>"), "{html}");
    assert!(!html.contains("theirs"), "{html}");
}

#[tokio::test]
async fn the_filters_page_without_rules_is_english_for_english_readers() {
    let (app, _alice) = reader();
    let html = english(&app, "/filters").await;
    assert!(html.contains("<title>Filter rules</title>"), "{html}");
    assert!(html.contains(
        r#"<h1>Filter rules</h1><p>Articles matching any rule stay off the home page. You can still find them on site pages and in search. To add a rule, <a href="/search">search</a> for the articles first.</p><p>No filter rules yet.</p>"#
    ), "{html}");
}

#[tokio::test]
async fn a_rule_row_is_english_for_english_readers() {
    let (app, alice, _feed, _ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "beta").await;
    let id = rule_id(&app, alice, "beta");
    let html = english(&app, "/filters").await;
    let form = delete_form(id, "Delete", "beta");
    let row = format!(r#"<div class="meta">Articles filtered: 1</div>{form}</li>"#);
    assert!(html.contains(&row), "{row}\n{html}");
}

fn deleted_page(rule: &str) -> String {
    uri("/filters", &[("deleted", rule)])
}

#[tokio::test]
async fn the_deleted_notice_links_the_deleted_query() {
    let (app, _alice) = reader();
    let link = href("/search", &[("q", "title:beta")]);
    let html = page(&app, &deleted_page("title:beta")).await;
    assert!(html.contains(&format!(
        r#"<h1>過濾規則</h1><p role="status">已刪除過濾規則：<a href="{link}"><code>title:beta</code></a></p><p>"#
    )), "{html}");
    let html = english(&app, &deleted_page("title:beta")).await;
    assert!(html.contains(&format!(
        r#"<p role="status">Filter rule deleted: <a href="{link}"><code>title:beta</code></a></p>"#
    )), "{html}");
}

#[tokio::test]
async fn the_deleted_notice_shows_and_links_the_collapsed_query() {
    let (app, _alice) = reader();
    let html = page(&app, &deleted_page("  title:beta \t  rc ")).await;
    let link = href("/search", &[("q", "title:beta rc")]);
    let shown = format!(r#"<a href="{link}"><code>title:beta rc</code></a></p>"#);
    assert!(html.contains(&shown), "{html}");
}

#[tokio::test]
async fn the_deleted_notice_escapes_the_query() {
    let (app, _alice) = reader();
    let rule = "<script>x</script> \"a\" &";
    let html = page(&app, &deleted_page(rule)).await;
    assert!(
        html.contains(&format!("<code>{}</code>", escape(rule))),
        "{html}"
    );
    assert!(!html.contains("<script>x"), "{html}");
}

#[tokio::test]
async fn the_deleted_notice_does_not_show_for_an_empty_value() {
    let (app, _alice) = reader();
    let html = page(&app, "/filters?deleted=").await;
    assert!(!html.contains(r#"role="status""#), "{html}");
}

#[tokio::test]
async fn the_deleted_notice_does_not_show_for_text_that_cannot_be_a_rule() {
    let (app, _alice) = reader();
    for text in ["   ", "is:read", "-date:2026-12-01", "\"open"] {
        let html = page(&app, &deleted_page(text)).await;
        assert!(!html.contains(r#"role="status""#), "{text}: {html}");
    }
}

#[tokio::test]
async fn the_deleted_notice_shows_up_to_200_characters_and_no_more() {
    let (app, _alice) = reader();
    let longest = page(&app, &deleted_page(&"字".repeat(200))).await;
    assert!(longest.contains(r#"role="status""#), "{longest}");
    let too_long = page(&app, &deleted_page(&"字".repeat(201))).await;
    assert!(!too_long.contains(r#"role="status""#), "{too_long}");
    assert!(!too_long.contains('字'), "{too_long}");
}

#[tokio::test]
async fn the_deleted_notice_goes_once_the_rule_exists_again() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "title:beta rc").await;
    for text in ["title:beta rc", "  title:beta    rc "] {
        let html = page(&app, &deleted_page(text)).await;
        assert!(!html.contains(r#"role="status""#), "{text}: {html}");
    }
}

#[tokio::test]
async fn another_users_rule_does_not_hide_the_deleted_notice() {
    let (app, _alice) = reader();
    app.add_user("bob");
    add_rule(&app, "bob", "beta").await;
    let html = page(&app, &deleted_page("beta")).await;
    assert!(html.contains(r#"role="status""#), "{html}");
}

fn offered(q: &str) -> String {
    let q = escape(q);
    format!(
        r#"<form method="post" action="/filters"><input type="hidden" name="q" value="{q}"><p id="filter-help">新增為過濾規則後，符合「<strong>{q}</strong>」的文章，包括之後抓到的，都不出現在首頁。</p><button type="submit" aria-describedby="filter-help">新增為過濾規則</button></form>"#
    )
}

fn offered_in_english(q: &str) -> String {
    let q = escape(q);
    format!(
        r#"<form method="post" action="/filters"><input type="hidden" name="q" value="{q}"><p id="filter-help">After you add this rule, articles matching <strong>{q}</strong>, including ones fetched later, stay off the home page.</p><button type="submit" aria-describedby="filter-help">Add as filter rule</button></form>"#
    )
}

fn assert_no_rule_state(html: &str) {
    for marker in [
        r#"action="/filters""#,
        "/filters#rule-",
        "filter-help",
        "不能新增為過濾規則",
        "過濾規則最多",
    ] {
        assert!(!html.contains(marker), "{marker}: {html}");
    }
}

fn assert_before_the_results(html: &str, line: &str, block: &str) {
    let line = html.find(line).unwrap_or_else(|| panic!("{line}: {html}"));
    let block = html
        .find(block)
        .unwrap_or_else(|| panic!("{block}: {html}"));
    assert!(line < block, "{html}");
    if let Some(pick) = html.find(r#"action="/search/mark""#) {
        assert!(block < pick, "{html}");
    }
}

#[tokio::test]
async fn a_search_offers_to_add_itself_between_the_count_and_the_results() {
    let (app, _alice, _feed, _ids) = blog_with(&["alpha beta"]);
    let html = page(&app, &search("beta")).await;
    assert_before_the_results(&html, "找到 1 篇文章", &offered("beta"));
    assert!(html.contains(r#"action="/search/mark""#), "{html}");
}

#[tokio::test]
async fn a_search_without_results_still_offers_to_add_itself() {
    let (app, _alice) = reader();
    let html = page(&app, &search("nothing")).await;
    assert_before_the_results(&html, "沒有符合的文章。", &offered("nothing"));
    let html = english(&app, &search("nothing")).await;
    assert_before_the_results(&html, "No articles match.", &offered_in_english("nothing"));
}

#[tokio::test]
async fn the_offer_is_english_for_english_readers() {
    let (app, _alice, _feed, _ids) = blog_with(&["alpha beta"]);
    let html = english(&app, &search("beta")).await;
    assert!(html.contains(&offered_in_english("beta")), "{html}");
}

#[tokio::test]
async fn the_offer_holds_the_collapsed_query() {
    let (app, _alice) = reader();
    let html = page(&app, &search("  title:beta \t  rc ")).await;
    assert!(html.contains(&offered("title:beta rc")), "{html}");
}

#[tokio::test]
async fn the_offer_escapes_the_query() {
    let (app, _alice) = reader();
    let q = "title:\"<b>x</b> & y\"";
    let html = page(&app, &search(q)).await;
    assert!(html.contains(&offered(q)), "{html}");
    assert!(!html.contains("<b>x"), "{html}");
}

#[tokio::test]
async fn an_empty_search_or_one_with_an_error_has_no_rule_state() {
    let (app, _alice) = reader();
    for path in ["/search", "/search?q=+++", "/search?q=%22open&filtered=1"] {
        assert_no_rule_state(&page(&app, path).await);
    }
}

#[tokio::test]
async fn a_search_that_is_a_rule_says_so_and_links_its_row() {
    let (app, alice, _feed, _ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "title:alpha beta").await;
    let id = rule_id(&app, alice, "title:alpha beta");
    let q = search("title:alpha    beta");
    let html = page(&app, &q).await;
    let line =
        format!(r#"<p>這個條件已經是過濾規則。<a href="/filters#rule-{id}">管理過濾規則</a></p>"#);
    assert_before_the_results(&html, "找到 1 篇文章", &line);
    assert!(!html.contains(r#"action="/filters""#), "{html}");
    assert!(!html.contains("已新增"), "{html}");
    assert!(!html.contains(r#"role="status""#), "{html}");
    let html = english(&app, &q).await;
    assert!(html.contains(&format!(
        r#"<p>This search is already a filter rule. <a href="/filters#rule-{id}">Manage filter rules</a></p>"#
    )), "{html}");
}

fn just_added(q: &str) -> String {
    uri("/search", &[("q", q), ("filtered", "1")])
}

#[tokio::test]
async fn right_after_adding_the_search_page_says_how_many_were_filtered() {
    let (app, alice, _feed, _ids) = blog_with(&["alpha beta", "gamma beta", "delta"]);
    add_rule(&app, "alice", "beta").await;
    let id = rule_id(&app, alice, "beta");
    let html = page(&app, &just_added("beta")).await;
    let line = format!(
        r#"<p role="status">已新增過濾規則，過濾了 2 篇文章。<a href="/filters#rule-{id}">管理過濾規則</a></p>"#
    );
    assert_before_the_results(&html, "找到 2 篇文章", &line);
    assert!(!html.contains("這個條件已經是過濾規則"), "{html}");
    assert!(!html.contains(r#"action="/filters""#), "{html}");
    let html = english(&app, &just_added("beta")).await;
    assert!(html.contains(&format!(
        r#"<p role="status">Filter rule added. Articles filtered: 2. <a href="/filters#rule-{id}">Manage filter rules</a></p>"#
    )), "{html}");
}

#[tokio::test]
async fn right_after_adding_a_rule_without_matches_the_page_says_later_ones_will_be_filtered() {
    let (app, alice) = reader();
    add_rule(&app, "alice", "beta").await;
    let id = rule_id(&app, alice, "beta");
    let html = page(&app, &just_added("beta")).await;
    let line = format!(
        r#"<p role="status">已新增過濾規則。目前沒有符合的文章，之後抓到的會被過濾。<a href="/filters#rule-{id}">管理過濾規則</a></p>"#
    );
    assert_before_the_results(&html, "沒有符合的文章。", &line);
    let html = english(&app, &just_added("beta")).await;
    assert!(html.contains(&format!(
        r#"<p role="status">Filter rule added. No articles match yet; ones fetched later will be filtered. <a href="/filters#rule-{id}">Manage filter rules</a></p>"#
    )), "{html}");
}

#[tokio::test]
async fn only_filtered_1_says_the_rule_was_just_added() {
    let (app, _alice) = reader();
    add_rule(&app, "alice", "beta").await;
    for value in ["", "0", "2", "true"] {
        let path = uri("/search", &[("q", "beta"), ("filtered", value)]);
        let html = page(&app, &path).await;
        assert!(html.contains("這個條件已經是過濾規則。"), "{value}: {html}");
        assert!(!html.contains("已新增"), "{value}: {html}");
    }
}

#[tokio::test]
async fn an_old_added_address_offers_the_rule_again_after_it_was_deleted() {
    let (app, alice, _feed, _ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "beta").await;
    delete_rule(&app, rule_id(&app, alice, "beta")).await;
    let html = page(&app, &just_added("beta")).await;
    assert!(html.contains(&offered("beta")), "{html}");
    assert!(!html.contains("已新增"), "{html}");
    assert!(!html.contains("/filters#rule-"), "{html}");
}

#[tokio::test]
async fn another_users_rule_does_not_make_this_search_a_rule() {
    let (app, _alice) = reader();
    app.add_user("bob");
    add_rule(&app, "bob", "beta").await;
    let html = page(&app, &just_added("beta")).await;
    assert!(html.contains(&offered("beta")), "{html}");
    assert!(!html.contains("/filters#rule-"), "{html}");
}

#[tokio::test]
async fn a_search_with_a_date_or_state_condition_says_it_cannot_be_a_rule() {
    let (app, _alice) = reader();
    for q in ["date:2026-12-01", "beta -date:<2026-12-01", "is:read"] {
        let html = page(&app, &search(q)).await;
        let line = "<p>有 <code>date:</code> 或 <code>is:</code> 的條件不能新增為過濾規則。</p>";
        assert_before_the_results(&html, "沒有符合的文章。", line);
        assert!(!html.contains(r#"action="/filters""#), "{q}: {html}");
        let html = english(&app, &search(q)).await;
        assert!(
            html.contains("<p>A search with <code>date:</code> or <code>is:</code> cannot be a filter rule.</p>"),
            "{q}: {html}"
        );
    }
}

#[tokio::test]
async fn with_100_rules_another_search_says_the_list_is_full() {
    let (app, _alice) = reader();
    fill_rules(&app, "alice", LIMIT).await;
    let html = page(&app, &search("one-more")).await;
    let line = r#"<p>過濾規則最多 100 條。要新增，請先<a href="/filters">刪除一條</a>。</p>"#;
    assert_before_the_results(&html, "沒有符合的文章。", line);
    assert!(!html.contains(r#"action="/filters""#), "{html}");
    let html = english(&app, &search("one-more")).await;
    assert!(html.contains(
        r#"<p>You can have at most 100 filter rules. <a href="/filters">Delete one</a> to add another.</p>"#
    ), "{html}");
}

#[tokio::test]
async fn with_100_rules_an_existing_one_and_a_dated_search_keep_their_own_state() {
    let (app, _alice) = reader();
    fill_rules(&app, "alice", LIMIT).await;
    let existing = page(&app, &search("word000")).await;
    assert!(existing.contains("這個條件已經是過濾規則。"), "{existing}");
    assert!(!existing.contains("過濾規則最多"), "{existing}");
    let dated = page(&app, &search("is:unread")).await;
    assert!(dated.contains("不能新增為過濾規則"), "{dated}");
    assert!(!dated.contains("過濾規則最多"), "{dated}");
}

#[tokio::test]
async fn picking_all_results_and_older_pages_offer_the_whole_search() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    numbered(&app, feed, 70);
    let first = page(&app, &search("post")).await;
    let older = tags(&first, "a")
        .into_iter()
        .filter_map(|tag| attribute(tag, "href"))
        .find(|target| target.contains("before=") && !target.contains("pick="))
        .expect("older link");
    let second = page(&app, &older).await;
    assert_eq!(row_ids(&second).len(), 20);
    assert!(second.contains(&offered("post")), "{second}");
    let all = page(&app, &uri("/search", &[("q", "post"), ("pick", "all")])).await;
    assert!(all.contains(&offered("post")), "{all}");
    assert!(
        all.find(&offered("post")).unwrap() < all.find(r#"action="/search/confirm""#).unwrap(),
        "{all}"
    );
}

#[tokio::test]
async fn search_still_finds_filtered_articles() {
    let (app, _alice, _feed, ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, &search("alpha")).await;
    assert_eq!(row_ids(&html), ids);
}

fn rule_link(id: i64, rule: &str) -> String {
    format!(
        r#"<a href="/filters#rule-{id}"><code>{}</code></a>"#,
        escape(rule)
    )
}

fn item_of(html: &str, article_id: i64) -> &str {
    let needle = format!(r#"<a href="/articles/{article_id}">"#);
    let start = html.find(&needle).expect("article row");
    let rest = &html[start..];
    &rest[..rest.find("</li>").expect("row end")]
}

#[tokio::test]
async fn a_filtered_article_on_the_site_page_names_every_rule_oldest_first() {
    let (app, alice, feed, ids) = blog_with(&["alpha beta", "gamma"]);
    add_rule(&app, "alice", "beta").await;
    add_rule(&app, "alice", "alpha").await;
    let beta = rule_link(rule_id(&app, alice, "beta"), "beta");
    let alpha = rule_link(rule_id(&app, alice, "alpha"), "alpha");
    let path = format!("/sites/{feed}");
    let html = page(&app, &path).await;
    let row = item_of(&html, ids[0]);
    let block = format!(r#"<div class="meta">已過濾：{beta}、{alpha}</div>"#);
    assert!(row.ends_with(&block), "{row}");
    assert!(row.contains(&format!("</time></span>{block}")), "{row}");
    assert!(!item_of(&html, ids[1]).contains("<div"), "{html}");
    assert_eq!(html.matches("已過濾：").count(), 1, "{html}");
    let html = english(&app, &path).await;
    let block = format!(r#"<div class="meta">Filtered by: {beta}, {alpha}</div>"#);
    assert!(item_of(&html, ids[0]).ends_with(&block), "{html}");
    assert!(!item_of(&html, ids[1]).contains("Filtered by"), "{html}");
}

#[tokio::test]
async fn each_filtered_article_on_the_site_page_names_only_its_own_rules() {
    let (app, alice, feed, ids) = blog_with(&["alpha", "beta"]);
    add_rule(&app, "alice", "alpha").await;
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, &format!("/sites/{feed}")).await;
    for (article, rule) in [(ids[0], "alpha"), (ids[1], "beta")] {
        let link = rule_link(rule_id(&app, alice, rule), rule);
        let block = format!(r#"<div class="meta">已過濾：{link}</div>"#);
        let row = item_of(&html, article);
        assert!(row.ends_with(&block), "{rule}: {row}");
    }
}

#[tokio::test]
async fn the_site_page_shows_no_filter_line_once_the_rule_is_deleted() {
    let (app, alice, feed, _ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "beta").await;
    delete_rule(&app, rule_id(&app, alice, "beta")).await;
    let html = page(&app, &format!("/sites/{feed}")).await;
    assert!(!html.contains("已過濾"), "{html}");
    assert!(!html.contains("/filters#rule-"), "{html}");
}

#[tokio::test]
async fn a_rule_of_200_characters_keeps_the_site_page_within_the_contract() {
    let rule = "x".repeat(200);
    let (app, alice, feed, _ids) = blog_with(&[&rule]);
    add_rule(&app, "alice", &rule).await;
    let id = rule_id(&app, alice, &rule);
    let html = page(&app, &format!("/sites/{feed}")).await;
    assert!(html.contains(&rule_link(id, &rule)), "{html}");
}

#[tokio::test]
async fn a_rule_on_the_site_page_is_escaped() {
    let (app, alice, feed, _ids) = blog_with(&["<i>&\"x"]);
    let rule = "<i>&\"x";
    add_rule(&app, "alice", rule).await;
    let id = rule_id(&app, alice, rule);
    let html = page(&app, &format!("/sites/{feed}")).await;
    assert!(html.contains(&rule_link(id, rule)), "{html}");
    assert!(!html.contains("<i>"), "{html}");
}

fn on_home(html: &str, article_id: i64) -> bool {
    html.contains(&format!(r#"<a href="/articles/{article_id}">"#))
}

fn muted_on_home(html: &str, article_id: i64) -> bool {
    html.contains(&format!(
        r#"<li class="muted"><h2><a href="/articles/{article_id}">"#
    ))
}

fn unread_on_home(html: &str, article_id: i64) -> bool {
    html.contains(&format!(r#"<li><h2><a href="/articles/{article_id}">"#))
}

#[tokio::test]
async fn a_filtered_article_leaves_the_home_page_and_returns_unread_when_the_rule_goes() {
    let (app, alice, _feed, ids) = blog_with(&["alpha beta", "gamma"]);
    assert!(unread_on_home(&page(&app, "/").await, ids[0]));
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, "/").await;
    assert!(!on_home(&html, ids[0]), "{html}");
    assert!(on_home(&html, ids[1]), "{html}");
    delete_rule(&app, rule_id(&app, alice, "beta")).await;
    let html = page(&app, "/").await;
    assert!(unread_on_home(&html, ids[0]), "{html}");
    assert_eq!(app.count("read_articles"), 0);
}

#[tokio::test]
async fn filtering_keeps_a_read_article_read() {
    let (app, alice, _feed, ids) = blog_with(&["alpha beta"]);
    let opened = app
        .send(get("alice", &format!("/articles/{}", ids[0])))
        .await;
    assert_eq!(opened.status(), StatusCode::OK);
    add_rule(&app, "alice", "beta").await;
    assert_eq!(app.count("read_articles"), 1);
    delete_rule(&app, rule_id(&app, alice, "beta")).await;
    assert_eq!(app.count("read_articles"), 1);
    let html = page(&app, "/").await;
    assert!(muted_on_home(&html, ids[0]), "{html}");
}

#[tokio::test]
async fn an_article_just_opened_leaves_the_home_page_when_a_new_rule_matches_it() {
    let (app, _alice, _feed, ids) = blog_with(&["alpha beta", "gamma"]);
    app.send(get("alice", &format!("/articles/{}", ids[0])))
        .await;
    assert!(muted_on_home(&page(&app, "/").await, ids[0]));
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, "/").await;
    assert!(!on_home(&html, ids[0]), "{html}");
}

#[tokio::test]
async fn another_users_rule_does_not_filter_this_users_home_page() {
    let (app, _alice, _feed, ids) = blog_with(&["alpha beta"]);
    app.add_user("bob");
    add_rule(&app, "bob", "beta").await;
    assert!(on_home(&page(&app, "/").await, ids[0]));
}

#[tokio::test]
async fn a_read_article_that_is_filtered_is_not_on_the_home_page() {
    let (app, _alice, _feed, ids) = blog_with(&["alpha beta", "gamma"]);
    set_read(&app, ids[0]);
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, "/").await;
    assert!(!on_home(&html, ids[0]), "{html}");
}

const MAY_BE_HIDDEN: &str = r#"有些文章可能被<a href="/filters">過濾規則</a>過濾了。"#;
const MAY_BE_HIDDEN_IN_ENGLISH: &str =
    r#"Some articles may be hidden by your <a href="/filters">filter rules</a>."#;

#[tokio::test]
async fn a_home_page_emptied_by_rules_says_they_may_be_the_reason() {
    let (app, _alice, _feed, _ids) = blog_with(&["alpha beta"]);
    add_rule(&app, "alice", "beta").await;
    let html = page(&app, "/").await;
    let due = html.find("目前沒有要顯示的文章。").expect("notice");
    let hidden = html.find(MAY_BE_HIDDEN).expect("rules sentence");
    assert!(due < hidden, "{html}");
    let html = english(&app, "/").await;
    let due = html.find("Nothing to show right now.").expect("notice");
    let hidden = html.find(MAY_BE_HIDDEN_IN_ENGLISH).expect("rules sentence");
    assert!(due < hidden, "{html}");
}

#[tokio::test]
async fn an_empty_home_page_without_own_rules_does_not_mention_rules() {
    let (app, alice) = reader();
    site(&app, alice, "Blog");
    app.add_user("bob");
    add_rule(&app, "bob", "beta").await;
    let html = page(&app, "/").await;
    assert!(html.contains("目前沒有要顯示的文章。"), "{html}");
    assert!(!html.contains("有些文章可能被"), "{html}");
}

fn nav_links(html: &str) -> Vec<String> {
    let (_, nav) = html.split_once("<nav id=\"site-menu\"").expect("nav");
    let nav = &nav[..nav.find("</nav>").unwrap()];
    tags(nav, "a")
        .into_iter()
        .filter_map(|tag| attribute(tag, "href"))
        .collect()
}

#[tokio::test]
async fn every_page_links_the_filter_rules_right_after_search() {
    let (app, _alice, feed, ids) = blog_with(&["alpha"]);
    let site_path = format!("/sites/{feed}");
    let article_path = format!("/articles/{}", ids[0]);
    for path in [
        "/",
        "/search",
        "/subscriptions",
        "/filters",
        site_path.as_str(),
        article_path.as_str(),
    ] {
        for (lang, label) in [(Lang::ZhHant, "過濾規則"), (Lang::En, "Filter rules")] {
            let html = text(app.send(get_in("alice", path, lang)).await).await;
            let links = nav_links(&html);
            let at = links.iter().position(|link| link == "/search").expect(path);
            assert_eq!(links[at + 1], "/filters", "{path}");
            assert!(html.contains(&format!(">{label}</a>")), "{path}: {html}");
        }
    }
}

#[tokio::test]
async fn the_filters_page_marks_its_nav_link_as_current() {
    let (app, _alice) = reader();
    let html = page(&app, "/filters").await;
    assert!(
        html.contains(r#"<a href="/filters" aria-current="page">過濾規則</a>"#),
        "{html}"
    );
    assert_eq!(html.matches("aria-current").count(), 1, "{html}");
}
