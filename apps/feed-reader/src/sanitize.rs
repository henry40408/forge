use crate::url_input::absolute_http_url;
use ammonia::{Builder, UrlRelative};
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use ui::escape;
use url::Url;

const LINK_REL: &str = "noopener noreferrer nofollow";
const IMG_OPEN: &str = "<img";
const FOCUSABLE_SCROLL_TAGS: [&str; 2] = ["pre", "table"];
const NO_ALT_PLACEHOLDER: &str = "〔圖片無法顯示〕";
const ATTRIBUTE_ENTITIES: [(&str, &str); 5] = [
    ("&amp;", "&"),
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&nbsp;", "\u{a0}"),
];

struct ScannedImage {
    range: Range<usize>,
    src: Option<Url>,
    alt: String,
}

#[derive(Default)]
struct ImgAttributes {
    src: Option<String>,
    alt: String,
}

impl ImgAttributes {
    fn set(&mut self, name: &str, value: String) {
        match name {
            "src" => self.src = Some(value),
            "alt" => self.alt = value,
            _ => {}
        }
    }

    fn finish(self, range: Range<usize>) -> ScannedImage {
        ScannedImage {
            range,
            src: self.src.and_then(|raw| absolute_http_url(&raw, None)),
            alt: self.alt,
        }
    }
}

pub fn sanitize_article(html: &str, base: Option<&Url>, article_id: i64) -> String {
    let cleaned = clean(html, base);
    let rewritten = rewrite_images(&cleaned, article_id);
    restrict_to_proxy(&rewritten, article_id)
}

pub fn clean(html: &str, base: Option<&Url>) -> String {
    let mut builder = base_builder();
    builder.url_relative(UrlRelative::Custom(Box::new(relative_resolver(
        base.cloned(),
    ))));
    builder.clean(html).to_string()
}

pub fn scan_images(cleaned: &str) -> Vec<Url> {
    scan_all(cleaned)
        .into_iter()
        .filter_map(|image| image.src)
        .collect()
}

fn base_builder() -> Builder<'static> {
    let mut builder = Builder::default();
    builder
        .link_rel(Some(LINK_REL))
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .rm_tag_attributes("img", &["align", "height", "width"]);
    for tag in FOCUSABLE_SCROLL_TAGS {
        builder.set_tag_attribute_value(tag, "tabindex", "0");
    }
    builder
}

fn relative_resolver(
    base: Option<Url>,
) -> impl for<'a> Fn(&'a str) -> Option<Cow<'a, str>> + Send + Sync + 'static {
    move |raw| absolute_http_url(raw, base.as_ref()).map(|url| Cow::Owned(String::from(url)))
}

fn restrict_to_proxy(html: &str, article_id: i64) -> String {
    let prefix = format!("/images/{article_id}/");
    let mut builder = base_builder();
    builder
        .url_relative(UrlRelative::PassThrough)
        .add_tag_attributes("img", &["loading"])
        .attribute_filter(move |element, attribute, value| {
            proxy_only(&prefix, element, attribute, value)
        });
    builder.clean(html).to_string()
}

fn proxy_only<'v>(
    prefix: &str,
    element: &str,
    attribute: &str,
    value: &'v str,
) -> Option<Cow<'v, str>> {
    let allowed = match (element, attribute) {
        ("img", "src") => is_proxy_path(value, prefix),
        ("img", "loading") => value == "lazy",
        (_, "href") => Url::parse(value).is_ok(),
        _ => true,
    };
    allowed.then_some(Cow::Borrowed(value))
}

fn is_proxy_path(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

fn rewrite_images(cleaned: &str, article_id: i64) -> String {
    let mut output = String::with_capacity(cleaned.len());
    let mut copied = 0;
    let mut proxied_count = 0;
    for image in scan_all(cleaned) {
        output.push_str(&cleaned[copied..image.range.start]);
        copied = image.range.end;
        if image.src.is_some() {
            output.push_str(&proxied_img(article_id, proxied_count, &image.alt));
            proxied_count += 1;
        } else {
            output.push_str(&placeholder(&image.alt));
        }
    }
    output.push_str(&cleaned[copied..]);
    output
}

fn proxied_img(article_id: i64, number: usize, alt: &str) -> String {
    format!(
        r#"<img src="/images/{article_id}/{number}" alt="{}" loading="lazy">"#,
        escape(alt)
    )
}

fn placeholder(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        return NO_ALT_PLACEHOLDER.to_owned();
    }
    format!("〔圖片：{}〕", escape(alt))
}

