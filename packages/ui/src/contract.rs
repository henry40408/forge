use crate::CLASSES;
use crate::assets::{
    local_time_href, pick_rows_href, reading_position_href, refresh_on_return_href,
    replace_page_href, style_href,
};

const REMEMBER_POSITION: &str = "data-remember-position";

struct Attribute {
    name: String,
    value: String,
}

struct Tag {
    name: String,
    attributes: Vec<Attribute>,
}

impl Tag {
    fn value_of(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    fn has(&self, name: &str) -> bool {
        self.value_of(name).is_some()
    }
}

pub fn assert_contract(html: &str) {
    let found = violations(html);
    assert!(
        found.is_empty(),
        "ui contract violated:\n- {}",
        found.join("\n- ")
    );
}

pub fn assert_no_chinese(html: &str) {
    let found = html.lines().find(|line| line.chars().any(is_chinese));
    if let Some(line) = found {
        let text: String = line.chars().filter(|&c| is_chinese(c)).collect();
        panic!("Chinese text {text:?} in {line}");
    }
}

fn is_chinese(character: char) -> bool {
    matches!(
        character,
        '\u{3000}'..='\u{303f}'
            | '\u{3400}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff00}'..='\u{ffef}'
    )
}

fn violations(html: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut tags = Vec::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        rest = consume_markup(&rest[open + 1..], &mut found, &mut tags);
    }
    found.extend(popover_violations(&tags));
    found.extend(remember_position_violations(&tags));
    found
}

fn consume_markup<'a>(
    after_open: &'a str,
    found: &mut Vec<String>,
    tags: &mut Vec<Tag>,
) -> &'a str {
    if let Some(comment) = after_open.strip_prefix("!--") {
        return after_marker(comment, "-->");
    }
    if after_open.starts_with(['!', '/', '?']) {
        return after_marker(after_open, ">");
    }
    if !after_open.starts_with(|character: char| character.is_ascii_alphabetic()) {
        return after_open;
    }
    let (tag, rest) = read_tag(after_open);
    found.extend(tag_violations(&tag));
    let is_script = tag.name == "script";
    tags.push(tag);
    if !is_script {
        return rest;
    }
    let (body, rest) = split_script_body(rest);
    if !body.is_empty() {
        found.push("<script> with a body".to_owned());
    }
    rest
}

fn after_marker<'a>(text: &'a str, marker: &str) -> &'a str {
    text.find(marker)
        .map_or("", |at| &text[at + marker.len()..])
}

fn split_script_body(text: &str) -> (&str, &str) {
    let end = text
        .to_ascii_lowercase()
        .find("</script")
        .unwrap_or(text.len());
    text.split_at(end)
}

fn split_while(text: &str, keep: impl Fn(char) -> bool) -> (&str, &str) {
    let end = text
        .find(|character: char| !keep(character))
        .unwrap_or(text.len());
    text.split_at(end)
}

fn read_tag(text: &str) -> (Tag, &str) {
    let (name, mut rest) = split_while(text, |character| {
        character.is_ascii_alphanumeric() || character == '-'
    });
    let mut attributes = Vec::new();
    loop {
        rest = rest
            .trim_start_matches(|character: char| character.is_whitespace() || character == '/');
        if let Some(after_close) = rest.strip_prefix('>') {
            rest = after_close;
            break;
        }
        if rest.is_empty() {
            break;
        }
        let (attribute, remainder) = read_attribute(rest);
        attributes.push(attribute);
        rest = remainder;
    }
    let tag = Tag {
        name: name.to_ascii_lowercase(),
        attributes,
    };
    (tag, rest)
}

fn read_attribute(text: &str) -> (Attribute, &str) {
    let (name, rest) = split_while(text, |character| {
        !character.is_whitespace() && !"=/>".contains(character)
    });
    let name = name.to_ascii_lowercase();
    let rest = rest.trim_start();
    let Some(after_equals) = rest.strip_prefix('=') else {
        let attribute = Attribute {
            name,
            value: String::new(),
        };
        return (attribute, rest);
    };
    let (value, rest) = read_value(after_equals.trim_start());
    let attribute = Attribute {
        name,
        value: value.to_owned(),
    };
    (attribute, rest)
}

