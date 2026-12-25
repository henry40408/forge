use crate::built_size::exceeds;
use crate::full_text::{FullTextError, Page, extract};
use std::time::{Duration, Instant};
use url::Url;

const SHELL: usize = 3;

fn formatting(tag: &str, count: usize) -> String {
    (0..count)
        .map(|index| format!("<{tag} class=c{index}>"))
        .collect()
}

fn recreating(open: usize, paragraphs: usize) -> String {
    format!(
        "<body><p>{}x{}",
        formatting("b", open),
        "<p>xy".repeat(paragraphs)
    )
}

fn assert_built(html: &str, built: usize) {
    assert!(!exceeds(html, built), "more than {built}");
    assert!(exceeds(html, built - 1), "less than {built}");
}

fn extract_html(html: String) -> Result<String, FullTextError> {
    extract(Page {
        bytes: html.into_bytes(),
        content_type: Some("text/html".to_owned()),
        final_url: Url::parse("https://example.com/post").unwrap(),
    })
}

fn article(extra: &str) -> String {
    let prose = "The quick brown fox jumps over the lazy dog, and then it rests. ".repeat(10);
    format!("<body><article><p>{prose}</p><p>{prose}</p></article>{extra}")
}

#[test]
fn ordinary_page_is_under_the_limit() {
    assert!(!exceeds(&article(""), 25_000));
    assert!(extract_html(article("")).is_ok());
}

#[test]
fn the_limit_itself_is_allowed_and_one_more_is_not() {
    assert_built(&"<br>".repeat(10), SHELL + 10);
}

#[test]
fn attributes_are_counted() {
    assert_built("<p a b c>", SHELL + 4);
}

#[test]
fn recreated_formatting_elements_are_counted() {
    let open = 10;
    let first = 1 + 2 * open;
    assert_built(&recreating(open, open), SHELL + first * (open + 1));
}

#[test]
fn noscript_content_is_parsed_as_markup() {
    assert_built("<body><noscript><p></p></noscript>", SHELL + 2);
}

#[test]
fn html_inside_annotation_xml_is_parsed_as_html() {
    let open = 50;
    let html = format!(
        "<body><math><annotation-xml encoding=text/html><section>{}x</section>{}",
        formatting("font", open),
        "<section>xy</section>".repeat(open)
    );
    assert!(exceeds(&html, open * open));
}

#[test]
fn character_across_a_piece_boundary_is_kept_whole() {
    for padding in 4090..4100 {
        let html = format!("<p>{}中文<br>", "a".repeat(padding));
        assert_built(&html, SHELL + 2);
    }
}

#[test]
fn hostile_page_is_refused_early() {
    let html = recreating(200, 200_000);
    let started = Instant::now();
    assert!(exceeds(&html, 25_000));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn page_within_the_tag_limit_but_over_this_one_is_too_complex() {
    let html = article(&recreating(200, 200));
    assert_eq!(extract_html(html), Err(FullTextError::TooComplex));
}