fn scan_all(cleaned: &str) -> Vec<ScannedImage> {
    let mut images = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = cleaned[search_from..].find(IMG_OPEN) {
        let start = search_from + offset;
        let parsed = parse_img(cleaned, start);
        search_from = parsed
            .as_ref()
            .map_or(start + IMG_OPEN.len(), |image| image.range.end);
        images.extend(parsed);
    }
    images
}

fn parse_img(text: &str, start: usize) -> Option<ScannedImage> {
    let mut rest = &text[start + IMG_OPEN.len()..];
    if !rest.starts_with(is_tag_boundary) {
        return None;
    }
    let mut attributes = ImgAttributes::default();
    loop {
        rest = rest.trim_start_matches(is_tag_padding);
        if let Some(after_tag) = rest.strip_prefix('>') {
            return Some(attributes.finish(start..text.len() - after_tag.len()));
        }
        let (name, value, after_attribute) = next_attribute(rest)?;
        attributes.set(name, value);
        rest = after_attribute;
    }
}

fn is_tag_boundary(character: char) -> bool {
    character == '>' || is_tag_padding(character)
}

fn is_tag_padding(character: char) -> bool {
    character == '/' || character.is_ascii_whitespace()
}

fn next_attribute(rest: &str) -> Option<(&str, String, &str)> {
    let name_end = rest.find(|c: char| c == '=' || c == '>' || c.is_ascii_whitespace())?;
    let (name, after_name) = rest.split_at(name_end);
    let quoted = after_name.strip_prefix("=\"")?;
    let (raw_value, after_value) = quoted.split_once('"')?;
    Some((name, unescape(raw_value), after_value))
}

fn unescape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(position) = rest.find('&') {
        output.push_str(&rest[..position]);
        rest = &rest[position..];
        let (decoded, length) = decode_entity(rest);
        output.push_str(decoded);
        rest = &rest[length..];
    }
    output.push_str(rest);
    output
}

