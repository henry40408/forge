use crate::sanitize::{ArticleHtml, sanitize_article};
use ui::Lang;
use url::Url;

const ARTICLE_ID: i64 = 7;
const FETCHED_AT: i64 = 1_700_000_000;

fn base() -> Url {
    Url::parse("https://example.com/post/one").unwrap()
}

struct Shown<'a> {
    html: &'a str,
    base: Option<&'a Url>,
    full_text_at: Option<i64>,
}

fn show(shown: Shown) -> String {
    sanitize_article(&ArticleHtml {
        html: shown.html,
        base: shown.base,
        article_id: ARTICLE_ID,
        full_text_at: shown.full_text_at,
        lang: Lang::ZhHant,
    })
}

fn full(html: &str) -> String {
    show(Shown {
        html,
        base: Some(&base()),
        full_text_at: Some(FETCHED_AT),
    })
}

fn feed(html: &str) -> String {
    show(Shown {
        html,
        base: Some(&base()),
        full_text_at: None,
    })
}

fn image_sources(html: &str) -> Vec<&str> {
    html.split("<img")
        .skip(1)
        .map(|tag| tag.split('>').next().unwrap())
        .map(|tag| {
            let after = tag.split_once(r#" src=""#).map_or("", |(_, after)| after);
            after.split('"').next().unwrap()
        })
        .collect()
}

fn full_source(number: usize) -> String {
    format!("/images/{ARTICLE_ID}/{number}?full={FETCHED_AT}")
}

#[test]
fn full_text_images_carry_the_fetch_time() {
    let html = full(r#"<img src="https://a.example/1.png" alt="one">"#);
    assert_eq!(
        html,
        format!(r#"<img src="{}" alt="one" loading="lazy">"#, full_source(0))
    );
}

#[test]
fn full_text_images_are_numbered_in_order_skipping_unusable_ones() {
    let html = full(
        r#"<img src="https://a.example/1.png"><img src="data:image/png;base64,AAAA" alt="x"><img src="/2.png">"#,
    );
    assert_eq!(image_sources(&html), [full_source(0), full_source(1)]);
    assert!(html.contains("〔圖片：x〕"), "{html}");
}

#[test]
fn feed_content_images_carry_no_query() {
    let html = feed(r#"<img src="https://a.example/1.png">"#);
    assert_eq!(image_sources(&html), ["/images/7/0"]);
}

#[test]
fn an_image_address_imitating_the_proxy_is_proxied_like_any_other() {
    for source in [
        "/images/7/5?full=1",
        "/images/8/0?full=1700000000",
        "https://evil.example/images/7/0?full=1700000000",
        "//evil.example/images/7/0?full=1700000000",
    ] {
        let input = format!(r#"<img src="{source}">"#);
        assert_eq!(image_sources(&full(&input)), [full_source(0)], "{source}");
        assert_eq!(image_sources(&feed(&input)), ["/images/7/0"], "{source}");
    }
}

#[test]
fn an_imitated_proxy_address_without_a_base_is_no_image() {
    let html = show(Shown {
        html: r#"<img src="/images/7/0?full=1700000000" alt="a">"#,
        base: None,
        full_text_at: Some(FETCHED_AT),
    });
    assert_eq!(html, "〔圖片：a〕");
}

#[test]
fn a_link_imitating_the_proxy_stays_on_the_original_site() {
    let html = full(r#"<a href="/images/7/0?full=1700000000">x</a>"#);
    assert!(
        html.contains(r#"href="https://example.com/images/7/0?full=1700000000""#),
        "{html}"
    );
}

#[test]
fn scripts_styles_and_frames_are_removed_from_full_text() {
    let html = full(
        r#"<p>keep</p><script>alert(1)</script><style>p{}</style><iframe src="https://evil.example/"></iframe>"#,
    );
    assert_eq!(html, "<p>keep</p>");
}

#[test]
fn handlers_and_script_links_are_removed_from_full_text() {
    let html = full(
        r#"<p onclick="a()" style="x:y">t</p><img src="https://a.example/1.png" onerror="b()"><a href="javascript:alert(1)">l</a><form action="/subscriptions"><button type="submit">s</button></form>"#,
    );
    for forbidden in [
        "onclick",
        "onerror",
        "style=",
        "javascript:",
        "<form",
        "submit",
    ] {
        assert!(!html.contains(forbidden), "{forbidden}: {html}");
    }
}

#[test]
fn full_text_images_in_footnotes_keep_the_fetch_time() {
    let html = full(
        r##"<p>a<sup id="r"><a href="#n">1</a></sup></p><ol><li id="n"><img src="https://b.example/b.png" alt="b"> <a href="#r">↩</a></li></ol>"##,
    );
    assert!(html.contains("popovertarget"), "{html}");
    assert_eq!(image_sources(&html), [full_source(0), full_source(0)]);
}
