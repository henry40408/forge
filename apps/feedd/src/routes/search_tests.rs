use super::subscriptions::test_support::{App, get, get_in, text};
use crate::state::now;
use crate::store::articles::{NewArticle, insert_new};
use crate::store::favicons::{self, Icon};
use crate::store::test_support::add_feed;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use ui::Lang;

pub(super) const HOUR: i64 = 3600;
pub(super) const DEC_FIRST_UTC: i64 = 1_796_083_200;

pub(super) fn reader() -> (App, i64) {
    let app = App::new();
    let alice = app.add_user("alice");
    (app, alice)
}

pub(super) fn site(app: &App, user: i64, name: &str) -> i64 {
    let conn = app.state.lock_db();
    let serial: i64 = conn
        .query_row("SELECT count(*) FROM feeds", [], |row| row.get(0))
        .unwrap();
    let feed = add_feed(&conn, user, &format!("https://s{serial}.example/feed.xml"));
    conn.execute(
        "UPDATE feeds SET title = ?2 WHERE id = ?1",
        rusqlite::params![feed, name],
    )
    .unwrap();
    feed
}

fn insert(app: &App, feed: i64, article: &NewArticle) -> i64 {
    let conn = app.state.lock_db();
    assert!(insert_new(&conn, feed, article).unwrap());
    conn.last_insert_rowid()
}

fn next_key(app: &App) -> String {
    format!("key-{}", app.count("articles"))
}

pub(super) fn article(app: &App, feed: i64, title: &str, published_at: i64) -> i64 {
    let key = next_key(app);
    let new = NewArticle {
        dedup_key: &key,
        title,
        url: None,
        published_at,
        fetched_at: published_at,
        content: "<p>body</p>",
    };
    insert(app, feed, &new)
}

fn article_with_content(app: &App, feed: i64, title: &str, content: &str) -> i64 {
    let key = next_key(app);
    let new = NewArticle {
        dedup_key: &key,
        title,
        url: None,
        published_at: 1_000,
        fetched_at: 1_000,
        content,
    };
    insert(app, feed, &new)
}

pub(super) fn numbered(app: &App, feed: i64, count: i64) -> Vec<i64> {
    (1..=count)
        .map(|number| article(app, feed, &format!("post {number:03}"), number))
        .collect()
}

pub(super) fn set_read(app: &App, id: i64) {
    app.state
        .lock_db()
        .execute("INSERT INTO read_articles (article_id) VALUES (?1)", [id])
        .unwrap();
}

pub(super) fn uri(path: &str, pairs: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("{path}?{query}")
}

pub(super) fn search(q: &str) -> String {
    uri("/search", &[("q", q)])
}

pub(super) fn href(path: &str, pairs: &[(&str, &str)]) -> String {
    uri(path, pairs).replace('&', "&amp;")
}

pub(super) async fn page(app: &App, uri: &str) -> String {
    let response = app.send(get("alice", uri)).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    let html = text(response).await;
    ui::assert_contract(&html);
    html
}

async fn any_page(app: &App, uri: &str, lang: Lang) -> String {
    let html = text(app.send(get_in("alice", uri, lang)).await).await;
    ui::assert_contract(&html);
    html
}

pub(super) async fn english(app: &App, uri: &str) -> String {
    let html = any_page(app, uri, Lang::En).await;
    assert!(html.contains(r#"<html lang="en">"#), "{uri}: {html}");
    ui::assert_no_chinese(&html);
    html
}

pub(super) fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

pub(super) fn visible(html: &str) -> String {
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
    unescape(&text)
}

pub(super) fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    html.match_indices(&open)
        .map(|(start, _)| &html[start..])
        .filter(|rest| rest[open.len()..].starts_with([' ', '>']))
        .map(|rest| &rest[..=rest.find('>').unwrap()])
        .collect()
}

pub(super) fn attribute(tag: &str, name: &str) -> Option<String> {
    let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
    rest.split_once('"').map(|(value, _)| unescape(value))
}

fn has_flag(tag: &str, name: &str) -> bool {
    tag.trim_end_matches('>')
        .split_whitespace()
        .any(|word| word == name || word.starts_with(&format!("{name}=")))
}

pub(super) fn form<'a>(html: &'a str, action: &str) -> Option<&'a str> {
    let tag = tags(html, "form")
        .into_iter()
        .find(|tag| attribute(tag, "action").as_deref() == Some(action))?;
    let rest = &html[html.find(tag).unwrap()..];
    Some(&rest[..rest.find("</form>").unwrap()])
}

pub(super) fn hidden_fields(form: &str) -> Vec<(String, String)> {
    tags(form, "input")
        .into_iter()
        .filter(|tag| attribute(tag, "type").as_deref() == Some("hidden"))
        .map(|tag| {
            (
                attribute(tag, "name").unwrap(),
                attribute(tag, "value").unwrap_or_default(),
            )
        })
        .collect()
}