fn decode_entity(text: &str) -> (&'static str, usize) {
    ATTRIBUTE_ENTITIES
        .iter()
        .find(|(entity, _)| text.starts_with(entity))
        .map_or(("&", 1), |(entity, decoded)| (*decoded, entity.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARTICLE_ID: i64 = 7;
    const REL: &str = r#"rel="noopener noreferrer nofollow""#;

    fn base() -> Url {
        Url::parse("https://example.com/feed/").unwrap()
    }

    fn article(html: &str) -> String {
        sanitize_article(html, Some(&base()), ARTICLE_ID)
    }

    fn img_tags(html: &str) -> Vec<&str> {
        html.split("<img")
            .skip(1)
            .map(|part| part.split('>').next().unwrap_or(part))
            .collect()
    }

    fn assert_only_proxy_images(html: &str) {
        for tag in img_tags(html) {
            let proxied = tag.starts_with(&format!(r#" src="/images/{ARTICLE_ID}/"#));
            assert!(proxied, "unexpected img in {html}");
            assert!(!tag.contains("http"), "external url in {html}");
        }
    }

    #[test]
    fn removes_script_style_iframe_and_object() {
        let html = article(
            r#"<p>keep</p><script>alert(1)</script><style>p{color:red}</style><iframe src="https://evil.example/"></iframe><object data="https://evil.example/x"></object>"#,
        );
        assert_eq!(html, "<p>keep</p>");
    }

    #[test]
    fn removes_event_handler_style_class_and_id_attributes() {
        let html = article(
            r#"<p onclick="a()" style="color:red" class="x" id="y">t</p><a href="https://example.com/" onmouseover="b()">l</a>"#,
        );
        assert_eq!(
            html,
            format!(r#"<p>t</p><a href="https://example.com/" {REL}>l</a>"#)
        );
    }

    #[test]
    fn removes_dangerous_href_schemes() {
        let hrefs = [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            " javascript:alert(1)",
            "java\tscript:alert(1)",
            "jav&#x61;script:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
        ];
        for href in hrefs {
            let html = article(&format!(r#"<a href="{href}">x</a>"#));
            assert_eq!(html, format!("<a {REL}>x</a>"), "{href}");
        }
    }

    #[test]
    fn pre_and_table_become_keyboard_focusable() {
        let html = article("<pre>code</pre><table><tr><td>x</td></tr></table>");
        assert_eq!(
            html,
            concat!(
                r#"<pre tabindex="0">code</pre>"#,
                r#"<table tabindex="0"><tbody><tr><td>x</td></tr></tbody></table>"#,
            )
        );
    }

    #[test]
    fn feed_tabindex_on_pre_and_table_is_overwritten() {
        let html =
            article(r#"<pre tabindex="-1">a</pre><table tabindex="5"><tr><td>b</td></tr></table>"#);
        assert_eq!(html.matches(r#"tabindex="0""#).count(), 2);
        assert!(!html.contains(r#"tabindex="-1""#));
        assert!(!html.contains(r#"tabindex="5""#));
    }

    #[test]
    fn feed_tabindex_on_other_elements_is_removed() {
        let html = article(
            r#"<p tabindex="0">a</p><div tabindex="-1">b</div><a href="https://example.com/" tabindex="0">c</a><span tabindex="3">d</span>"#,
        );
        assert!(!html.contains("tabindex"), "{html}");
    }

    #[test]
    fn nested_pre_inside_table_cell_is_focusable_too() {
        let html = article("<table><tr><td><pre>x</pre></td></tr></table>");
        assert_eq!(html.matches(r#"tabindex="0""#).count(), 2);
    }

    #[test]
    fn tabindex_does_not_change_image_numbering() {
        let input = r#"<pre><img src="https://a.example/a.png"></pre><table><tr><td><img src="https://b.example/b.png"></td></tr></table>"#;
        let sources = scan_images(&clean(input, None));
        assert_eq!(sources.len(), 2);
        let html = sanitize_article(input, None, ARTICLE_ID);
        assert!(html.contains("/images/7/0"));
        assert!(html.contains("/images/7/1"));
        assert_only_proxy_images(&html);
    }

    #[test]
    fn links_get_rel_and_lose_target() {
        let html = article(r#"<a href="https://example.com/" target="_blank" rel="me">x</a>"#);
        assert_eq!(
            html,
            format!(r#"<a href="https://example.com/" {REL}>x</a>"#)
        );
    }

    #[test]
    fn mailto_links_are_kept() {
        let html = article(r#"<a href="mailto:a@example.com">x</a>"#);
        assert_eq!(
            html,
            format!(r#"<a href="mailto:a@example.com" {REL}>x</a>"#)
        );
    }

    #[test]
    fn relative_links_resolve_against_base() {
        let html = article(
            r#"<a href="/post/1">a</a><a href="post/2">b</a><a href="//cdn.example.org/x">c</a>"#,
        );
        assert!(html.contains(r#"href="https://example.com/post/1""#));
        assert!(html.contains(r#"href="https://example.com/feed/post/2""#));
        assert!(html.contains(r#"href="https://cdn.example.org/x""#));
    }

    #[test]
    fn relative_links_are_removed_without_base() {
        let html = sanitize_article(
            r#"<a href="/post/1">a</a><a href="https://example.com/">b</a>"#,
            None,
            ARTICLE_ID,
        );
        assert_eq!(
            html,
            format!(r#"<a {REL}>a</a><a href="https://example.com/" {REL}>b</a>"#)
        );
    }

    #[test]
    fn images_are_rewritten_with_stable_numbers() {
        let html = article(
            r#"<img src="https://a.example/1.png" alt="one"><p>x</p><img src="/rel.png" alt="two"><img src="https://b.example/3.png">"#,
        );
        assert_eq!(
            html,
            concat!(
                r#"<img src="/images/7/0" alt="one" loading="lazy"><p>x</p>"#,
                r#"<img src="/images/7/1" alt="two" loading="lazy">"#,
                r#"<img src="/images/7/2" alt="" loading="lazy">"#,
            )
        );
    }

    #[test]
    fn image_attributes_other_than_src_and_alt_are_removed() {
        let html = article(
            r#"<img src="https://a.example/1.png" srcset="https://b.example/2.png 2x" width="9" height="9" onerror="x()" alt="a">"#,
        );
        assert_eq!(html, r#"<img src="/images/7/0" alt="a" loading="lazy">"#);
    }

    #[test]
    fn relative_image_src_resolves_against_base() {
        let cleaned = clean(r#"<img src="/a.png">"#, Some(&base()));
        let images = scan_images(&cleaned);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].as_str(), "https://example.com/a.png");
    }

    #[test]
    fn scan_images_numbers_only_http_images() {
        let input = r#"<img src="https://a.example/a.png"><img src="mailto:x@example.com"><img alt="none"><img src="https://b.example/b.png" alt="b">"#;
        let sources: Vec<String> = scan_images(&clean(input, None))
            .into_iter()
            .map(|src| src.to_string())
            .collect();
        assert_eq!(
            sources,
            ["https://a.example/a.png", "https://b.example/b.png"]
        );
        let html = sanitize_article(input, None, 3);
        assert!(html.contains("/images/3/0"));
        assert!(html.contains("/images/3/1"));
        assert!(!html.contains("/images/3/2"));
    }

    #[test]
    fn scan_images_ranges_cover_whole_tags() {
        let cleaned = clean(
            r#"<p>a</p><img src="https://a.example/a.png" alt="x"><p>b</p>"#,
            None,
        );
        let images = scan_all(&cleaned);
        assert_eq!(images.len(), 1);
        let tag = &cleaned[images[0].range.clone()];
        assert!(tag.starts_with("<img ") && tag.ends_with('>'));
        assert_eq!(images[0].alt, "x");
    }

    #[test]
    fn scan_and_rewrite_agree_on_numbering() {
        let input = r#"<img src="mailto:a@example.com"><img src="https://a.example/a.png"><img src="data:image/png;base64,AAAA"><img src="https://b.example/b.png"><img>"#;
        let proxied = scan_images(&clean(input, None)).len();
        let html = sanitize_article(input, None, ARTICLE_ID);
        assert_eq!(img_tags(&html).len(), proxied);
        assert_eq!(html.matches("〔圖片無法顯示〕").count(), 3);
        assert_only_proxy_images(&html);
    }

    #[test]
    fn scan_images_is_deterministic() {
        let input = r#"<p><img src="https://a.example/a.png" alt="a"></p><img src="https://b.example/b.png">"#;
        let first = clean(input, Some(&base()));
        let second = clean(input, Some(&base()));
        assert_eq!(first, second);
        let sources = |cleaned: &str| -> Vec<String> {
            scan_images(cleaned)
                .into_iter()
                .map(|src| src.to_string())
                .collect()
        };
        assert_eq!(sources(&first), sources(&second));
    }

    #[test]
    fn non_http_images_become_placeholder_text_with_alt() {
        for src in [
            "mailto:a@example.com",
            "data:image/png;base64,AAAA",
            "javascript:alert(1)",
        ] {
            let html = article(&format!(r#"<p><img src="{src}" alt="logo"></p>"#));
            assert_eq!(html, "<p>〔圖片：logo〕</p>", "{src}");
        }
    }

    #[test]
    fn non_http_images_without_alt_become_unavailable_text() {
        for tag in [
            r#"<img src="mailto:a@example.com">"#,
            r#"<img src="mailto:a@example.com" alt="">"#,
            r#"<img src="mailto:a@example.com" alt="  ">"#,
            r#"<img src="data:image/png;base64,AAAA">"#,
            "<img>",
        ] {
            let html = article(&format!("<p>{tag}</p>"));
            assert_eq!(html, "<p>〔圖片無法顯示〕</p>", "{tag}");
        }
    }

    #[test]
    fn relative_image_without_base_becomes_placeholder() {
        let html = sanitize_article(r#"<img src="/a.png" alt="a">"#, None, ARTICLE_ID);
        assert_eq!(html, "〔圖片：a〕");
    }

    #[test]
    fn placeholder_alt_is_escaped() {
        let html = article(
            r#"<p><img src="mailto:a@example.com" alt="&lt;b&gt;&amp;&quot;x&quot;'"></p>"#,
        );
        assert_eq!(html, r#"<p>〔圖片：&lt;b&gt;&amp;"x"'〕</p>"#);
    }

    #[test]
    fn placeholder_alt_with_script_stays_text() {
        let html = article(
            r#"<img src="mailto:a@example.com" alt="&lt;script&gt;alert(1)&lt;/script&gt;">"#,
        );
        assert!(!html.contains("<script"));
        assert!(!html.contains("<img"));
        assert_eq!(html, "〔圖片：&lt;script&gt;alert(1)&lt;/script&gt;〕");
    }

    #[test]
    fn proxied_alt_with_script_stays_one_img() {
        let html = article(
            r#"<img src="https://a.example/a.png" alt="&lt;script&gt;alert(1)&lt;/script&gt; &gt; &quot; &amp;">"#,
        );
        assert_eq!(img_tags(&html).len(), 1);
        assert!(!html.contains("<script"));
        assert_only_proxy_images(&html);
    }

    #[test]
    fn clean_serializes_alt_with_escaped_markup() {
        let alt = r#"<script>alert(1)</script> > " & '"#;
        let input = format!(
            r#"<img src="https://a.example/a.png" alt="{}">"#,
            escape(alt)
        );
        let cleaned = clean(&input, None);
        let after_alt = &cleaned[cleaned.find(r#"alt=""#).unwrap() + 5..];
        let value = &after_alt[..after_alt.find('"').unwrap()];
        assert_eq!(
            value,
            "&lt;script&gt;alert(1)&lt;/script&gt; &gt; &quot; &amp; '"
        );
        assert_eq!(cleaned.matches(IMG_OPEN).count(), 1);
        assert!(!cleaned.contains("<script"));
        let images = scan_all(&cleaned);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].alt, alt);
        assert_eq!(images[0].range, 0..cleaned.len());
    }

    #[test]
    fn img_markup_in_text_or_attributes_is_not_an_image() {
        let input = r#"<p>&lt;img src="https://evil.example/x.png"&gt;</p><span title="&lt;img src='https://evil.example/y.png'&gt;">z</span>"#;
        let cleaned = clean(input, None);
        assert!(scan_images(&cleaned).is_empty());
        assert!(!cleaned.contains("<img"));
        let html = article(input);
        assert!(!html.contains("<img"));
    }

    #[test]
    fn output_never_contains_external_image_sources() {
        let input = concat!(
            r#"<img src="https://a.example/a.png" alt="a">"#,
            r#"<IMG SRC="http://b.example/b.png">"#,
            r#"<img src="//c.example/c.png">"#,
            r#"<img src="relative/d.png">"#,
            r#"<img srcset="https://e.example/e.png 1x">"#,
            r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">"#,
            r#"<img src="javascript:alert(1)">"#,
            r#"<img src=https://f.example/f.png onerror=alert(1)>"#,
            r#"<picture><source srcset="https://g.example/g.png"><img src="https://h.example/h.png"></picture>"#,
            r#"<a href="https://i.example/"><img src="https://i.example/i.png"></a>"#,
        );
        for html in [article(input), sanitize_article(input, None, ARTICLE_ID)] {
            assert_only_proxy_images(&html);
            assert!(!html.contains("srcset"));
        }
    }

    #[test]
    fn mutation_xss_payloads_do_not_produce_unproxied_images() {
        let payloads = [
            r#"<svg><style><img src=x onerror=alert(1)></style></svg>"#,
            r#"<math><mtext><table><mglyph><style><!--</style><img title="--&gt;&lt;/mglyph&gt;&lt;img&Tab;src=1&Tab;onerror=alert(1)&gt;">"#,
            r#"<noscript><p title="</noscript><img src=x onerror=alert(1)>">"#,
            r#"<form><math><mtext></form><form><mglyph><style></math><img src onerror=alert(1)>"#,
        ];
        for payload in payloads {
            let html = article(payload);
            assert_only_proxy_images(&html);
            assert!(!html.contains("<script"));
            assert!(!html.contains("<svg"));
            assert!(!html.contains("<style"));
        }
    }

    #[test]
    fn restrict_to_proxy_removes_foreign_sources_and_relative_links() {
        let html = restrict_to_proxy(
            concat!(
                r#"<img src="https://evil.example/x.png" alt="a">"#,
                r#"<img src="/images/7/abc" alt="b">"#,
                r#"<img src="/images/8/0" alt="c">"#,
                r#"<img src="/images/7/" alt="d">"#,
                r#"<img src="/images/7/3" alt="e" loading="eager">"#,
                r#"<a href="relative/path">f</a>"#,
                r#"<a href="https://example.com/">g</a>"#,
            ),
            ARTICLE_ID,
        );
        assert_eq!(
            html,
            format!(
                concat!(
                    r#"<img alt="a"><img alt="b"><img alt="c"><img alt="d">"#,
                    r#"<img src="/images/7/3" alt="e">"#,
                    r#"<a {rel}>f</a><a href="https://example.com/" {rel}>g</a>"#,
                ),
                rel = REL
            )
        );
    }
}
