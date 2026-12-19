use crate::CLASSES;
use crate::assets::{local_time_href, style_href};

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
}

pub fn assert_contract(html: &str) {
    let found = violations(html);
    assert!(
        found.is_empty(),
        "ui contract violated:\n- {}",
        found.join("\n- ")
    );
}

fn violations(html: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        rest = consume_markup(&rest[open + 1..], &mut found);
    }
    found
}

fn consume_markup<'a>(after_open: &'a str, found: &mut Vec<String>) -> &'a str {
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
    if tag.name != "script" {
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
    let expected = local_time_href();
    if src == expected {
        return None;
    }
    Some(format!("<script src=\"{src}\"> is not {expected}"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bare_page, page};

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
    fn a_script_other_than_the_local_time_asset_is_rejected() {
        let expected = format!("is not {}", local_time_href());
        for src in [
            "/x.js",
            "//ui/x.js",
            "https://cdn.example/ui/x.js",
            "",
            "/ui/a.js",
            "/ui/../x.js",
            "/ui/local-time.js",
            "/ui/local-time.js?v=0123456789abcdef",
            "/ui/style.css?v=0123456789abcdef",
        ] {
            rejected(&script_with(src), &expected);
        }
        rejected(
            &script_with(&format!("{}&x=1", local_time_href())),
            &expected,
        );
        rejected(
            &script_with(&format!("{}/../x.js", local_time_href())),
            &expected,
        );
        rejected(&script_with(&style_href()), &expected);
    }

    #[test]
    fn asset_violations_name_the_offender_and_the_expected_href() {
        assert_eq!(
            violations(&script_with("/x.js")),
            [format!(
                "<script src=\"/x.js\"> is not {}",
                local_time_href()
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
    fn a_script_with_the_local_time_asset_and_no_body_is_accepted() {
        let href = local_time_href();
        accepted(&format!(r#"<script src="{href}" defer></script>"#));
        accepted(&format!(r#"<script defer src='{href}'></script><p>x</p>"#));
        accepted(&format!("<script src={href}></script>"));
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

    #[test]
    fn both_shells_satisfy_the_contract() {
        assert_contract(
            &page(
                "首頁",
                r#"<header><a href="/">app</a></header>"#,
                "<h1>x</h1>",
            )
            .0,
        );
        assert_contract(&bare_page("登入", "<h1>x</h1>").0);
    }
}
