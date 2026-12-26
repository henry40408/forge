use crate::{
    CLASSES, Lang, PAGE_CSP, Page, assert_contract, assert_no_chinese, bare_page, mark, page,
    pick_rows_href, router,
};
use axum::body::{Body, to_bytes};
use axum::handler::Handler;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::routing::any_service;

fn terms(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn assert_marks(cases: &[(&str, &[&str], &str)]) {
    for (text, wanted, expected) in cases {
        assert_eq!(mark(text, &terms(wanted)), *expected, "{text:?} {wanted:?}");
    }
}

#[test]
fn text_without_a_match_is_only_escaped() {
    assert_marks(&[
        ("plain", &[], "plain"),
        (
            "<a href=\"x\">&'",
            &[],
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;",
        ),
        ("<b>", &["zzz"], "&lt;b&gt;"),
        ("ab", &["abc"], "ab"),
        ("", &["a"], ""),
    ]);
}

#[test]
fn every_match_is_marked_and_keeps_its_case() {
    assert_marks(&[
        ("Grafana", &["grafana"], "<mark>Grafana</mark>"),
        (
            "GRAFANA and grafana",
            &["grafana"],
            "<mark>GRAFANA</mark> and <mark>grafana</mark>",
        ),
        ("aaaa", &["aa"], "<mark>aa</mark><mark>aa</mark>"),
        ("aaa", &["aa"], "<mark>aa</mark>a"),
        (
            "rust and go",
            &["go", "rust"],
            "<mark>rust</mark> and <mark>go</mark>",
        ),
    ]);
}

#[test]
fn the_longest_match_wins_where_matches_start_together() {
    assert_marks(&[
        ("grafana", &["graf", "grafana"], "<mark>grafana</mark>"),
        ("grafana", &["grafana", "graf"], "<mark>grafana</mark>"),
        ("abcd", &["bc", "cd"], "a<mark>bc</mark>d"),
        ("abcd", &["ab", "bcd"], "<mark>ab</mark>cd"),
        ("abab", &["a", "aba"], "<mark>aba</mark>b"),
    ]);
}

#[test]
fn matching_is_on_the_text_and_not_on_its_escaped_form() {
    assert_marks(&[
        ("a&b", &["a&b"], "<mark>a&amp;b</mark>"),
        ("a&amp", &["amp"], "a&amp;<mark>amp</mark>"),
        ("a<b", &["lt"], "a&lt;b"),
        ("say \"hi\"", &["\"hi\""], "say <mark>&quot;hi&quot;</mark>"),
        ("<script>", &["script"], "&lt;<mark>script</mark>&gt;"),
    ]);
}

#[test]
fn characters_are_never_cut_and_only_ascii_ignores_case() {
    assert_marks(&[
        ("中文標題中", &["標題"], "中文<mark>標題</mark>中"),
        ("a😀b", &["😀"], "a<mark>😀</mark>b"),
        ("é中x", &["x"], "é中<mark>x</mark>"),
        ("ÄBC", &["bc"], "Ä<mark>BC</mark>"),
        ("É é", &["é"], "É <mark>é</mark>"),
        ("İstanbul", &["stan"], "İ<mark>stan</mark>bul"),
    ]);
}

fn script_tag() -> String {
    format!("<script src=\"{}\" defer></script>", pick_rows_href())
}

#[test]
fn the_pick_script_href_carries_a_content_version() {
    let href = pick_rows_href();
    let version = href
        .strip_prefix("/ui/pick-rows.js?v=")
        .unwrap_or_else(|| panic!("{href}"));
    assert_eq!(version.len(), 16, "{href}");
    assert!(version.chars().all(|c| c.is_ascii_hexdigit()), "{href}");
}

async fn fetch(uri: &str) -> Response {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    any_service(router::<()>()).call(request, ()).await
}

#[tokio::test]
async fn the_pick_script_is_served_as_a_versioned_script_file() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/pick-rows.js");
    let unversioned = "/ui/pick-rows.js".to_owned();
    let stale = "/ui/pick-rows.js?v=0".to_owned();
    for (uri, cache) in [
        (pick_rows_href(), "public, max-age=31536000, immutable"),
        (unversioned, "no-cache"),
        (stale, "no-cache"),
    ] {
        let response = fetch(&uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8",
            "{uri}"
        );
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(response.headers()[CACHE_CONTROL], cache, "{uri}");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body, std::fs::read(file).unwrap(), "{uri}");
    }
}

#[test]
fn the_pick_script_has_no_language_of_its_own() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/static/pick-rows.js");
    let script = std::fs::read_to_string(file).unwrap();
    assert!(!script.trim().is_empty());
    assert_no_chinese(&script);
}

#[test]
fn the_page_shell_loads_the_pick_script_and_the_bare_shell_does_not() {
    let shell = Page {
        lang: Lang::En,
        title: "Search",
        header: "",
        body: "",
        footer: "",
    };
    let full = page(&shell).0;
    assert!(full.contains(&script_tag()), "{full}");
    assert_contract(&full);
    assert!(!bare_page(Lang::En, "Search", "").0.contains("pick-rows"));
    assert!(PAGE_CSP.contains("script-src 'self';"));
    assert!(PAGE_CSP.contains("connect-src 'self';"));
}

#[test]
fn the_contract_accepts_the_pick_script_only_at_its_current_version() {
    assert_contract(&script_tag());
    for src in ["/ui/pick-rows.js", "/ui/pick-rows.js?v=0"] {
        let html = format!("<script src=\"{src}\" defer></script>");
        let result = std::panic::catch_unwind(|| assert_contract(&html));
        assert!(result.is_err(), "{src}");
    }
}

#[test]
fn the_contract_accepts_the_search_markup() {
    for class in ["picks", "bar"] {
        assert!(CLASSES.contains(&class), "{class}");
    }
    assert_contract(
        r#"<details open><summary>Syntax</summary></details><form method="post" action="/search/mark"><div class="bar"><input type="checkbox" data-pick-page aria-label="Select this page" hidden><div class="group"><button type="submit" name="as" value="read">Read</button></div><span class="meta" data-pick-count data-none="None" data-some="{n}" aria-live="polite" hidden></span></div><ul class="picks"><li class="muted"><input type="checkbox" name="id-1" aria-label="Select: a" checked disabled><a href="/articles/1"><mark>a</mark></a></li></ul></form>"#,
    );
}
