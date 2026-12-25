use crate::query::collapse;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::{RawKind, Rawtext, ScriptData};
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, Tag, TagKind, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer, TokenizerOpts,
};
use std::cell::RefCell;
use std::ops::RangeInclusive;

const MAX_CHARS: usize = 500;
const MIN_WIDTH: usize = 60;
const BLOCK_BREAK: char = '\n';
const TRUNCATION_MARKS: [&str; 2] = ["[…]", "[...]"];
const SKIPPED_ELEMENTS: &[&str] = &[
    "script",
    "style",
    "figure",
    "figcaption",
    "pre",
    "table",
    "iframe",
    "svg",
    "noscript",
];
const UNSEARCHED_ELEMENTS: &[&str] = &["script", "style", "iframe", "noscript", "svg"];
const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "caption",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];
const WIDE_CHARS: &[RangeInclusive<char>] = &[
    '\u{1100}'..='\u{115F}',
    '\u{2E80}'..='\u{303E}',
    '\u{3041}'..='\u{33FF}',
    '\u{3400}'..='\u{4DBF}',
    '\u{4E00}'..='\u{9FFF}',
    '\u{A000}'..='\u{A4CF}',
    '\u{AC00}'..='\u{D7A3}',
    '\u{F900}'..='\u{FAFF}',
    '\u{FE30}'..='\u{FE4F}',
    '\u{FF00}'..='\u{FF60}',
    '\u{FFE0}'..='\u{FFE6}',
    '\u{1F300}'..='\u{1F64F}',
    '\u{1F900}'..='\u{1F9FF}',
    '\u{20000}'..='\u{3FFFD}',
];
pub fn excerpt(content: &str, title: &str) -> Option<String> {
    let text = collapse_blocks(&visible_text(content, SKIPPED_ELEMENTS));
    let body = without_title(&text, &collapse(title)).replace(BLOCK_BREAK, " ");
    let body = without_truncation_mark(body.trim());
    (width(body) >= MIN_WIDTH).then(|| shortened(body))
}

pub fn searchable_text(content: &str) -> String {
    collapse(&visible_text(content, UNSEARCHED_ELEMENTS))
}

fn visible_text(content: &str, skipped_elements: &'static [&'static str]) -> String {
    let state = TextState {
        skipped_elements,
        ..TextState::default()
    };
    let sink = TextSink {
        state: RefCell::new(state),
    };
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(content));
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.state.into_inner().text
}

struct TextSink {
    state: RefCell<TextState>,
}

impl TokenSink for TextSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        match token {
            TagToken(tag) => return self.state.borrow_mut().visit(&tag),
            CharacterTokens(text) => self.state.borrow_mut().append(&text),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[derive(Default)]
struct TextState {
    text: String,
    skipped: Vec<String>,
    skipped_elements: &'static [&'static str],
}

impl TextState {
    fn visit(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name: &str = &tag.name;
        if BLOCK_ELEMENTS.contains(&name) {
            self.text.push(BLOCK_BREAK);
        }
        match tag.kind {
            TagKind::StartTag if !tag.self_closing => self.open(name),
            TagKind::StartTag => TokenSinkResult::Continue,
            TagKind::EndTag => self.close(name),
        }
    }

    fn open(&mut self, name: &str) -> TokenSinkResult<()> {
        if self.skipped_elements.contains(&name) {
            self.skipped.push(name.to_owned());
        }
        match raw_kind(name) {
            Some(kind) => TokenSinkResult::RawData(kind),
            None => TokenSinkResult::Continue,
        }
    }

    fn close(&mut self, name: &str) -> TokenSinkResult<()> {
        if let Some(position) = self.skipped.iter().rposition(|open| open == name) {
            self.skipped.truncate(position);
        }
        TokenSinkResult::Continue
    }

    fn append(&mut self, text: &str) {
        if self.skipped.is_empty() {
            let spaced = text
                .chars()
                .map(|c| if c.is_whitespace() { ' ' } else { c });
            self.text.extend(spaced);
        }
    }
}

fn raw_kind(name: &str) -> Option<RawKind> {
    match name {
        "script" => Some(ScriptData),
        "style" | "iframe" | "noscript" => Some(Rawtext),
        _ => None,
    }
}

fn collapse_blocks(text: &str) -> String {
    let blocks: Vec<String> = text
        .split(BLOCK_BREAK)
        .map(collapse)
        .filter(|block| !block.is_empty())
        .collect();
    blocks.join("\n")
}

fn without_title<'a>(text: &'a str, title: &str) -> &'a str {
    match text.strip_prefix(title) {
        Some(rest) if rest.is_empty() || rest.starts_with(BLOCK_BREAK) => rest,
        _ => text,
    }
}

fn without_truncation_mark(text: &str) -> &str {
    TRUNCATION_MARKS
        .iter()
        .find_map(|mark| text.strip_suffix(mark))
        .map_or(text, str::trim_end)
}

fn width(text: &str) -> usize {
    text.chars().map(|c| if is_wide(c) { 2 } else { 1 }).sum()
}

fn is_wide(c: char) -> bool {
    WIDE_CHARS.iter().any(|range| range.contains(&c))
}