fn read_value(text: &str) -> (&str, &str) {
    let Some(quote) = text
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''))
    else {
        return split_while(text, |character| {
            !character.is_whitespace() && character != '>'
        });
    };
    let inner = &text[1..];
    match inner.find(quote) {
        Some(end) => (&inner[..end], &inner[end + 1..]),
        None => (inner, ""),
    }
}

fn tag_violations(tag: &Tag) -> Vec<String> {
    let mut found: Vec<String> = tag
        .attributes
        .iter()
        .flat_map(|attribute| attribute_violations(tag, attribute))
        .collect();
    match tag.name.as_str() {
        "style" => found.push("<style> element".to_owned()),
        "script" => found.extend(script_violation(tag)),
        "link" => found.extend(stylesheet_violation(tag)),
        _ => {}
    }
    found
}

fn attribute_violations(tag: &Tag, attribute: &Attribute) -> Vec<String> {
    let element = &tag.name;
    let name = &attribute.name;
    if name == "style" || name.starts_with("on") {
        return vec![format!("{name} attribute on <{element}>")];
    }
    if name == REMEMBER_POSITION && element != "article" {
        return vec![format!(
            "{name} attribute on <{element}>, only <article> may have it"
        )];
    }
    if name != "class" {
        return Vec::new();
    }
    attribute
        .value
        .split_whitespace()
        .filter(|class| !CLASSES.contains(class))
        .map(|class| format!("class \"{class}\" on <{element}> is not in ui::CLASSES"))
        .collect()
}

fn script_violation(tag: &Tag) -> Option<String> {
    let Some(src) = tag.value_of("src") else {
        return Some("<script> without src".to_owned());
    };
    let local_time = local_time_href();
    let reading_position = reading_position_href();
    let refresh_on_return = refresh_on_return_href();
    let pick_rows = pick_rows_href();
    let replace_page = replace_page_href();
    if [
        &local_time,
        &reading_position,
        &refresh_on_return,
        &pick_rows,
        &replace_page,
    ]
    .iter()
    .any(|href| *href == src)
    {
        return None;
    }
    Some(format!(
        "<script src=\"{src}\"> is not {local_time}, {reading_position}, {refresh_on_return}, {pick_rows} or {replace_page}"
    ))
}

fn stylesheet_violation(tag: &Tag) -> Option<String> {
    let is_stylesheet = tag
        .value_of("rel")?
        .split_whitespace()
        .any(|token| token.eq_ignore_ascii_case("stylesheet"));
    if !is_stylesheet {
        return None;
    }
    let href = tag.value_of("href").unwrap_or_default();
    let expected = style_href();
    if href == expected {
        return None;
    }
    Some(format!(
        "<link rel=\"stylesheet\" href=\"{href}\"> is not {expected}"
    ))
}

fn remember_position_violations(tags: &[Tag]) -> Option<String> {
    let remembered = tags
        .iter()
        .filter(|tag| tag.name == "article" && tag.has(REMEMBER_POSITION))
        .count();
    if remembered <= 1 {
        return None;
    }
    Some(format!(
        "{remembered} <article> elements have {REMEMBER_POSITION}, at most 1 allowed"
    ))
}

fn popover_violations(tags: &[Tag]) -> Vec<String> {
    let mut found = Vec::new();
    for tag in tags {
        if tag.has("popover") && tag.value_of("id").is_none_or(str::is_empty) {
            found.push(format!("<{}> with popover has no id", tag.name));
        }
        if let Some(target) = tag.value_of("popovertarget") {
            found.extend(target_violation(tags, tag, target));
        }
    }
    found
}

