use crate::annotations::{self, Annotated, note_id};
use crate::footnotes::attach_popovers_to_clean;
use crate::url_input::absolute_http_url;
use ammonia::{Builder, UrlRelative};
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use ui::{Lang, Text, escape};
use url::Url;

const LINK_REL: &str = "noopener noreferrer nofollow";
const IMG_OPEN: &str = "<img";
const FOCUSABLE_SCROLL_TAGS: [&str; 2] = ["pre", "table"];
const NO_ALT_PLACEHOLDER: Text = Text {
    en: "[Image unavailable]",
    zh: "〔圖片無法顯示〕",
};
const NOTES_HEADING: Text = Text {
    en: "Notes",
    zh: "註解",
};
const SPOKEN_LABEL_CLASS: &str = "visually-hidden";
const ATTRIBUTE_ENTITIES: [(&str, &str); 5] = [
    ("&amp;", "&"),
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&nbsp;", "\u{a0}"),
];

pub struct ArticleHtml<'a> {
    pub html: &'a str,
    pub base: Option<&'a Url>,
    pub article_id: i64,
    pub full_text_at: Option<i64>,
    pub lang: Lang,
}

struct ProxyScope {
    image_prefix: String,
    image_suffix: String,
    note_prefix: String,
}

impl ProxyScope {
    fn new(article_id: i64, full_text_at: Option<i64>) -> Self {
        ProxyScope {
            image_prefix: format!("/images/{article_id}/"),
            image_suffix: full_text_at.map_or_else(String::new, |at| format!("?full={at}")),
            note_prefix: format!("note-{article_id}-"),
        }
    }

    fn allows(&self, element: &str, attribute: &str, value: &str) -> bool {
        match (element, attribute) {
            ("img", "src") => self.is_image_src(value),
            ("img", "loading") => value == "lazy",
            ("button", "type") => value == "button",
            ("button", "popovertarget") | ("div", "id") => ends_in_number(value, &self.note_prefix),
            ("div", "popover") => value.is_empty(),
            ("span", "class") => value == SPOKEN_LABEL_CLASS,
            (_, "href") => Url::parse(value).is_ok(),
            _ => true,
        }
    }

    fn image_src(&self, number: usize) -> String {
        format!("{}{number}{}", self.image_prefix, self.image_suffix)
    }

    fn is_image_src(&self, value: &str) -> bool {
        value
            .strip_suffix(&self.image_suffix)
            .is_some_and(|path| ends_in_number(path, &self.image_prefix))
    }
}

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

pub fn sanitize_article(article: &ArticleHtml) -> String {
    let scope = ProxyScope::new(article.article_id, article.full_text_at);
    let cleaned = clean(article.html, article.base, article.lang);
    let rewritten = rewrite_images(&cleaned, &scope, article.lang);
    let footnoted =
        attach_popovers_to_clean(&rewritten, article.base, article.article_id, article.lang);
    restrict_to_proxy(&footnoted, scope)
}

pub fn clean(html: &str, base: Option<&Url>, lang: Lang) -> String {
    let mut builder = base_builder();
    builder
        .add_generic_attributes(&["id"])
        .url_relative(UrlRelative::Custom(Box::new(relative_resolver(
            base.cloned(),
        ))));
    match annotations::extract(html, base) {
        Some(annotated) => clean_with_notes(&builder, &annotated, lang),
        None => builder.clean(html).to_string(),
    }
}