fn shortened(text: &str) -> String {
    match text.char_indices().nth(MAX_CHARS) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "This sentence is long enough to be shown as the excerpt of a card on home.";

    fn text_of(content: &str) -> String {
        excerpt(content, "Title").unwrap_or_default()
    }

    fn around(inner: &str) -> String {
        text_of(&format!("<p>{LONG}</p>{inner}<p>end</p>"))
    }

    fn kept() -> String {
        format!("{LONG} end")
    }

    #[test]
    fn skipped_elements_show_nothing() {
        let names = [
            "script",
            "style",
            "figure",
            "figcaption",
            "pre",
            "table",
            "iframe",
            "svg",
            "noscript",
        ];
        for name in names {
            let inner = format!("<{name}>hidden</{name}>");
            assert_eq!(around(&inner), kept(), "{name}");
        }
    }

    #[test]
    fn a_script_with_a_less_than_sign_does_not_swallow_the_text() {
        let content = format!("<script>if (a<b && c) {{ x() }}</script><p>{LONG}</p>");
        assert_eq!(text_of(&content), LONG);
        assert_eq!(text_of(&format!("<script></script><p>{LONG}</p>")), LONG);
    }

    #[test]
    fn raw_text_elements_hide_tags_written_inside_them() {
        for name in ["script", "style", "iframe", "noscript"] {
            let inner = format!("<{name}><!--</{name}>");
            assert_eq!(around(&inner), kept(), "{name}");
        }
    }

    #[test]
    fn a_self_closing_tag_skips_nothing() {
        assert_eq!(around("<svg/>"), kept());
        assert_eq!(around("<script />"), kept());
    }

    #[test]
    fn a_self_closing_raw_text_element_leaks_no_markup() {
        for tag in [
            r#"<iframe src="x"/>"#,
            "<script/>",
            "<style />",
            "<noscript/>",
        ] {
            let content = format!("<p>{LONG}</p>{tag}<p>{LONG}</p>");
            assert_eq!(text_of(&content), format!("{LONG} {LONG}"), "{tag}");
        }
    }

    #[test]
    fn an_unclosed_element_hides_the_rest() {
        assert_eq!(text_of(&format!("<p>{LONG}</p><figure><p>end</p>")), LONG);
    }

    #[test]
    fn an_end_tag_closes_up_to_the_nearest_element_of_its_name() {
        assert_eq!(around("<figure><svg>hidden</figure>"), kept());
        assert_eq!(around("<figure><figure></figure>hidden</figure>"), kept());
        assert_eq!(around("<figure></svg>hidden</figure>"), kept());
    }

    #[test]
    fn only_block_elements_and_br_add_a_space() {
        assert_eq!(around("<br>a<br/>b"), format!("{LONG} a b end"));
        assert_eq!(
            around("<ul><li>a</li><li>b</li></ul>"),
            format!("{LONG} a b end")
        );
        assert_eq!(around("H<sub>2</sub>O"), format!("{LONG} H2O end"));
    }

    #[test]
    fn whitespace_collapses() {
        assert_eq!(
            around(" a \n\t b&nbsp;&nbsp;c "),
            format!("{LONG} a b c end")
        );
    }

    #[test]
    fn entities_are_decoded_and_left_unescaped() {
        let content = format!("<p>&lt;script&gt; &amp; {LONG}</p>");
        assert_eq!(text_of(&content), format!("<script> & {LONG}"));
    }

    #[test]
    fn a_leading_title_is_dropped_when_it_is_a_block_of_its_own() {
        for content in [
            format!("<h1> Big\n News </h1><p>{LONG}</p>"),
            format!("Big News<br>{LONG}"),
        ] {
            assert_eq!(excerpt(&content, "Big  News"), Some(LONG.to_owned()));
        }
        assert_eq!(excerpt("<p>Big News</p>", "Big News"), None);
        let long_title = "t".repeat(60);
        assert_eq!(excerpt(&long_title, &long_title), None);
    }

    #[test]
    fn a_title_that_continues_in_its_block_stays() {
        for content in [
            format!("<p>Rust 1.90 發布，{LONG}</p>"),
            format!("Rust\n1.90 發布，{LONG}"),
            format!("Rust: {LONG}"),
            format!("Rust：{LONG}"),
            format!("Rustaceans, {LONG}"),
        ] {
            let whole = collapse(&content.replace("<p>", "").replace("</p>", ""));
            assert_eq!(excerpt(&content, "Rust"), Some(whole));
        }
    }

    #[test]
    fn a_trailing_truncation_mark_is_dropped() {
        for mark in ["[…]", "[...]", "[&#8230;]", "[&hellip;]"] {
            assert_eq!(text_of(&format!("<p>{LONG} {mark}</p>")), LONG, "{mark}");
        }
        let middle = format!("[…] {LONG}");
        assert_eq!(text_of(&middle), middle);
    }

    #[test]
    fn five_hundred_characters_are_kept_and_more_are_cut() {
        let exact = "字".repeat(500);
        assert_eq!(text_of(&exact), exact);
        assert_eq!(text_of(&"字".repeat(501)), format!("{exact}…"));
        let spaced = format!("{} bc", "a".repeat(499));
        assert_eq!(text_of(&spaced), format!("{}…", "a".repeat(499)));
    }

    #[test]
    fn text_narrower_than_sixty_is_not_shown() {
        assert_eq!(excerpt(&"a".repeat(59), "Title"), None);
        assert!(excerpt(&"a".repeat(60), "Title").is_some());
        assert_eq!(excerpt(&format!("{}a", "字".repeat(29)), "Title"), None);
        assert!(excerpt(&"字".repeat(30), "Title").is_some());
        assert!(excerpt(&"Ａ".repeat(30), "Title").is_some());
        assert!(excerpt(&"한".repeat(30), "Title").is_some());
    }

    #[test]
    fn content_with_only_images_has_no_excerpt() {
        assert_eq!(
            excerpt(r#"<p><img src="a.png" alt="alt"></p>"#, "Title"),
            None
        );
        assert_eq!(excerpt("", ""), None);
    }
}
