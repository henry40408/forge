use crate::annotations::{Annotated, extract, note_id};
use crate::sanitize::{ArticleHtml, clean, sanitize_article};
use std::time::{Duration, Instant};
use ui::Lang;
use url::Url;

const BASE: &str = "https://example.com/post";
const ARTICLE_ID: i64 = 7;
const DEEP: usize = 50_000;
const LINEAR_LIMIT: Duration = Duration::from_secs(10);
const ONE: &str = "<abbr><span>term</span><div>one</div></abbr>";

fn base() -> Url {
    Url::parse(BASE).unwrap()
}

fn annotated(html: &str) -> Annotated {
    extract(html, Some(&base())).unwrap_or_else(|| panic!("no annotation in {html}"))
}

fn annotation(phrase: &str, note: &str) -> String {
    format!(r#"<abbr title="t"><span>{phrase}</span><div>{note}</div></abbr>"#)
}

fn link(number: usize) -> String {
    format!(r#"<sup><a href="{BASE}#feedd-note-{number}">{number}</a></sup>"#)
}

fn cleaned(html: &str) -> String {
    clean(html, Some(&base()), Lang::ZhHant)
}

fn shown(html: &str) -> String {
    sanitize_article(&ArticleHtml {
        html,
        base: Some(&base()),
        article_id: ARTICLE_ID,
        full_text_at: None,
        lang: Lang::ZhHant,
    })
}

#[test]
fn note_ids_are_numbered_with_the_feedd_prefix() {
    assert_eq!(note_id(1), "feedd-note-1");
    assert_eq!(note_id(12), "feedd-note-12");
}

#[test]
fn text_without_abbr_or_without_base_is_not_extracted() {
    assert!(extract("<p><span>a</span><div>b</div></p>", Some(&base())).is_none());
    assert!(extract(ONE, None).is_none());
}

#[test]
fn the_annotation_shape_is_recognised() {
    let shapes = [
        ONE,
        "<ABBR><SPAN>term</SPAN><DIV>one</DIV></ABBR>",
        "<abbr>\n <span>term</span>\n <div>one</div>\n </abbr>",
        "<abbr><span><em>term</em><span></span></span><div><p>one</p></div></abbr>",
        r#"<abbr><span>term</span><div><img src="/a.png"></div></abbr>"#,
        "<abbr><span>term</div></span><div>one</div></abbr>",
    ];
    for html in shapes {
        assert_eq!(annotated(html).notes.len(), 1, "{html}");
    }
}

#[test]
fn any_other_shape_is_left_alone() {
    let shapes = [
        "<abbr title=\"t\">HTML</abbr>",
        "<abbr>x<span>a</span><div>n</div></abbr>",
        "<abbr><span>a</span>x<div>n</div></abbr>",
        "<abbr><span>a</span><div>n</div>x</abbr>",
        "<abbr><div>n</div></abbr>",
        "<abbr><span>a</span></abbr>",
        "<abbr><div>n</div><span>a</span></abbr>",
        "<abbr><span>a</span><span>b</span><div>n</div></abbr>",
        "<abbr><span>a</span><div>n</div><div>m</div></abbr>",
        "<abbr><span>a</span><br><div>n</div></abbr>",
        "<abbr><span></span><div>n</div></abbr>",
        "<abbr><span> \n </span><div>n</div></abbr>",
        r#"<abbr><span><img src="/a.png"></span><div>n</div></abbr>"#,
        "<abbr><span>a</span><div></div></abbr>",
        "<abbr><span>a</span><div> <p> </p> </div></abbr>",
        "<abbr><span>a<abbr>q</abbr></span><div>n</div></abbr>",
        "<abbr><span>a</span><div>n<abbr>q</abbr></div></abbr>",
        "<abbr><span>a</span><div>n</div>",
        "<abbr><span>a</span><div>n</abbr>",
    ];
    for html in shapes {
        assert!(extract(html, Some(&base())).is_none(), "{html}");
    }
}

#[test]
fn an_annotation_becomes_its_phrase_and_a_numbered_link() {
    let html = format!(
        "<p id=\"keep\">a\nb {} c {} <abbr title=\"plain\">HTML</abbr></p>",
        annotation("x<em>y</em>", "<p id=\"n\">one</p>"),
        annotation("z", "two"),
    );
    let result = annotated(&html);
    assert_eq!(
        result.body,
        format!(
            "<p id=\"keep\">a\nb x<em>y</em>{} c z{} <abbr title=\"plain\">HTML</abbr></p>",
            link(1),
            link(2)
        )
    );
    assert_eq!(result.notes, ["<p id=\"n\">one</p>", "two"]);
}

#[test]
fn only_the_inner_of_nested_abbrs_is_an_annotation() {
    let html = format!("<abbr><span>a{ONE}</span><div>outer</div></abbr>");
    assert_eq!(annotated(&html).notes, ["one"]);
}

#[test]
fn the_link_replaces_the_base_fragment_and_escapes_the_address() {
    let base = Url::parse("https://example.com/p?a=1&copy=2#top").unwrap();
    let result = extract(ONE, Some(&base)).unwrap();
    assert!(
        result
            .body
            .contains(r#"href="https://example.com/p?a=1&amp;copy=2#feedd-note-1""#),
        "{}",
        result.body
    );
    let page = sanitize_article(&ArticleHtml {
        html: ONE,
        base: Some(&base),
        article_id: ARTICLE_ID,
        full_text_at: None,
        lang: Lang::ZhHant,
    });
    assert!(page.contains("<button"), "{page}");
}

#[test]
fn line_breaks_inside_a_note_text_become_br() {
    let cases = [
        ("a\nb", "a<br>b"),
        ("<p>a\nb\nc</p>", "<p>a<br>b<br>c</p>"),
        ("\na\nb\n", "a<br>b"),
        ("\n<p>a</p>\n<p>b</p>\n", "<p>a</p>\n<p>b</p>"),
        ("a\n<em>b</em>", "a\n<em>b</em>"),
    ];
    for (note, expected) in cases {
        let notes = annotated(&annotation("t", note)).notes;
        assert_eq!(notes[0].trim(), expected, "{note:?}");
    }
}

#[test]
fn a_stray_br_end_tag_stays_a_break() {
    let body = annotated(&format!("a</br>b{ONE}")).body;
    assert!(body.starts_with("a<br>b"), "{body}");
}

#[test]
fn a_self_closing_raw_text_tag_hides_nothing() {
    for tag in ["<script/>", "<style />", "<iframe/>", "<textarea/>"] {
        assert_eq!(annotated(&format!("{tag}{ONE}")).notes, ["one"], "{tag}");
    }
}

#[test]
fn raw_text_before_an_annotation_changes_nothing_else() {
    let rows = [
        r#"<script>for(i=0;i<n;i++){x="it's"}</script>"#,
        "<script>x<!-- y</script>",
        "<style>a>b{content:'<b>'}/*<!--*/</style>",
        "<title>a <!-- b</title>",
        "<textarea>a <!-- b</textarea>",
        "<iframe>it's <a href='</iframe>",
        "<noscript>a &lt;b&gt; c</noscript>",
        "<xmp>a <!-- b</xmp>",
        "<noembed>a <!-- b</noembed>",
        "<noframes>a <!-- b</noframes>",
        "a</br>b",
    ];
    for row in rows {
        let before = format!("{row}<p>rest</p>");
        let output = cleaned(&format!("{before}{ONE}"));
        assert!(output.starts_with(&cleaned(&before)), "{row}: {output}");
        assert!(output.contains("<p>rest</p>"), "{row}: {output}");
        assert!(
            output.contains(r#"<li id="feedd-note-1">one</li>"#),
            "{row}: {output}"
        );
    }
}

#[test]
fn the_list_follows_the_body_under_a_heading_in_the_reader_language() {
    for (lang, heading) in [(Lang::ZhHant, "註解"), (Lang::En, "Notes")] {
        let output = clean(&format!("<p>{ONE}</p>"), Some(&base()), lang);
        let list = format!(r#"<h2>{heading}</h2><ol><li id="feedd-note-1">one</li></ol>"#);
        assert!(output.ends_with(&list), "{output}");
    }
}

#[test]
fn without_a_base_clean_keeps_the_abbr_and_adds_no_list() {
    let output = clean(ONE, None, Lang::ZhHant);
    assert!(output.contains("<abbr"), "{output}");
    assert!(!output.contains("<h2>"), "{output}");
}

fn assert_full_list(html: &str) {
    let output = cleaned(html);
    assert!(
        output.contains(r#"<h2>註解</h2><ol><li id="feedd-note-1">"#),
        "{html}: {output}"
    );
    assert!(
        output.ends_with(r#"</li><li id="feedd-note-2">two</li></ol>"#),
        "{html}: {output}"
    );
    let page = shown(html);
    assert_eq!(page.matches("<button").count(), 2, "{html}: {page}");
    assert_eq!(page.matches("<div popover").count(), 2, "{html}: {page}");
}

#[test]
fn an_article_ending_in_an_unclosed_element_keeps_the_list() {
    let two = annotation("b", "two");
    for tail in [
        "<script>x",
        "<textarea>x",
        "<table><tr><td>x",
        "<details>x",
        r#"<a href="/x">x"#,
    ] {
        assert_full_list(&format!("{ONE}{two}{tail}"));
    }
}

#[test]
fn broken_markup_in_a_note_stays_in_that_note() {
    let two = annotation("b", "two");
    for note in [
        "<table><tr><td>x",
        "<b>x",
        r#"<a href="/x">x"#,
        "x</li></ol>y",
    ] {
        assert_full_list(&format!("{}{two}", annotation("a", note)));
    }
}

#[test]
fn a_page_keeps_the_sentence_in_one_paragraph_with_button_popover_and_list() {
    let html = format!(
        "<p>before {} after.</p>",
        annotation("phrase", "<p>the note</p>")
    );
    let page = shown(&html);
    let button = r#"<button type="button" popovertarget="note-7-1"><span class="visually-hidden">註腳 </span>1</button>"#;
    let sentence = format!("<p>before phrase<sup>{button}</sup> after.</p>");
    assert!(page.contains(&sentence), "{page}");
    assert!(
        page.contains("<h2>註解</h2><ol><li><p>the note</p></li></ol>"),
        "{page}"
    );
    assert!(
        page.contains(r#"<div popover="" id="note-7-1"><p>the note</p></div>"#),
        "{page}"
    );
}

#[test]
fn hostile_markup_in_phrase_and_note_is_cleaned() {
    let hostile = r#"x<script>alert(1)</script><a href="javascript:alert(2)" onclick="alert(3)">y</a><iframe src="https://evil.example/"></iframe>"#;
    let page = shown(&annotation(hostile, hostile));
    for forbidden in [
        "alert",
        "javascript:",
        "onclick",
        "<script",
        "<iframe",
        "evil",
    ] {
        assert!(!page.contains(forbidden), "{forbidden}: {page}");
    }
    assert_eq!(page.matches("<div popover").count(), 1, "{page}");
}

fn sample_annotation(number: usize) -> String {
    format!(
        "<abbr title=\"source {number}a\nsource {number}b\"><span>詞語{number}<span></span></span><div><p>source {number}a\nsource {number}b</p></div></abbr>"
    )
}

#[test]
fn a_full_text_with_eight_annotations_shows_eight_notes() {
    let paragraphs: String = (1..=8)
        .map(|number| {
            format!(
                "<p><span>前文</span>{}<span>與<a href=\"/law\">後文</a></span></p>",
                sample_annotation(number)
            )
        })
        .collect();
    let html = format!(
        r#"<div id="readability-page-1" class="page"><div>{paragraphs}<ul><li>a</li><li>b</li><li>c</li></ul></div></div>"#
    );
    let page = shown(&html);
    assert_eq!(page.matches("<button").count(), 8, "{page}");
    assert_eq!(page.matches("<div popover").count(), 8, "{page}");
    assert!(!page.contains("<abbr"), "{page}");
    let popovers = page.find("<div popover").unwrap();
    let article = &page[..popovers];
    let list = article.split_once("<h2>註解</h2>").unwrap().1;
    assert_eq!(list.matches("<li").count(), 8, "{list}");
    assert_eq!(article.matches("<li").count(), 11, "{article}");
    assert!(list.contains("source 8a<br>source 8b"), "{list}");
}

#[test]
fn deeply_nested_and_unclosed_elements_take_linear_time() {
    let inputs = [
        "<abbr><span><div>".repeat(DEEP),
        "<abbr><span>".repeat(DEEP) + &"</span><div>n</div></abbr>".repeat(DEEP),
        "<abbr><span>x</span><div>".repeat(DEEP) + &"</div></abbr>".repeat(DEEP),
        "<abbr>".repeat(DEEP) + &"</abbr>".repeat(DEEP),
        format!("<abbr>{}", "<span><div>".repeat(DEEP)),
    ];
    for (row, html) in inputs.iter().enumerate() {
        let started = Instant::now();
        extract(html, Some(&base()));
        let elapsed = started.elapsed();
        assert!(elapsed < LINEAR_LIMIT, "input {row}: {elapsed:?}");
    }
}