fn clean_with_notes(builder: &Builder, annotated: &Annotated, lang: Lang) -> String {
    let body = builder.clean(&annotated.body);
    let items: String = annotated
        .notes
        .iter()
        .zip(1..)
        .map(|(note, number)| {
            let id = note_id(number);
            format!(r#"<li id="{id}">{}</li>"#, builder.clean(note))
        })
        .collect();
    let heading = NOTES_HEADING.get(lang);
    format!("{body}<h2>{heading}</h2><ol>{items}</ol>")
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

fn restrict_to_proxy(html: &str, scope: ProxyScope) -> String {
    let mut builder = base_builder();
    builder
        .url_relative(UrlRelative::PassThrough)
        .add_tags(&["button"])
        .set_tag_attribute_value("a", "target", "_blank")
        .add_tag_attributes("img", &["loading"])
        .add_tag_attributes("button", &["type", "popovertarget"])
        .add_tag_attributes("div", &["id", "popover"])
        .add_tag_attributes("span", &["class"])
        .attribute_filter(move |element, attribute, value| {
            scope
                .allows(element, attribute, value)
                .then_some(Cow::Borrowed(value))
        });
    builder.clean(html).to_string()
}

fn ends_in_number(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

fn rewrite_images(cleaned: &str, scope: &ProxyScope, lang: Lang) -> String {
    let mut output = String::with_capacity(cleaned.len());
    let mut copied = 0;
    let mut proxied_count = 0;
    for image in scan_all(cleaned) {
        output.push_str(&cleaned[copied..image.range.start]);
        copied = image.range.end;
        if image.src.is_some() {
            output.push_str(&proxied_img(&scope.image_src(proxied_count), &image.alt));
            proxied_count += 1;
        } else {
            output.push_str(&placeholder(&image.alt, lang));
        }
    }
    output.push_str(&cleaned[copied..]);
    output
}

fn proxied_img(src: &str, alt: &str) -> String {
    format!(r#"<img src="{src}" alt="{}" loading="lazy">"#, escape(alt))
}

fn placeholder(alt: &str, lang: Lang) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        return NO_ALT_PLACEHOLDER.get(lang).to_owned();
    }
    match lang {
        Lang::En => format!("[Image: {}]", escape(alt)),
        Lang::ZhHant => format!("〔圖片：{}〕", escape(alt)),
    }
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
    use ui::Lang;

    const ARTICLE_ID: i64 = 7;
    const LINK_ATTRIBUTES: &str = r#"target="_blank" rel="noopener noreferrer nofollow""#;

    fn sanitized(html: &str, base: Option<&Url>, article_id: i64, lang: Lang) -> String {
        sanitize_article(&ArticleHtml {
            html,
            base,
            article_id,
            full_text_at: None,
            lang,
        })
    }

    fn base() -> Url {
        Url::parse("https://example.com/feed/").unwrap()
    }

    fn article(html: &str) -> String {
        sanitized(html, Some(&base()), ARTICLE_ID, Lang::ZhHant)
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
            format!(r#"<p>t</p><a href="https://example.com/" {LINK_ATTRIBUTES}>l</a>"#)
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
            assert_eq!(html, format!("<a {LINK_ATTRIBUTES}>x</a>"), "{href}");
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
        let sources = scan_images(&clean(input, None, Lang::ZhHant));
        assert_eq!(sources.len(), 2);
        let html = sanitized(input, None, ARTICLE_ID, Lang::ZhHant);
        assert!(html.contains("/images/7/0"));
        assert!(html.contains("/images/7/1"));
        assert_only_proxy_images(&html);
    }

    #[test]
    fn links_open_in_a_new_tab_with_our_rel() {
        let html = article(r#"<a href="https://example.com/" target="_top" rel="me">x</a>"#);
        assert_eq!(
            html,
            format!(r#"<a href="https://example.com/" {LINK_ATTRIBUTES}>x</a>"#)
        );
    }

    #[test]
    fn mailto_links_are_kept() {
        let html = article(r#"<a href="mailto:a@example.com">x</a>"#);
        assert_eq!(
            html,
            format!(r#"<a href="mailto:a@example.com" {LINK_ATTRIBUTES}>x</a>"#)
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
        let html = sanitized(
            r#"<a href="/post/1">a</a><a href="https://example.com/">b</a>"#,
            None,
            ARTICLE_ID,
            Lang::ZhHant,
        );
        assert_eq!(
            html,
            format!(
                r#"<a {LINK_ATTRIBUTES}>a</a><a href="https://example.com/" {LINK_ATTRIBUTES}>b</a>"#
            )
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
        let cleaned = clean(r#"<img src="/a.png">"#, Some(&base()), Lang::ZhHant);
        let images = scan_images(&cleaned);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].as_str(), "https://example.com/a.png");
    }

    #[test]
    fn scan_images_numbers_only_http_images() {
        let input = r#"<img src="https://a.example/a.png"><img src="mailto:x@example.com"><img alt="none"><img src="https://b.example/b.png" alt="b">"#;
        let sources: Vec<String> = scan_images(&clean(input, None, Lang::ZhHant))
            .into_iter()
            .map(|src| src.to_string())
            .collect();
        assert_eq!(
            sources,
            ["https://a.example/a.png", "https://b.example/b.png"]
        );
        let html = sanitized(input, None, 3, Lang::ZhHant);
        assert!(html.contains("/images/3/0"));
        assert!(html.contains("/images/3/1"));
        assert!(!html.contains("/images/3/2"));
    }

    #[test]
    fn scan_images_ranges_cover_whole_tags() {
        let cleaned = clean(
            r#"<p>a</p><img src="https://a.example/a.png" alt="x"><p>b</p>"#,
            None,
            Lang::ZhHant,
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
        let proxied = scan_images(&clean(input, None, Lang::ZhHant)).len();
        let html = sanitized(input, None, ARTICLE_ID, Lang::ZhHant);
        assert_eq!(img_tags(&html).len(), proxied);
        assert_eq!(html.matches("〔圖片無法顯示〕").count(), 3);
        assert_only_proxy_images(&html);
    }

    #[test]
    fn scan_images_is_deterministic() {
        let input = r#"<p><img src="https://a.example/a.png" alt="a"></p><img src="https://b.example/b.png">"#;
        let first = clean(input, Some(&base()), Lang::ZhHant);
        let second = clean(input, Some(&base()), Lang::ZhHant);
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
        let html = sanitized(
            r#"<img src="/a.png" alt="a">"#,
            None,
            ARTICLE_ID,
            Lang::ZhHant,
        );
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
        let cleaned = clean(&input, None, Lang::ZhHant);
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
        let cleaned = clean(input, None, Lang::ZhHant);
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
        for html in [
            article(input),
            sanitized(input, None, ARTICLE_ID, Lang::ZhHant),
        ] {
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
            ProxyScope::new(ARTICLE_ID, None),
        );
        assert_eq!(
            html,
            format!(
                concat!(
                    r#"<img alt="a"><img alt="b"><img alt="c"><img alt="d">"#,
                    r#"<img src="/images/7/3" alt="e">"#,
                    r#"<a rel="noopener noreferrer nofollow" target="_blank">f</a><a href="https://example.com/" {link}>g</a>"#,
                ),
                link = LINK_ATTRIBUTES
            )
        );
    }

    fn kept_image(scope: ProxyScope, src: &str) -> bool {
        restrict_to_proxy(&format!(r#"<img src="{src}">"#), scope).contains(src)
    }

    #[test]
    fn a_full_text_scope_keeps_only_images_with_its_fetch_time() {
        let scope = || ProxyScope::new(ARTICLE_ID, Some(100));
        assert!(kept_image(scope(), "/images/7/0?full=100"));
        assert!(!kept_image(scope(), "/images/7/0"));
    }

    #[test]
    fn a_feed_scope_keeps_no_image_with_a_query() {
        let scope = || ProxyScope::new(ARTICLE_ID, None);
        assert!(kept_image(scope(), "/images/7/0"));
        assert!(!kept_image(scope(), "/images/7/0?full=100"));
    }

    const FOOTNOTED: &str = r##"<p>Claim<sup id="r1"><a href="#n1">1</a></sup>.</p><ol><li id="n1"><p>Source. <a href="#r1">↩</a></p></li></ol>"##;

    fn note_pair(article_id: i64) -> String {
        format!(
            r#"<button type="button" popovertarget="note-{article_id}-1">x</button><div popover="" id="note-{article_id}-1">y</div>"#
        )
    }

    #[test]
    fn clean_keeps_ids_for_the_footnote_pass_and_the_article_drops_them() {
        let input = r#"<p id="x">t</p>"#;
        assert_eq!(clean(input, None, Lang::ZhHant), input);
        assert_eq!(article(input), "<p>t</p>");
    }

    #[test]
    fn a_footnote_becomes_a_button_and_a_popover_of_the_article() {
        let html = article(FOOTNOTED);
        let link = format!(r#"<a href="https://example.com/feed/#r1" {LINK_ATTRIBUTES}>↩</a>"#);
        assert_eq!(
            html,
            format!(
                concat!(
                    r#"<p>Claim<sup><button type="button" popovertarget="note-7-1">"#,
                    r#"<span class="visually-hidden">註腳 </span>1</button></sup>.</p>"#,
                    r#"<ol><li><p>Source. {link}</p></li></ol>"#,
                    r#"<div popover="" id="note-7-1"><p>Source.</p></div>"#,
                ),
                link = link
            )
        );
    }

    #[test]
    fn feed_markup_cannot_produce_buttons_popovers_or_their_attributes() {
        let html = article(concat!(
            r#"<button type="button" popovertarget="note-7-1">b</button>"#,
            r#"<div popover id="note-7-1">d</div>"#,
            r#"<div popover="manual" popovertarget="note-7-1">m</div>"#,
            r#"<span commandfor="note-7-1" command="show-popover" anchor="a" class="visually-hidden" id="note-7-2">s</span>"#,
            r#"<a href="https://example.com/" popovertarget="note-7-1" id="note-7-3">l</a>"#,
        ));
        assert_eq!(
            html,
            format!(
                r#"b<div>d</div><div>m</div><span>s</span><a href="https://example.com/" {LINK_ATTRIBUTES}>l</a>"#
            )
        );
    }

    #[test]
    fn a_feed_id_cannot_collide_with_a_generated_popover_id() {
        let html = article(&format!(
            r#"<div id="note-7-1">fake</div><p id="note-7-2">fake</p>{FOOTNOTED}"#
        ));
        assert_eq!(html.matches(r#"id="note-7-1""#).count(), 1);
        assert!(html.contains(r#"<div popover="" id="note-7-1">"#));
        assert!(!html.contains("note-7-2"));
        assert!(!html.contains(r#"id="n1""#));
        assert!(!html.contains(r#"id="r1""#));
    }

    #[test]
    fn a_generated_pair_survives_for_its_own_article_id() {
        assert_eq!(
            restrict_to_proxy(&note_pair(7), ProxyScope::new(7, None)),
            note_pair(7)
        );
    }

    #[test]
    fn a_generated_pair_of_another_article_loses_its_attributes() {
        assert_eq!(
            restrict_to_proxy(&note_pair(8), ProxyScope::new(7, None)),
            r#"<button type="button">x</button><div popover="">y</div>"#
        );
    }

    #[test]
    fn restrict_to_proxy_checks_every_popover_attribute_value() {
        let cases = [
            (r#"<div id="note-7-">x</div>"#, "<div>x</div>"),
            (r#"<div id="note-7-1x">x</div>"#, "<div>x</div>"),
            (r#"<div id="note-70-1">x</div>"#, "<div>x</div>"),
            (r#"<div id="xnote-7-1">x</div>"#, "<div>x</div>"),
            (r#"<div id="other">x</div>"#, "<div>x</div>"),
            (r#"<div popover="manual">x</div>"#, "<div>x</div>"),
            (r#"<p id="note-7-1">x</p>"#, "<p>x</p>"),
            (r#"<span id="note-7-1">x</span>"#, "<span>x</span>"),
            (r#"<span class="x">x</span>"#, "<span>x</span>"),
            (
                r#"<span class="visually-hidden extra">x</span>"#,
                "<span>x</span>",
            ),
            (r#"<button type="submit">x</button>"#, "<button>x</button>"),
            (
                r#"<button type="button" id="note-7-1" popovertargetaction="show" commandfor="note-7-1">x</button>"#,
                r#"<button type="button">x</button>"#,
            ),
            (
                r#"<button type="button" popovertarget="note-7-x">x</button>"#,
                r#"<button type="button">x</button>"#,
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                restrict_to_proxy(input, ProxyScope::new(ARTICLE_ID, None)),
                expected,
                "{input}"
            );
        }
    }

    #[test]
    fn footnote_images_keep_the_numbering_of_the_image_route() {
        let footnoted = concat!(
            r##"<p>a<sup id="r"><a href="#n">1</a></sup></p><img id="i" src="https://a.example/a.png" alt="a">"##,
            r##"<ol><li id="n"><img src="https://b.example/b.png" alt="b"> <a href="#r">↩</a></li></ol>"##,
        );
        let plain = concat!(
            r#"<p>a</p><img src="https://a.example/a.png" alt="a">"#,
            r#"<ol><li><img src="https://b.example/b.png" alt="b"></li></ol>"#,
        );
        let sources = |input: &str| scan_images(&clean(input, Some(&base()), Lang::ZhHant));
        assert_eq!(sources(footnoted), sources(plain));
        assert_eq!(sources(footnoted).len(), 2);
        let html = article(footnoted);
        let first = r#"<img src="/images/7/0" alt="a" loading="lazy">"#;
        let second = r#"<img src="/images/7/1" alt="b" loading="lazy">"#;
        assert_eq!(html.matches(first).count(), 1);
        assert_eq!(html.matches(second).count(), 2);
        assert_eq!(img_tags(&html).len(), 3);
        assert_only_proxy_images(&html);
    }

    #[test]
    fn footnote_pass_round_trips_clean_output() {
        const IDS: [&str; 4] = ["intro", "list", "item", "pic"];
        let input = concat!(
            r#"<h2 id="intro">Tom &amp; Jerry&nbsp;said &lt;hi&gt;</h2>"#,
            r##"<p>line<br>break <a href="#missing">x</a> <a href="https://other.example/post/#item">y</a></p>"##,
            r#"<ol id="list"><li id="item">note <a href="https://example.com/x?a=1&amp;b=2">z</a></li></ol>"#,
            r#"<pre>  keep</pre><table><tr><td>cell</td></tr></table><img id="pic" src="/a.png" alt="a">"#,
        );
        let base = base();
        let cleaned = clean(input, Some(&base), Lang::ZhHant);
        let expected = IDS.iter().fold(cleaned.clone(), |text, id| {
            text.replace(&format!(r#" id="{id}""#), "")
        });
        assert!(cleaned.contains(r#" id="item""#) && !expected.contains(" id="));
        let output = attach_popovers_to_clean(&cleaned, Some(&base), ARTICLE_ID, Lang::ZhHant);
        assert_eq!(output, expected);
    }
}