pub(super) fn field(fields: &[(String, String)], name: &str) -> String {
    fields
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn row_boxes(html: &str) -> Vec<&str> {
    tags(html, "input")
        .into_iter()
        .filter(|tag| attribute(tag, "name").is_some_and(|name| name.starts_with("id-")))
        .collect()
}

pub(super) fn row_ids(html: &str) -> Vec<i64> {
    row_boxes(html)
        .into_iter()
        .map(|tag| {
            attribute(tag, "name").unwrap()["id-".len()..]
                .parse()
                .unwrap()
        })
        .collect()
}

fn row(html: &str, id: i64) -> &str {
    let needle = format!(r#"name="id-{id}""#);
    let piece = html
        .split("<li")
        .find(|piece| piece.contains(&needle))
        .unwrap_or_else(|| panic!("no row {id} in {html}"));
    &piece[..piece.find("</li>").unwrap()]
}

fn excerpt_of(row: &str) -> Option<&str> {
    let (_, rest) = row.split_once("<p>")?;
    rest.split_once("</p>").map(|(excerpt, _)| excerpt)
}

fn details_is_open(html: &str) -> bool {
    let found = tags(html, "details");
    assert_eq!(found.len(), 1, "{html}");
    has_flag(found[0], "open")
}

fn reversed(ids: &[i64]) -> Vec<i64> {
    ids.iter().rev().copied().collect()
}

#[tokio::test]
async fn a_search_without_conditions_shows_only_the_syntax_help() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for path in ["/search", "/search?q=", "/search?q=+++"] {
        let html = page(&app, path).await;
        assert!(details_is_open(&html), "{path}");
        assert!(row_ids(&html).is_empty(), "{path}");
        assert!(!html.contains(r#"role="alert""#), "{path}");
        assert!(!html.contains("找到"), "{path}");
        assert!(!html.contains("沒有符合的文章。"), "{path}");
    }
}

#[tokio::test]
async fn the_page_has_its_heading_title_nav_and_search_form() {
    let (app, _alice) = reader();
    let html = page(&app, &search("alpha")).await;
    assert!(html.contains("<h1>搜尋</h1>"), "{html}");
    assert!(html.contains("<title>搜尋</title>"), "{html}");
    let home = html.find(r#"<a href="/">首頁</a>"#).expect("home link");
    let here = html
        .find(r#"<a href="/search" aria-current="page">搜尋</a>"#)
        .expect("search link");
    let manage = html
        .find(r#"<a href="/subscriptions">管理訂閱</a>"#)
        .expect("manage link");
    assert!(home < here && here < manage);
    let form = form(&html, "/search").expect("search form");
    assert!(form.contains(r#"method="get""#), "{form}");
    assert!(visible(form).contains("搜尋條件"), "{form}");
    assert!(visible(form).contains("搜尋"), "{form}");
    let input = tags(form, "input")
        .into_iter()
        .find(|tag| attribute(tag, "name").as_deref() == Some("q"))
        .expect("q input");
    assert_eq!(attribute(input, "type").as_deref(), Some("search"));
    assert_eq!(attribute(input, "value").as_deref(), Some("alpha"));
    assert!(!has_flag(input, "maxlength"), "{input}");
    assert_eq!(html.matches("data-utc-offset").count(), 1);
    assert!(html.contains(r#"name="utc_offset" value="" data-utc-offset"#));
    assert!(html.contains(r#"<script src="/ui/pick-rows.js?v="#));
}

#[tokio::test]
async fn details_are_open_only_without_conditions_or_with_an_error() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    let cases = [
        ("", true),
        ("title:", true),
        ("alpha", false),
        ("nothing-matches", false),
    ];
    for (q, open) in cases {
        let html = any_page(&app, &search(q), Lang::ZhHant).await;
        assert_eq!(details_is_open(&html), open, "{q}");
    }
}

#[tokio::test]
async fn search_pages_may_be_cached_by_the_browser() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    numbered(&app, feed, 60);
    for path in [
        "/search",
        "/search?q=post",
        "/search?q=post&pick=all",
        "/search?q=post&before=11.11",
        "/search?q=post&marked=3&as=read",
        "/search?q=title%3A",
    ] {
        let response = app.send(get("alice", path)).await;
        let cache = response
            .headers()
            .get(CACHE_CONTROL)
            .map(|value| value.to_str().unwrap().to_owned())
            .unwrap_or_default();
        assert!(!cache.contains("no-store"), "{path}: {cache}");
    }
}

#[tokio::test]
async fn results_are_newest_first_and_only_the_readers_own() {
    let (app, alice) = reader();
    let bob = app.add_user("bob");
    let feed = site(&app, alice, "Blog");
    let bobs = site(&app, bob, "Blog");
    let newer = article(&app, feed, "alpha newer", 20);
    let older = article(&app, feed, "alpha older", 10);
    article(&app, bobs, "alpha secret", 30);
    let html = page(&app, &search("alpha")).await;
    assert_eq!(row_ids(&html), [newer, older]);
    assert!(!html.contains("secret"));
    assert!(row(&html, newer).contains(&format!(r#"<a href="/articles/{newer}">"#)));
}

#[tokio::test]
async fn the_count_line_names_unread_and_range_only_when_they_say_something() {
    let cases = [
        (1, 0, "找到 1 篇文章。", "Articles found: 1."),
        (3, 0, "找到 3 篇文章。", "Articles found: 3."),
        (3, 3, "找到 3 篇文章。", "Articles found: 3."),
        (
            3,
            1,
            "找到 3 篇文章，其中 2 篇未讀。",
            "Articles found: 3, unread: 2.",
        ),
        (50, 0, "找到 50 篇文章。", "Articles found: 50."),
        (
            51,
            0,
            "找到 51 篇文章，這是第 1 到 50 篇。",
            "Articles found: 51, showing 1 to 50.",
        ),
        (
            51,
            1,
            "找到 51 篇文章，其中 50 篇未讀，這是第 1 到 50 篇。",
            "Articles found: 51, unread: 50, showing 1 to 50.",
        ),
    ];
    for (total, read, zh, en) in cases {
        let (app, alice) = reader();
        let feed = site(&app, alice, "Blog");
        for id in numbered(&app, feed, total).into_iter().take(read) {
            set_read(&app, id);
        }
        let chinese = visible(&page(&app, &search("post")).await);
        assert!(chinese.contains(zh), "{zh}: {chinese}");
        let english = visible(&english(&app, &search("post")).await);
        assert!(english.contains(en), "{en}: {english}");
    }
}

#[tokio::test]
async fn no_match_says_so_without_a_bar_or_pick_all_markup() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for path in ["/search?q=zebra", "/search?q=zebra&pick=all"] {
        let html = page(&app, path).await;
        assert!(html.contains("沒有符合的文章。"), "{path}");
        assert!(form(&html, "/search/mark").is_none(), "{path}");
        assert!(form(&html, "/search/confirm").is_none(), "{path}");
        assert!(!html.contains("data-pick-page"), "{path}");
        assert!(!html.contains("取消選取"), "{path}");
    }
    let html = english(&app, "/search?q=zebra").await;
    assert!(html.contains("No articles match."));
}

#[tokio::test]
async fn pick_all_is_ignored_when_the_query_is_wrong() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    let html = any_page(&app, "/search?q=title%3A&pick=all", Lang::ZhHant).await;
    assert!(html.contains(r#"role="alert""#));
    assert!(row_ids(&html).is_empty());
    assert!(form(&html, "/search/confirm").is_none());
    assert!(!html.contains("data-pick-page"));
    assert!(!html.contains("取消選取"));
}

#[tokio::test]
async fn older_links_walk_all_results_without_repeats_while_articles_arrive() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let mut ids = numbered(&app, feed, 40);
    for number in 0..30 {
        ids.push(article(&app, feed, &format!("post tie {number}"), 41));
    }
    let first = page(&app, &search("post")).await;
    assert_eq!(row_ids(&first).len(), 50);
    let fiftieth = row_ids(&first)[49];
    assert_eq!(fiftieth, ids[20]);
    let cursor = format!("21.{fiftieth}");
    let older = href("/search", &[("q", "post"), ("before", &cursor)]);
    assert!(
        first.contains(&format!(r#"<a href="{older}">較舊的文章</a>"#)),
        "{first}"
    );
    article(&app, feed, "post arrived", 100);
    let second = page(&app, &unescape(&older)).await;
    assert_eq!(row_ids(&second), reversed(&ids[..20]));
    assert!(!second.contains("較舊的文章"));
    assert!(visible(&second).contains("找到 71 篇文章，這是第 52 到 71 篇。"));
}

#[tokio::test]
async fn equal_publication_times_split_across_pages_by_id() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids: Vec<i64> = (0..55)
        .map(|number| article(&app, feed, &format!("post {number}"), 7))
        .collect();
    let first = page(&app, &search("post")).await;
    assert_eq!(row_ids(&first), reversed(&ids[5..]));
    let cursor = format!("7.{}", ids[5]);
    let second = page(&app, &uri("/search", &[("q", "post"), ("before", &cursor)])).await;
    assert_eq!(row_ids(&second), reversed(&ids[..5]));
}

#[tokio::test]
async fn a_cursor_past_the_last_result_shows_the_first_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 3);
    for before in ["1.1", "junk", ""] {
        let path = uri("/search", &[("q", "post"), ("before", before)]);
        let html = page(&app, &path).await;
        assert_eq!(row_ids(&html), reversed(&ids), "{before}");
    }
}

#[tokio::test]
async fn links_and_forms_repeat_the_offset_the_page_was_rendered_with() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 130);
    let highest = ids[129].to_string();
    for offset in ["480", "-300", "0"] {
        let cursor = format!("81.{}", ids[80]);
        let next = format!("31.{}", ids[30]);
        let base = [("q", "post"), ("utc_offset", offset), ("before", &cursor)];
        let path = uri(
            "/search",
            &[base[0], base[1], base[2], ("marked", "2"), ("as", "read")],
        );
        let html = page(&app, &path).await;
        let older = href("/search", &[base[0], base[1], ("before", &next)]);
        assert!(
            html.contains(&format!(r#"<a href="{older}">較舊的文章</a>"#)),
            "{offset}: {html}"
        );
        let all = href("/search", &[base[0], base[1], base[2], ("pick", "all")]);
        assert!(
            html.contains(&format!(r#"href="{all}">選取全部 130 篇</a>"#)),
            "{offset}: {html}"
        );
        let search_form = form(&html, "/search").expect("search form");
        assert_eq!(field(&hidden_fields(search_form), "utc_offset"), offset);
        assert_eq!(html.matches("data-utc-offset").count(), 1, "{offset}");
        assert!(search_form.contains("data-utc-offset"), "{offset}");
        let bulk = hidden_fields(form(&html, "/search/mark").expect("bulk form"));
        assert_eq!(field(&bulk, "q"), "post", "{offset}");
        assert_eq!(field(&bulk, "utc_offset"), offset);
        assert_eq!(field(&bulk, "before"), cursor, "{offset}");

        let picked = page(&app, &unescape(&all)).await;
        let clear = href("/search", &base);
        assert!(
            picked.contains(&format!(r#"href="{clear}">取消選取</a>"#)),
            "{offset}: {picked}"
        );
        let older = href("/search", &[base[0], base[1], ("before", &next)]);
        assert!(picked.contains(&format!(r#"href="{older}">較舊的文章</a>"#)));
        assert_eq!(picked.matches("data-utc-offset").count(), 1, "{offset}");
        let confirm = hidden_fields(form(&picked, "/search/confirm").expect("confirm form"));
        assert_eq!(field(&confirm, "q"), "post", "{offset}");
        assert_eq!(field(&confirm, "utc_offset"), offset);
        assert_eq!(field(&confirm, "through"), highest, "{offset}");

        let path = uri(
            "/search/confirm",
            &[base[0], base[1], ("through", &highest), ("as", "read")],
        );
        let asked = page(&app, &path).await;
        assert!(!asked.contains("data-utc-offset"), "{offset}");
        let post = hidden_fields(form(&asked, "/search/mark").expect("mark form"));
        assert_eq!(field(&post, "q"), "post", "{offset}");
        assert_eq!(field(&post, "utc_offset"), offset);
        assert_eq!(field(&post, "through"), highest, "{offset}");
        let back = href("/search", &[base[0], base[1], ("pick", "all")]);
        assert!(
            asked.contains(&format!(r#"<a href="{back}">返回</a>"#)),
            "{offset}: {asked}"
        );
    }
}

#[tokio::test]
async fn without_an_offset_links_and_forms_carry_none() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 60);
    let html = page(&app, &search("post")).await;
    let cursor = format!("11.{}", ids[10]);
    let older = href("/search", &[("q", "post"), ("before", &cursor)]);
    let all = href("/search", &[("q", "post"), ("pick", "all")]);
    assert!(html.contains(&format!(r#"href="{older}""#)), "{html}");
    assert!(html.contains(&format!(r#"href="{all}""#)), "{html}");
    assert!(!html.contains("utc_offset="), "{html}");
    let bulk = hidden_fields(form(&html, "/search/mark").expect("bulk form"));
    assert_eq!(field(&bulk, "utc_offset"), "");
    assert_eq!(field(&bulk, "before"), "");
}

#[tokio::test]
async fn date_conditions_follow_the_offset() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "late in November UTC", DEC_FIRST_UTC - 4 * HOUR);
    let cases: [(&str, &[i64]); 3] = [("480", &[id]), ("0", &[]), ("junk", &[])];
    for (offset, expected) in cases {
        let path = uri(
            "/search",
            &[("q", "date:2026-12-01"), ("utc_offset", offset)],
        );
        let html = page(&app, &path).await;
        assert_eq!(row_ids(&html), expected, "{offset}");
    }
}

#[tokio::test]
async fn the_bar_offers_marking_and_a_page_checkbox_for_the_script() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "alpha", 10);
    let html = page(&app, &search("alpha")).await;
    let bulk = form(&html, "/search/mark").expect("bulk form");
    assert!(bulk.contains(r#"method="post""#), "{bulk}");
    assert!(bulk.contains(r#"<div class="bar">"#), "{bulk}");
    assert!(bulk.contains(r#"<ul class="picks">"#), "{bulk}");
    assert!(bulk.contains(r#"<button type="submit" name="as" value="read">標為已讀</button>"#));
    assert!(bulk.contains(r#"<button type="submit" name="as" value="unread">標為未讀</button>"#));
    let all = tags(bulk, "input")
        .into_iter()
        .find(|tag| has_flag(tag, "data-pick-page"))
        .expect("page checkbox");
    assert_eq!(attribute(all, "aria-label").as_deref(), Some("全選這一頁"));
    assert!(has_flag(all, "hidden"), "{all}");
    assert!(
        !has_flag(all, "checked") && !has_flag(all, "disabled"),
        "{all}"
    );
    let count = tags(bulk, "span")
        .into_iter()
        .find(|tag| has_flag(tag, "data-pick-count"))
        .expect("tick count");
    assert_eq!(attribute(count, "data-none").as_deref(), Some("還沒勾選"));
    assert_eq!(
        attribute(count, "data-some").as_deref(),
        Some("已勾選 {n} 篇")
    );
    assert_eq!(attribute(count, "aria-live").as_deref(), Some("polite"));
    assert!(has_flag(count, "hidden"), "{count}");
    let boxes = row_boxes(&html);
    assert_eq!(boxes.len(), 1);
    assert_eq!(attribute(boxes[0], "name"), Some(format!("id-{id}")));
    assert_eq!(
        attribute(boxes[0], "aria-label").as_deref(),
        Some("選取：alpha")
    );
    assert!(!has_flag(boxes[0], "checked") && !has_flag(boxes[0], "disabled"));
    assert!(!html.contains("選取全部"), "{html}");
}

#[tokio::test]
async fn pick_all_checks_and_disables_every_row_and_leads_to_the_confirm_page() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 60);
    let older_but_highest = article(&app, feed, "post older", 0);
    article(&app, feed, "unrelated", 500);
    let html = page(&app, "/search?q=post&pick=all").await;
    assert!(form(&html, "/search/mark").is_none(), "{html}");
    let confirm = form(&html, "/search/confirm").expect("confirm form");
    assert!(confirm.contains(r#"method="get""#), "{confirm}");
    let hidden = hidden_fields(confirm);
    assert_eq!(field(&hidden, "q"), "post");
    assert_eq!(field(&hidden, "through"), older_but_highest.to_string());
    assert!(older_but_highest > ids[59]);
    let boxes = row_boxes(&html);
    assert_eq!(boxes.len(), 50);
    for tag in boxes {
        assert!(
            has_flag(tag, "checked") && has_flag(tag, "disabled"),
            "{tag}"
        );
    }
    let all = tags(confirm, "input")
        .into_iter()
        .find(|tag| has_flag(tag, "data-pick-page"))
        .expect("page checkbox");
    assert!(
        has_flag(all, "checked") && has_flag(all, "disabled"),
        "{all}"
    );
    assert!(!has_flag(all, "hidden"), "{all}");
    assert!(confirm.contains(r#"<span class="meta">已選取全部 61 篇</span>"#));
    assert!(!html.contains("data-pick-count"));
    assert!(!html.contains("data-none"));
    let clear = href("/search", &[("q", "post")]);
    assert!(html.contains(&format!(r#"href="{clear}">取消選取</a>"#)));
    assert!(!html.contains("選取全部 61 篇</a>"));
    assert!(confirm.contains(r#"value="read">標為已讀</button>"#));
    assert!(confirm.contains(r#"value="unread">標為未讀</button>"#));
}

#[tokio::test]
async fn bar_buttons_drop_the_direction_that_could_change_nothing() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha unread", 10);
    let read = article(&app, feed, "alpha read", 20);
    set_read(&app, read);
    let cases = [
        ("alpha", true, true),
        ("is:read", false, true),
        ("is:unread", true, false),
        ("alpha is:read", false, true),
        ("-is:read", true, false),
        ("NOT is:unread", false, true),
        ("is:read OR is:unread", true, true),
        ("is:read OR alpha", true, true),
    ];
    for (q, can_read, can_unread) in cases {
        for pick in ["", "&pick=all"] {
            let path = format!("{}{pick}", search(q));
            let html = page(&app, &path).await;
            let read_button = html.contains(r#"value="read">標為已讀</button>"#);
            let unread_button = html.contains(r#"value="unread">標為未讀</button>"#);
            assert_eq!(
                (read_button, unread_button),
                (can_read, can_unread),
                "{q} pick={pick}"
            );
        }
    }
}

#[tokio::test]
async fn read_rows_are_muted_and_say_so() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let unread = article(&app, feed, "alpha unread", 20);
    let read = article(&app, feed, "alpha read", 10);
    set_read(&app, read);
    let html = page(&app, &search("alpha")).await;
    assert!(html.contains(&format!(
        r#"<li class="muted"><input type="checkbox" name="id-{read}""#
    )));
    assert!(html.contains(&format!(r#"<li><input type="checkbox" name="id-{unread}""#)));
    assert!(row(&html, read).contains(r#"<span class="visually-hidden">（已讀）</span></a>"#));
    assert!(!row(&html, unread).contains("已讀"));
}

#[tokio::test]
async fn bold_and_excerpt_follow_the_field_the_condition_names() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Alpha Weekly");
    let id = article_with_content(&app, feed, "Alpha title", "<p>Alpha body</p>");
    let title = "<mark>Alpha</mark> title</a>";
    let name = "<span><mark>Alpha</mark> Weekly</span>";
    let body = "<mark>Alpha</mark> body";
    let cases = [
        ("alpha", true, true, true),
        ("title:alpha", true, false, false),
        ("site:alpha", false, true, false),
        ("content:alpha", false, false, true),
    ];
    for (q, in_title, in_site, in_text) in cases {
        let html = page(&app, &search(q)).await;
        let row = row(&html, id);
        assert_eq!(row.contains(title), in_title, "{q}: {row}");
        assert_eq!(row.contains(name), in_site, "{q}: {row}");
        assert_eq!(excerpt_of(row) == Some(body), in_text, "{q}: {row}");
        assert_eq!(excerpt_of(row).is_some(), in_text, "{q}: {row}");
        let expected = usize::from(in_title) + usize::from(in_site) + usize::from(in_text);
        assert_eq!(row.matches("<mark>").count(), expected, "{q}: {row}");
    }
}

#[tokio::test]
async fn excluded_texts_give_no_bold_and_no_excerpt() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article_with_content(&app, feed, "alpha", "<p>alpha body</p>");
    let html = page(&app, &search("alpha -zebra -content:yak")).await;
    let row = row(&html, id);
    assert!(!row.contains("<mark>zebra") && !row.contains("<mark>yak"));
    let html = page(&app, &search("-zebra")).await;
    assert!(!html.contains("<mark>"));
    assert_eq!(row_ids(&html), [id]);
}

#[tokio::test]
async fn the_excerpt_is_cut_by_characters_around_the_first_match() {
    let before = |count: usize| "前".repeat(count);
    let after = |count: usize| "😀".repeat(count);
    let cases = [
        (
            "cut at both ends",
            format!("{}needle{}", before(60), after(150)),
            format!("…{}<mark>needle</mark>{}…", before(50), after(110)),
        ),
        (
            "exactly the window",
            format!("{}needle{}", before(50), after(110)),
            format!("{}<mark>needle</mark>{}", before(50), after(110)),
        ),
        (
            "one more on each side",
            format!("{}needle{}", before(51), after(111)),
            format!("…{}<mark>needle</mark>{}…", before(50), after(110)),
        ),
    ];
    for (case, content, expected) in cases {
        let (app, alice) = reader();
        let feed = site(&app, alice, "Blog");
        let id = article_with_content(&app, feed, "title", &format!("<p>{content}</p>"));
        let html = page(&app, &search("needle")).await;
        assert_eq!(
            excerpt_of(row(&html, id)),
            Some(expected.as_str()),
            "{case}"
        );
    }
}

#[tokio::test]
async fn each_row_shows_the_favicon_next_to_the_site_name() {
    let (app, alice) = reader();
    let plain = site(&app, alice, "Plain");
    let pictured = site(&app, alice, "Pictured");
    let without = article(&app, plain, "alpha one", 20);
    let with = article(&app, pictured, "alpha two", 10);
    let icon = Icon {
        content_type: "image/png",
        body: &[1, 2, 3],
    };
    favicons::store(&app.state.lock_db(), pictured, icon, 4).unwrap();
    let html = page(&app, &search("alpha")).await;
    assert!(
        row(&html, without).contains(
            r#"<span class="meta"><span><span class="icon" aria-hidden="true">P</span><span>Plain</span></span> · <time"#
        ),
        "{html}"
    );
    assert!(
        row(&html, with).contains(&format!(
            r#"<span class="meta"><span><img class="icon" src="/favicons/{pictured}?v=4" alt="" width="16" height="16"><span>Pictured</span></span> · <time"#
        )),
        "{html}"
    );
}

#[tokio::test]
async fn query_titles_site_names_and_excerpts_are_escaped() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "<i>Site</i> & \"Co\"");
    let id = article_with_content(
        &app,
        feed,
        "<b>bold</b> \"needle\"",
        "<p>&lt;script&gt;alert(1)&lt;/script&gt; needle</p>",
    );
    let html = page(&app, &search("needle")).await;
    let found = row(&html, id);
    assert!(!html.contains("<b>bold") && !html.contains("<i>Site") && !html.contains("<script>"));
    assert!(found.contains("&lt;b&gt;bold&lt;/b&gt; &quot;<mark>needle</mark>&quot;</a>"));
    assert!(found.contains("&lt;i&gt;Site&lt;/i&gt; &amp; &quot;Co&quot;</span>"));
    assert!(
        excerpt_of(found)
            .unwrap()
            .starts_with("&lt;script&gt;alert(1)&lt;/script&gt; <mark>needle</mark>"),
        "{found}"
    );
    let label = attribute(row_boxes(&html)[0], "aria-label");
    assert_eq!(label.as_deref(), Some("選取：<b>bold</b> \"needle\""));

    let hostile = "\"><script>x</script>&'";
    for pick in ["", "all"] {
        let path = uri("/search", &[("q", hostile), ("pick", pick)]);
        let html = any_page(&app, &path, Lang::ZhHant).await;
        assert!(!html.contains("<script>"), "{html}");
        assert!(
            html.contains(r#"value="&quot;&gt;&lt;script&gt;x&lt;/script&gt;&amp;&#39;""#),
            "{html}"
        );
    }
}

#[tokio::test]
async fn every_query_error_is_explained_in_both_languages_and_searches_nothing() {
    let long = "a".repeat(201);
    let cases = [
        (
            long.as_str(),
            "搜尋條件最多 200 個字。",
            "A search can have at most 200 characters.",
        ),
        (
            "a OR",
            "「OR」前後都要有條件。",
            "\"OR\" needs a condition on both sides.",
        ),
        (
            "AND a",
            "「AND」前後都要有條件。",
            "\"AND\" needs a condition on both sides.",
        ),
        (
            "title: a",
            "「title:」後面要直接接內容，不要空格。",
            "Put the text right after \"title:\", without a space.",
        ),
        (
            "title:\"\"",
            "引號裡要有內容。",
            "Put some text inside the quotes.",
        ),
        (
            "a NOT",
            "「NOT」後面要有條件。",
            "\"NOT\" needs a condition after it.",
        ),
        (
            "a -",
            "「-」後面要直接接條件，不要空格。",
            "Put the condition right after \"-\", without a space.",
        ),
        (
            "-site:a OR b",
            "「OR」的兩邊不能排除。要排除多個，請用空格分開：-site:a -site:b。",
            "Neither side of \"OR\" can be excluded. Leave out several with spaces: -site:a -site:b.",
        ),
        (
            "-sites:x",
            "看不懂「-sites:x」。可用的欄位是 title、site、content、date、is；要排除這段文字，請加引號。",
            "Cannot read \"-sites:x\". The fields are title, site, content, date and is; to leave out this text, put it in quotes.",
        ),
        (
            "\"a\"b",
            "引號後面要空格。",
            "Put a space after the closing quote.",
        ),
        ("\"a", "引號要成對。", "A quote is not closed."),
        (
            "date:2026-13-01",
            "看不懂「date:2026-13-01」。日期請寫成 date:<2026-12-01。",
            "Cannot read \"date:2026-13-01\". Write dates like date:<2026-12-01.",
        ),
        (
            "is:new",
            "看不懂「is:new」。請寫成 is:unread 或 is:read。",
            "Cannot read \"is:new\". Write is:unread or is:read.",
        ),
    ];
    let (app, alice) = reader();
    let feed = site(&app, alice, "a");
    article(&app, feed, "a b", 10);
    for (q, zh, en) in cases {
        for (lang, message) in [(Lang::ZhHant, zh), (Lang::En, en)] {
            let html = any_page(&app, &search(q), lang).await;
            let alert = html
                .split_once(r#"role="alert">"#)
                .and_then(|(_, rest)| rest.split_once("</p>"))
                .map(|(alert, _)| visible(alert));
            assert_eq!(alert.as_deref(), Some(message), "{q}");
            assert!(row_ids(&html).is_empty(), "{q}");
            assert!(!html.contains("data-pick-page"), "{q}");
            assert!(details_is_open(&html), "{q}");
            if lang == Lang::En {
                ui::assert_no_chinese(&html);
            }
        }
    }
}

#[tokio::test]
async fn an_error_quoting_the_query_is_escaped() {
    let (app, _alice) = reader();
    let html = any_page(&app, &search("-<b>:x"), Lang::ZhHant).await;
    assert!(html.contains(r#"role="alert""#), "{html}");
    assert!(html.contains("「-&lt;b&gt;:x」"), "{html}");
    assert!(!html.contains("<b>:x"), "{html}");
}

#[tokio::test]
async fn the_syntax_help_reads_as_the_table_says() {
    let (app, _alice) = reader();
    let examples = [
        "grafana",
        "title:beta",
        "site:\"Apple Developer\"",
        "content:kubernetes",
        "date:<2026-12-01",
        "date:2026-12-01",
        "is:unread",
        "title:beta date:<2026-12-01",
        "site:grafana -title:beta",
        "site:grafana OR site:forgejo",
        "site:grafana OR site:forgejo is:unread",
    ];
    let zh = [
        "搜尋語法，例如 site:grafana is:unread",
        "標題、網站名稱或內文有 grafana",
        "只搜標題",
        "只搜網站名稱；有空格時加引號",
        "只搜內文",
        "12 月 1 日以前，不含當天；也可以用 <=、>、>=",
        "只有當天",
        "只有未讀；is:read 是只有已讀，不寫就都列出",
        "條件都要符合；中間也可以寫 AND",
        "加上 - 就是排除；也可以寫 NOT title:beta，NOT 要大寫",
        "符合其中一個就好；OR 要大寫",
        "OR 先算：這兩個網站的未讀文章",
    ];
    let en = [
        "Search syntax, for example site:grafana is:unread",
        "Title, site name or text contains grafana",
        "Titles only",
        "Site names only; use quotes around spaces",
        "Text only",
        "Before December 1; <=, > and >= also work",
        "That day only",
        "Unread only; is:read for read only, neither for both",
        "Both must match; AND between them is optional",
        "A leading - leaves out; NOT title:beta also works, in capitals",
        "Either may match; OR in capitals",
        "OR goes first: unread articles from both sites",
    ];
    let chinese_html = page(&app, "/search").await;
    let english_html = english(&app, "/search").await;
    for (html, lines) in [(&chinese_html, zh), (&english_html, en)] {
        let shown = visible(html);
        for line in lines {
            assert!(shown.contains(line), "{line}: {shown}");
        }
        let codes: Vec<String> = html
            .split("<code>")
            .skip(1)
            .filter_map(|rest| rest.split_once("</code>"))
            .map(|(code, _)| unescape(code))
            .collect();
        for example in examples {
            assert!(
                codes.iter().any(|code| code == example),
                "{example}: {codes:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_page_and_row_labels_are_english() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 60);
    set_read(&app, ids[59]);
    let html = english(&app, &search("post")).await;
    for fragment in [
        "<h1>Search</h1>",
        "<title>Search</title>",
        r#"<a href="/search" aria-current="page">Search</a>"#,
        "Search for",
        r#"aria-label="Select this page""#,
        r#"aria-label="Select: post 060""#,
        r#"value="read">Mark as read</button>"#,
        r#"value="unread">Mark as unread</button>"#,
        r#"data-none="None selected""#,
        r#"data-some="Selected: {n}""#,
        ">Select all 60</a>",
        ">Older articles</a>",
        "(read)",
    ] {
        assert!(html.contains(fragment), "{fragment}: {html}");
    }
    let picked = english(&app, "/search?q=post&pick=all").await;
    assert!(picked.contains("All 60 selected"), "{picked}");
    assert!(picked.contains(">Clear selection</a>"), "{picked}");
}

#[tokio::test]
async fn an_untitled_article_and_a_nameless_site_stay_english() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "  ");
    article_with_content(&app, feed, "  ", "<p>needle</p>");
    let html = english(&app, &search("needle")).await;
    assert_eq!(row_ids(&html).len(), 1);
}

#[tokio::test]
async fn the_status_line_reports_what_marking_did() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    let cases = [
        ("3", "read", "已把 3 篇標為已讀。", "Marked as read: 3."),
        ("2", "unread", "已把 2 篇標為未讀。", "Marked as unread: 2."),
        (
            "0",
            "read",
            "這些文章原本就是已讀。",
            "These articles were already read.",
        ),
        (
            "0",
            "unread",
            "這些文章原本就是未讀。",
            "These articles were already unread.",
        ),
        (
            "none",
            "read",
            "請先勾選文章。",
            "Select some articles first.",
        ),
    ];
    for (marked, direction, zh, en) in cases {
        let path = uri(
            "/search",
            &[("q", "alpha"), ("marked", marked), ("as", direction)],
        );
        let chinese = page(&app, &path).await;
        assert!(
            chinese.contains(&format!(r#"<p role="status">{zh}</p>"#)),
            "{marked} {direction}: {chinese}"
        );
        let english = english(&app, &path).await;
        assert!(
            english.contains(&format!(r#"<p role="status">{en}</p>"#)),
            "{marked} {direction}: {english}"
        );
    }
}

#[tokio::test]
async fn the_status_line_reflects_only_a_number_and_a_fixed_word() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for (marked, direction) in [("<u>9</u>", "read"), ("3", "<u>x</u>")] {
        let path = uri(
            "/search",
            &[("q", "alpha"), ("marked", marked), ("as", direction)],
        );
        let html = any_page(&app, &path, Lang::ZhHant).await;
        assert!(!html.contains("<u>"), "{marked} {direction}: {html}");
        assert!(!html.contains(r#"role="status""#), "{marked} {direction}");
    }
}

fn site_search_link(html: &str) -> Option<String> {
    let (before, _) = html.split_once(r#"">搜尋這個網站</a>"#)?;
    let (_, href) = before.rsplit_once(r#"<a href=""#)?;
    Some(unescape(href))
}

fn linked_query(link: &str) -> String {
    let query = link.strip_prefix("/search?").expect("a search link");
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(pairs.len(), 1, "{link}");
    assert_eq!(pairs[0].0, "q", "{link}");
    pairs[0].1.clone()
}

#[tokio::test]
async fn the_site_page_links_a_search_that_finds_that_site() {
    let long = "n".repeat(200);
    let cut = format!("site:\"{}\"", "n".repeat(190));
    let cases = [
        ("Grafana Labs", "site:\"Grafana Labs\""),
        ("A \"Very Long Middle\" B", "site:\"Very Long Middle\""),
        ("Two\u{a0} \u{a0}Words", "site:\"Two Words\""),
        ("R&D <Notes> #1", "site:\"R&D <Notes> #1\""),
        (long.as_str(), cut.as_str()),
    ];
    for (name, expected) in cases {
        let (app, alice) = reader();
        let other = site(&app, alice, "Unrelated");
        article(&app, other, "elsewhere", 20);
        let feed = site(&app, alice, name);
        let id = article(&app, feed, "here", 10);
        let html = page(&app, &format!("/sites/{feed}")).await;
        let link = site_search_link(&html).unwrap_or_else(|| panic!("no link for {name}"));
        assert_eq!(linked_query(&link), expected, "{name}");
        let found = page(&app, &link).await;
        assert_eq!(row_ids(&found), [id], "{name}");
    }
}

#[tokio::test]
async fn a_site_name_of_quotes_only_has_no_search_link() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "\"\" \"");
    let html = page(&app, &format!("/sites/{feed}")).await;
    assert!(!html.contains("搜尋這個網站"), "{html}");
}

#[tokio::test]
async fn the_site_search_link_is_english() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let html = english(&app, &format!("/sites/{feed}")).await;
    assert!(html.contains(">Search this site</a>"), "{html}");
}

#[tokio::test]
async fn every_search_page_state_meets_the_contract_in_both_languages() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let ids = numbered(&app, feed, 60);
    set_read(&app, ids[0]);
    set_read(&app, ids[59]);
    let other = site(&app, alice, "Other");
    article(&app, other, "post other", 70);
    let through = (ids[59] + 1).to_string();
    let confirm = |direction| {
        uri(
            "/search/confirm",
            &[("q", "post"), ("through", &through), ("as", direction)],
        )
    };
    let paths = [
        "/search".to_owned(),
        search("title:"),
        search("zebra"),
        search("post"),
        search("is:read"),
        "/search?q=post&before=12.12".to_owned(),
        "/search?q=post&pick=all".to_owned(),
        "/search?q=post&marked=2&as=read".to_owned(),
        "/search?q=post&marked=0&as=unread".to_owned(),
        "/search?q=post&marked=none".to_owned(),
        confirm("read"),
        confirm("unread"),
    ];
    for path in paths {
        let chinese = any_page(&app, &path, Lang::ZhHant).await;
        assert!(chinese.contains("<h1>"), "{path}: {chinese}");
        assert!(chinese.contains(r#"<html lang="zh-Hant">"#), "{path}");
        let english = english(&app, &path).await;
        assert!(english.contains("<h1>"), "{path}: {english}");
    }
}

#[tokio::test]
async fn published_dates_do_not_depend_on_when_the_search_runs() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let recent = article(&app, feed, "alpha recent", now() - HOUR);
    let ancient = article(&app, feed, "alpha ancient", 10);
    let html = page(&app, &search("alpha")).await;
    assert_eq!(row_ids(&html), [recent, ancient]);
}

#[tokio::test]
async fn the_offset_is_escaped_where_the_page_repeats_it() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    article(&app, feed, "alpha", 10);
    for q in ["", "alpha"] {
        let path = uri("/search", &[("q", q), ("utc_offset", "\"><u>")]);
        let html = page(&app, &path).await;
        assert!(!html.contains("<u>"), "{q:?}: {html}");
        assert!(
            html.contains(r#"value="&quot;&gt;&lt;u&gt;" data-utc-offset>"#),
            "{q:?}: {html}"
        );
    }
}

#[tokio::test]
async fn an_untitled_row_links_the_untitled_label() {
    let (app, alice) = reader();
    let feed = site(&app, alice, "Blog");
    let id = article(&app, feed, "", 10);
    let html = page(&app, &search("body")).await;
    assert!(
        row(&html, id).contains(&format!(r#"<a href="/articles/{id}">（無標題）</a>"#)),
        "{html}"
    );
}

#[tokio::test]
async fn the_excerpt_starts_from_the_earliest_and_longest_match() {
    let filler = |count: usize| "甲".repeat(count);
    let cases = [
        (
            "needle",
            format!("needle{}needle", filler(300)),
            format!("<mark>needle</mark>{}…", filler(110)),
        ),
        (
            "omega alpha",
            format!("alpha{}omega", filler(300)),
            format!("<mark>alpha</mark>{}…", filler(110)),
        ),
        (
            "abc OR abcdef",
            format!("abcdef{}", filler(150)),
            format!("<mark>abcdef</mark>{}…", filler(110)),
        ),
    ];
    for (q, content, expected) in cases {
        let (app, alice) = reader();
        let feed = site(&app, alice, "Blog");
        let id = article_with_content(&app, feed, "title", &format!("<p>{content}</p>"));
        let html = page(&app, &search(q)).await;
        assert_eq!(excerpt_of(row(&html, id)), Some(expected.as_str()), "{q}");
    }
}