fn target_violation(tags: &[Tag], invoker: &Tag, target: &str) -> Option<String> {
    let named: Vec<&Tag> = tags
        .iter()
        .filter(|tag| {
            tag.value_of("id")
                .is_some_and(|id| !id.is_empty() && id == target)
        })
        .collect();
    let invoked = format!("popovertarget \"{target}\" on <{}>", invoker.name);
    match named.as_slice() {
        [] => Some(format!("{invoked} names no element")),
        [only] if only.has("popover") => None,
        [only] => Some(format!("{invoked} names <{}> without popover", only.name)),
        several => Some(format!("{invoked} names {} elements", several.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lang, Page, bare_page, page};

    fn accepted(html: &str) {
        let found = violations(html);
        assert!(found.is_empty(), "{html}: {found:?}");
    }

    fn rejected(html: &str, expected: &str) {
        let found = violations(html);
        assert!(
            found.iter().any(|violation| violation.contains(expected)),
            "{html}: expected {expected:?} in {found:?}"
        );
    }

    #[test]
    fn every_contract_class_is_accepted() {
        for class in CLASSES {
            accepted(&format!(r#"<ul class="{class}"><li>x</li></ul>"#));
        }
        accepted(r#"<p class="meta error">x</p>"#);
        accepted("<p class=\"  meta \t list\n\">x</p>");
        accepted(r#"<p class="">x</p>"#);
    }

    #[test]
    fn a_button_group_is_accepted() {
        accepted(
            r#"<form><fieldset class="group"><legend class="visually-hidden">x</legend><button aria-pressed="true">a</button><button aria-pressed="false">b</button></fieldset></form>"#,
        );
    }

    #[test]
    fn text_is_never_inspected() {
        accepted(r#"<p>use style="x" or onclick="y" or class="z"</p>"#);
        accepted("<p>&lt;style&gt;a{}&lt;/style&gt; &lt;script&gt;alert(1)&lt;/script&gt;</p>");
        accepted("<p>1 < 2 and 3 <4 and a<-b</p>");
        accepted("<p>style=x</p><title>style=\"x\" class=\"y\"</title>");
    }

    #[test]
    fn comments_doctype_and_closing_tags_are_skipped() {
        accepted("<!doctype html><!-- <style>a{}</style> --><p>x</p>");
        accepted("<?xml version=\"1.0\"?><p>x</p></p >");
        rejected("<!-- ok --><style>a{}</style>", "<style>");
    }

    #[test]
    fn a_style_element_is_rejected() {
        rejected("<style>a{}</style>", "<style> element");
        rejected("<STYLE>a{}</STYLE>", "<style> element");
        rejected("<svg><style>a{}</style></svg>", "<style> element");
        rejected("<style\n>a{}</style>", "<style> element");
    }

    #[test]
    fn a_style_attribute_is_rejected_in_any_spelling() {
        rejected(r#"<p style="color:red">x</p>"#, "style attribute on <p>");
        rejected("<p style='color:red'>x</p>", "style attribute on <p>");
        rejected("<p style=color:red>x</p>", "style attribute on <p>");
        rejected(r#"<p STYLE="x">x</p>"#, "style attribute on <p>");
        rejected(r#"<p class="meta" style="x">x</p>"#, "style attribute");
    }

    #[test]
    fn an_event_handler_attribute_is_rejected_in_any_spelling() {
        rejected(r#"<a onclick="x()">x</a>"#, "onclick attribute on <a>");
        rejected(
            r#"<img src="/a" onerror="x()">"#,
            "onerror attribute on <img>",
        );
        rejected(r#"<body ONLOAD="x()">"#, "onload attribute on <body>");
        rejected("<a onclick>x</a>", "onclick attribute");
    }

    #[test]
    fn an_unknown_class_is_rejected_and_each_token_is_named() {
        rejected(r#"<p class="feed">x</p>"#, "class \"feed\" on <p>");
        let found = violations(r#"<p class="meta masthead pager">x</p>"#);
        assert_eq!(found.len(), 2, "{found:?}");
        rejected(r#"<p CLASS="Meta">x</p>"#, "class \"Meta\"");
    }

    #[test]
    fn an_inline_script_is_rejected() {
        rejected("<script>alert(1)</script>", "<script> without src");
        rejected("<script>alert(1)</script>", "<script> with a body");
        rejected(
            r#"<script src="/ui/a.js">alert(1)</script>"#,
            "<script> with a body",
        );
        rejected(r#"<script src="/ui/a.js">  </script>"#, "with a body");
        rejected("<SCRIPT>x</SCRIPT>", "<script> with a body");
        rejected(r#"<script type="module">x</script>"#, "without src");
        rejected("<script>if (a < b) {}</script><style>", "<style> element");
    }

    fn script_with(src: &str) -> String {
        format!(r#"<script src="{src}"></script>"#)
    }

    fn stylesheet_with(href: &str) -> String {
        format!(r#"<link rel="stylesheet" href="{href}">"#)
    }

    #[test]
    fn a_script_other_than_the_script_assets_is_rejected() {
        let local_time = local_time_href();
        let reading_position = reading_position_href();
        let refresh_on_return = refresh_on_return_href();
        let pick_rows = pick_rows_href();
        let replace_page = replace_page_href();
        let expected = format!(
            "is not {local_time}, {reading_position}, {refresh_on_return}, {pick_rows} or {replace_page}"
        );
        for src in [
            "/x.js",
            "//ui/x.js",
            "https://cdn.example/ui/x.js",
            "",
            "/ui/a.js",
            "/ui/../x.js",
            "/ui/local-time.js",
            "/ui/local-time.js?v=0123456789abcdef",
            "/ui/reading-position.js",
            "/ui/reading-position.js?v=0123456789abcdef",
            "/ui/refresh-on-return.js",
            "/ui/refresh-on-return.js?v=0123456789abcdef",
            "/ui/pick-rows.js",
            "/ui/pick-rows.js?v=0123456789abcdef",
            "/ui/replace-page.js",
            "/ui/replace-page.js?v=0123456789abcdef",
            "/ui/style.css?v=0123456789abcdef",
        ] {
            rejected(&script_with(src), &expected);
        }
        for href in [
            &local_time,
            &reading_position,
            &refresh_on_return,
            &pick_rows,
            &replace_page,
        ] {
            rejected(&script_with(&format!("{href}&x=1")), &expected);
            rejected(&script_with(&format!("{href}/../x.js")), &expected);
        }
        rejected(&script_with(&style_href()), &expected);
    }

    #[test]
    fn asset_violations_name_the_offender_and_the_expected_href() {
        assert_eq!(
            violations(&script_with("/x.js")),
            [format!(
                "<script src=\"/x.js\"> is not {}, {}, {}, {} or {}",
                local_time_href(),
                reading_position_href(),
                refresh_on_return_href(),
                pick_rows_href(),
                replace_page_href()
            )]
        );
        assert_eq!(
            violations(&stylesheet_with("/x.css")),
            [format!(
                "<link rel=\"stylesheet\" href=\"/x.css\"> is not {}",
                style_href()
            )]
        );
    }

    #[test]
    fn a_script_with_a_script_asset_and_no_body_is_accepted() {
        for href in [
            local_time_href(),
            reading_position_href(),
            refresh_on_return_href(),
            pick_rows_href(),
            replace_page_href(),
        ] {
            accepted(&format!(r#"<script src="{href}" defer></script>"#));
            accepted(&format!(r#"<script defer src='{href}'></script><p>x</p>"#));
            accepted(&format!("<script src={href}></script>"));
        }
    }

    #[test]
    fn a_stylesheet_other_than_the_style_asset_is_rejected() {
        let expected = format!("is not {}", style_href());
        for href in [
            "/x.css",
            "https://e.example/x.css",
            "",
            "/ui/a.css",
            "/ui/../x.css",
            "/ui/style.css",
            "/ui/style.css?v=0123456789abcdef",
            "/ui/local-time.js?v=0123456789abcdef",
        ] {
            rejected(&stylesheet_with(href), &expected);
        }
        rejected(
            &stylesheet_with(&format!("{}&x=1", style_href())),
            &expected,
        );
        rejected(&stylesheet_with(&local_time_href()), &expected);
    }

    #[test]
    fn the_remember_attribute_is_accepted_on_one_article() {
        accepted("<article data-remember-position><p>x</p></article>");
        accepted(r#"<ARTICLE DATA-REMEMBER-POSITION=""><p>x</p></ARTICLE>"#);
        accepted("<article data-remember-position>a</article><article>b</article>");
    }

    #[test]
    fn the_remember_attribute_on_another_element_is_rejected() {
        rejected(
            "<div data-remember-position>x</div>",
            "data-remember-position attribute on <div>",
        );
        rejected(
            "<article><section data-remember-position>x</section></article>",
            "data-remember-position attribute on <section>",
        );
    }

    #[test]
    fn attributes_that_only_resemble_the_remember_attribute_are_accepted() {
        accepted("<div data-remember-position-x>x</div>");
        accepted("<div data-remember-positions>x</div>");
        accepted(r#"<div data-remember="1">x</div>"#);
    }

    #[test]
    fn a_second_article_with_the_remember_attribute_is_rejected() {
        rejected(
            "<article data-remember-position>a</article><article data-remember-position>b</article>",
            "2 <article> elements have data-remember-position",
        );
        rejected(
            "<article data-remember-position><article data-remember-position>b</article></article>",
            "2 <article> elements have data-remember-position",
        );
    }

    #[test]
    fn a_stylesheet_in_any_spelling_is_checked() {
        let expected = format!("is not {}", style_href());
        rejected(r#"<link href="/ui/x.css" rel="Stylesheet">"#, &expected);
        rejected(
            r#"<link rel="preload stylesheet" href="/ui/x.css">"#,
            &expected,
        );
        rejected(r#"<link rel="stylesheet">"#, &expected);
    }

    #[test]
    fn the_style_asset_and_other_links_are_accepted() {
        accepted(&stylesheet_with(&style_href()));
        accepted(&format!(
            r#"<link href="{}" rel="STYLESHEET">"#,
            style_href()
        ));
        accepted(r#"<link rel="icon" href="/favicon.ico">"#);
        accepted(r#"<link href="/x.css">"#);
    }

    #[test]
    fn a_closing_angle_bracket_inside_a_quoted_value_does_not_end_the_tag() {
        accepted(r#"<a href="/a?x=>" class="meta">x</a>"#);
        rejected(r#"<a title=">" style="x">x</a>"#, "style attribute on <a>");
        rejected(r#"<a title='">' onclick="x">x</a>"#, "onclick attribute");
    }

    #[test]
    fn self_closing_and_unterminated_tags_are_read_without_looping() {
        rejected(r#"<br/><img src="/a"/><p style="x"/>"#, "style attribute");
        rejected(r#"<p style="x"#, "style attribute");
        rejected("<p class=\"nope", "class \"nope\"");
        accepted("<p");
        accepted("<");
    }

    #[test]
    fn a_popover_invoked_by_buttons_is_accepted() {
        accepted(
            r#"<p>a<button popovertarget="n">1</button> b<button popovertarget="n">2</button></p><div popover id="n"><p>x</p></div>"#,
        );
        accepted(r#"<button popovertarget=n>1</button><div popover="" id=n>x</div>"#);
        accepted(
            r#"<div id="n" popover="manual">x</div><button popovertarget="n" popovertargetaction="show">1</button>"#,
        );
        accepted(r#"<div popover id="n">x</div>"#);
        accepted(r#"<button POPOVERTARGET="n">1</button><div POPOVER ID="n">x</div>"#);
    }

    #[test]
    fn a_popover_target_that_names_no_element_is_rejected() {
        let expected = "names no element";
        rejected(r#"<button popovertarget="gone">1</button>"#, expected);
        rejected(r#"<button popovertarget="">1</button>"#, expected);
        rejected(r#"<button popovertarget>1</button>"#, expected);
        rejected(
            r#"<button popovertarget="N">1</button><div popover id="n">x</div>"#,
            expected,
        );
        rejected(
            r#"<button popovertarget="">1</button><div popover id="">x</div>"#,
            expected,
        );
        rejected(
            r#"<button popovertarget="n">1</button><script>"<div popover id='n'>"</script>"#,
            expected,
        );
    }

    #[test]
    fn a_popover_target_on_an_element_without_popover_is_rejected() {
        rejected(
            r#"<button popovertarget="n">1</button><div id="n">x</div>"#,
            r#"popovertarget "n" on <button> names <div> without popover"#,
        );
    }

    #[test]
    fn a_popover_target_id_used_twice_is_rejected() {
        let expected = r#"popovertarget "n" on <button> names 2 elements"#;
        rejected(
            r#"<button popovertarget="n">1</button><div popover id="n">x</div><p id="n">y</p>"#,
            expected,
        );
        rejected(
            r#"<button popovertarget="n">1</button><div popover id="n">x</div><div popover id="n">y</div>"#,
            expected,
        );
    }

    #[test]
    fn a_popover_without_an_id_is_rejected() {
        let expected = "<div> with popover has no id";
        rejected("<div popover>x</div>", expected);
        rejected(r#"<div popover="manual">x</div>"#, expected);
        rejected(r#"<div popover id="">x</div>"#, expected);
    }

    #[test]
    fn every_popover_violation_is_listed() {
        let html = r#"<button popovertarget="a">1</button><button popovertarget="b">2</button><div popover>x</div><p id="b">y</p>"#;
        assert_eq!(violations(html).len(), 3, "{:?}", violations(html));
    }

    #[test]
    #[should_panic(expected = "names no element")]
    fn assert_contract_panics_for_a_missing_popover() {
        assert_contract(r#"<button popovertarget="n">1</button>"#);
    }

    #[test]
    fn every_violation_is_listed() {
        let html =
            r#"<style>a{}</style><p style="x" class="feed" onclick="y">z</p><script>q</script>"#;
        assert_eq!(violations(html).len(), 6, "{:?}", violations(html));
    }

    #[test]
    #[should_panic(expected = "style attribute on <p>")]
    fn assert_contract_panics_with_the_violations() {
        assert_contract(r#"<p style="x">y</p>"#);
    }

    #[test]
    fn assert_contract_accepts_a_clean_page() {
        assert_contract(r#"<p class="meta">y</p>"#);
    }

    fn shell_page(title: &str, body: &str) -> String {
        page(&Page {
            lang: Lang::ZhHant,
            title,
            header: r#"<header><a href="/">app</a></header>"#,
            body,
            footer: "",
        })
        .0
    }

    #[test]
    fn both_shells_satisfy_the_contract() {
        assert_contract(&shell_page("首頁", "<h1>x</h1>"));
        assert_contract(&bare_page(Lang::ZhHant, "登入", "<h1>x</h1>").0);
    }

    #[test]
    fn a_page_with_footnote_popovers_satisfies_the_contract() {
        let body = r#"<article><p>a<sup><button type="button" popovertarget="note-7-1"><span class="visually-hidden">註腳 </span>1</button></sup></p></article><div popover id="note-7-1"><p>x</p></div>"#;
        assert_contract(&shell_page("文章", body));
    }

    #[test]
    fn text_without_chinese_passes() {
        assert_no_chinese("<p>Feeds · 1/7 — éàü [Image]</p>");
    }

    #[test]
    fn chinese_characters_and_full_width_punctuation_are_rejected() {
        for text in ["帳", "。", "：", "（", "〔", "\u{3000}", "\u{f900}"] {
            let checked = std::panic::catch_unwind(|| assert_no_chinese(text));
            assert!(checked.is_err(), "{text}");
        }
    }
}
