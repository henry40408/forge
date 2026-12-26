use crate::raw_text::raw_state;
use html5ever::serialize::{HtmlSerializer, SerializeOpts, Serializer};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, Tag, TagKind, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer, TokenizerOpts,
};
use html5ever::{Attribute, LocalName, QualName, local_name, ns};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use ui::{Lang, Text};
use url::Url;

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];
const BLOCK_ELEMENTS: &[&str] = &[
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "div",
    "dl",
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
    "nav",
    "ol",
    "p",
    "pre",
    "summary",
    "table",
    "ul",
];
const SPOKEN_PREFIX: Text = Text {
    en: "Footnote ",
    zh: "註腳 ",
};

pub(crate) enum Piece {
    Open(OpenTag),
    Close(LocalName),
    Text(String),
}

pub(crate) struct OpenTag {
    pub(crate) name: LocalName,
    attributes: Vec<Attribute>,
}

impl OpenTag {
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| &*attribute.name.local == name)
            .map(|attribute| &*attribute.value)
    }
}

struct Note {
    open: usize,
    close: usize,
}

impl Note {
    fn children(&self) -> Range<usize> {
        self.open + 1..self.close
    }
}

#[derive(Default)]
struct Index {
    targets: HashSet<String>,
    first_with_id: HashMap<String, usize>,
}

#[derive(Default)]
struct Notes {
    list: Vec<Note>,
    by_key: HashMap<String, usize>,
}

impl Notes {
    fn push(&mut self, key: String, note: Note) {
        self.by_key.insert(key, self.list.len());
        self.list.push(note);
    }

    fn opening_at(&self, position: usize) -> Option<&Note> {
        let found = self.list.binary_search_by_key(&position, |note| note.open);
        found.ok().map(|found| &self.list[found])
    }
}

struct Reference {
    note: usize,
    close: usize,
}

struct Document {
    pieces: Vec<Piece>,
    base: Option<Url>,
}

#[derive(Default)]
struct OpenElements {
    positions: Vec<usize>,
    marked: usize,
}

struct Rewritten {
    body: String,
    referenced: Vec<usize>,
    backlinks: HashSet<String>,
}

struct Rewriter<'a> {
    document: &'a Document,
    notes: &'a Notes,
    article_id: i64,
    lang: Lang,
    emitter: Emitter,
    open: OpenElements,
    open_sups: usize,
    numbers: HashMap<usize, usize>,
    referenced: Vec<usize>,
    backlinks: HashSet<String>,
}

pub(crate) struct Emitter {
    serializer: HtmlSerializer<Vec<u8>>,
    keeps_ids: bool,
}

#[derive(Default)]
struct PieceSink {
    pieces: RefCell<Vec<Piece>>,
}

pub(crate) fn attach_popovers_to_clean(
    html: &str,
    base: Option<&Url>,
    article_id: i64,
    lang: Lang,
) -> String {
    let document = Document::new(html, base);
    let notes = document.find_notes(&document.index());
    let rewritten = Rewriter::new(&document, &notes, article_id, lang).run();
    let popovers = render_popovers(&document, &notes, &rewritten, article_id);
    rewritten.body + &popovers
}

fn render_popovers(
    document: &Document,
    notes: &Notes,
    rewritten: &Rewritten,
    article_id: i64,
) -> String {
    rewritten
        .referenced
        .iter()
        .enumerate()
        .map(|(position, &note)| {
            let copy = note_copy(document, &notes.list[note], &rewritten.backlinks);
            popover(article_id, position + 1, &copy)
        })
        .collect()
}

fn popover(article_id: i64, number: usize, content: &str) -> String {
    format!(
        r#"<div popover="" id="{}">{content}</div>"#,
        target_id(article_id, number)
    )
}

fn target_id(article_id: i64, number: usize) -> String {
    format!("note-{article_id}-{number}")
}

fn note_copy(document: &Document, note: &Note, backlinks: &HashSet<String>) -> String {
    let content = copy_children(document, note, backlinks);
    let content = content.trim();
    if has_block_child(&document.pieces[note.children()]) {
        return content.to_owned();
    }
    format!("<p>{content}</p>")
}

fn copy_children(document: &Document, note: &Note, backlinks: &HashSet<String>) -> String {
    let mut emitter = Emitter::new();
    let mut position = note.open + 1;
    while position < note.close {
        position = copy_piece(document, backlinks, &mut emitter, position);
    }
    emitter.finish()
}

fn copy_piece(
    document: &Document,
    backlinks: &HashSet<String>,
    emitter: &mut Emitter,
    position: usize,
) -> usize {
    let is_backlink = |position: usize| document.is_backlink_at(position, backlinks);
    match &document.pieces[position] {
        Piece::Open(_) if is_backlink(position) => document
            .matching_close(position)
            .map_or(position + 1, |close| close + 1),
        Piece::Text(text) if is_backlink(position + 1) => {
            emitter.text(text.trim_end());
            position + 1
        }
        piece => {
            emitter.piece(piece);
            position + 1
        }
    }
}

fn has_block_child(children: &[Piece]) -> bool {
    let mut depth = 0usize;
    for piece in children {
        match piece {
            Piece::Open(tag) if depth == 0 && is_block(&tag.name) => return true,
            Piece::Open(_) => depth += 1,
            Piece::Close(_) => depth = depth.saturating_sub(1),
            Piece::Text(_) => {}
        }
    }
    false
}

fn is_block(name: &LocalName) -> bool {
    let name: &str = name;
    BLOCK_ELEMENTS.contains(&name)
}

fn is_void(name: &LocalName) -> bool {
    let name: &str = name;
    VOID_ELEMENTS.contains(&name)
}

pub(crate) fn tokenize(html: &str) -> Vec<Piece> {
    let tokenizer = Tokenizer::new(PieceSink::default(), TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(html));
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.pieces.into_inner()
}

impl TokenSink for PieceSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        match token {
            TagToken(tag) => return self.push_tag(tag),
            CharacterTokens(text) => self.push_text(&text),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

impl PieceSink {
    fn push_tag(&self, tag: Tag) -> TokenSinkResult<()> {
        let mut pieces = self.pieces.borrow_mut();
        let is_void = is_void(&tag.name);
        match tag.kind {
            TagKind::StartTag => {
                let state = if tag.self_closing {
                    TokenSinkResult::Continue
                } else {
                    raw_state(&tag.name)
                };
                let name = tag.name.clone();
                pieces.push(Piece::Open(OpenTag {
                    name: tag.name,
                    attributes: tag.attrs,
                }));
                if is_void {
                    pieces.push(Piece::Close(name));
                }
                return state;
            }
            TagKind::EndTag if tag.name == local_name!("br") => {
                pieces.push(generated_open("br", &[]));
                pieces.push(generated_close("br"));
            }
            TagKind::EndTag if !is_void => pieces.push(Piece::Close(tag.name)),
            TagKind::EndTag => {}
        }
        TokenSinkResult::Continue
    }

    fn push_text(&self, text: &str) {
        let mut pieces = self.pieces.borrow_mut();
        if let Some(Piece::Text(previous)) = pieces.last_mut() {
            previous.push_str(text);
            return;
        }
        pieces.push(Piece::Text(text.to_owned()));
    }
}

impl Document {
    fn new(html: &str, base: Option<&Url>) -> Self {
        Self {
            pieces: tokenize(html),
            base: base.cloned().map(without_fragment),
        }
    }

    fn link_key(&self, tag: &OpenTag) -> Option<String> {
        if tag.name != local_name!("a") {
            return None;
        }
        same_page_key(tag.attribute("href")?, self.base.as_ref()?)
    }

    fn id_key_at(&self, position: usize) -> Option<String> {
        match &self.pieces[position] {
            Piece::Open(tag) => tag.attribute("id").map(anchor_key),
            _ => None,
        }
    }

    fn is_backlink_at(&self, position: usize, backlinks: &HashSet<String>) -> bool {
        let Some(Piece::Open(tag)) = self.pieces.get(position) else {
            return false;
        };
        self.link_key(tag)
            .is_some_and(|key| backlinks.contains(&key))
    }

    fn matching_close(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (offset, piece) in self.pieces[open..].iter().enumerate() {
            match piece {
                Piece::Open(_) => depth += 1,
                Piece::Close(_) if depth == 1 => return Some(open + offset),
                Piece::Close(_) => depth -= 1,
                Piece::Text(_) => {}
            }
        }
        None
    }

    fn text_within(&self, range: Range<usize>) -> String {
        self.pieces[range]
            .iter()
            .filter_map(|piece| match piece {
                Piece::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn index(&self) -> Index {
        let mut index = Index::default();
        for (position, piece) in self.pieces.iter().enumerate() {
            let Piece::Open(tag) = piece else { continue };
            index.targets.extend(self.link_key(tag));
            if let Some(id) = tag.attribute("id") {
                index
                    .first_with_id
                    .entry(anchor_key(id))
                    .or_insert(position);
            }
        }
        index
    }

    fn find_notes(&self, index: &Index) -> Notes {
        let mut notes = Notes::default();
        let mut position = 0;
        while position < self.pieces.len() {
            position = match self.note_at(position, index) {
                Some((key, note)) => {
                    let after = note.close + 1;
                    notes.push(key, note);
                    after
                }
                None => position + 1,
            };
        }
        notes
    }

    fn note_at(&self, position: usize, index: &Index) -> Option<(String, Note)> {
        let Piece::Open(tag) = &self.pieces[position] else {
            return None;
        };
        if tag.name != local_name!("li") {
            return None;
        }
        let key = anchor_key(tag.attribute("id")?);
        let is_target = index.targets.contains(&key);
        let is_first = index.first_with_id.get(&key) == Some(&position);
        if !is_target || !is_first {
            return None;
        }
        let close = self.matching_close(position)?;
        Some((
            key,
            Note {
                open: position,
                close,
            },
        ))
    }
}

pub(crate) fn without_fragment(mut url: Url) -> Url {
    url.set_fragment(None);
    url
}

fn same_page_key(href: &str, base: &Url) -> Option<String> {
    let url = Url::parse(href).ok()?;
    let fragment = url.fragment().filter(|fragment| !fragment.is_empty())?;
    let key = anchor_key(fragment);
    (without_fragment(url) == *base).then_some(key)
}

fn anchor_key(text: &str) -> String {
    percent_decoded(text).into_owned()
}

fn percent_decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('%') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        let (byte, length) = escaped_byte(&bytes[position..]).unwrap_or((bytes[position], 1));
        decoded.push(byte);
        position += length;
    }
    Cow::Owned(String::from_utf8_lossy(&decoded).into_owned())
}

fn escaped_byte(bytes: &[u8]) -> Option<(u8, usize)> {
    let [b'%', high, low, ..] = bytes else {
        return None;
    };
    let high = (*high as char).to_digit(16)?;
    let low = (*low as char).to_digit(16)?;
    Some(((high * 16 + low) as u8, 3))
}

impl OpenElements {
    fn push(&mut self, position: usize) {
        self.positions.push(position);
    }

    fn pop(&mut self) {
        self.positions.pop();
        self.marked = self.marked.min(self.positions.len());
    }

    fn take_unmarked(&mut self) -> &[usize] {
        let unmarked = &self.positions[self.marked..];
        self.marked = self.positions.len();
        unmarked
    }
}

impl<'a> Rewriter<'a> {
    fn new(document: &'a Document, notes: &'a Notes, article_id: i64, lang: Lang) -> Self {
        Self {
            document,
            notes,
            article_id,
            lang,
            emitter: Emitter::new(),
            open: OpenElements::default(),
            open_sups: 0,
            numbers: HashMap::new(),
            referenced: Vec::new(),
            backlinks: HashSet::new(),
        }
    }

    fn run(mut self) -> Rewritten {
        let mut position = 0;
        while position < self.document.pieces.len() {
            position = self.step(position);
        }
        Rewritten {
            body: self.emitter.finish(),
            referenced: self.referenced,
            backlinks: self.backlinks,
        }
    }

    fn step(&mut self, position: usize) -> usize {
        let document = self.document;
        match &document.pieces[position] {
            Piece::Text(text) => self.emitter.text(text),
            Piece::Close(name) => self.close_element(name),
            Piece::Open(tag) => return self.open_element(position, tag),
        }
        position + 1
    }

    fn open_element(&mut self, position: usize, tag: &OpenTag) -> usize {
        if let Some(note) = self.notes.opening_at(position) {
            self.copy_verbatim(note);
            return note.close + 1;
        }
        if let Some(reference) = self.reference_at(position, tag) {
            self.replace_reference(position, &reference);
            return reference.close + 1;
        }
        self.open.push(position);
        if tag.name == local_name!("sup") {
            self.open_sups += 1;
        }
        self.emitter.open(tag);
        position + 1
    }

    fn close_element(&mut self, name: &LocalName) {
        self.open.pop();
        if *name == local_name!("sup") {
            self.open_sups = self.open_sups.saturating_sub(1);
        }
        self.emitter.close(name);
    }

    fn copy_verbatim(&mut self, note: &Note) {
        let document = self.document;
        for piece in &document.pieces[note.open..=note.close] {
            self.emitter.piece(piece);
        }
    }

    fn reference_at(&self, position: usize, tag: &OpenTag) -> Option<Reference> {
        let note = *self.notes.by_key.get(&self.document.link_key(tag)?)?;
        let close = self.document.matching_close(position)?;
        Some(Reference { note, close })
    }

    fn replace_reference(&mut self, position: usize, reference: &Reference) {
        self.mark_ancestors();
        self.backlinks.extend(self.document.id_key_at(position));
        let number = self.number_of(reference.note);
        let text = self.document.text_within(position + 1..reference.close);
        let label = label_or_number(&text, number);
        let target = target_id(self.article_id, number);
        for piece in button_pieces(&target, &label, self.open_sups == 0, self.lang) {
            self.emitter.piece(&piece);
        }
    }

    fn mark_ancestors(&mut self) {
        for &position in self.open.take_unmarked() {
            self.backlinks.extend(self.document.id_key_at(position));
        }
    }

    fn number_of(&mut self, note: usize) -> usize {
        let referenced = &mut self.referenced;
        *self.numbers.entry(note).or_insert_with(|| {
            referenced.push(note);
            referenced.len()
        })
    }
}

fn label_or_number(text: &str, number: usize) -> String {
    let text = text.trim();
    if text.is_empty() {
        return number.to_string();
    }
    text.to_owned()
}

fn button_pieces(target: &str, label: &str, wrap_in_sup: bool, lang: Lang) -> Vec<Piece> {
    let mut pieces = vec![
        generated_open("button", &[("type", "button"), ("popovertarget", target)]),
        generated_open("span", &[("class", "visually-hidden")]),
        Piece::Text(SPOKEN_PREFIX.get(lang).to_owned()),
        generated_close("span"),
        Piece::Text(label.to_owned()),
        generated_close("button"),
    ];
    if wrap_in_sup {
        pieces.insert(0, generated_open("sup", &[]));
        pieces.push(generated_close("sup"));
    }
    pieces
}

pub(crate) fn generated_open(name: &str, attributes: &[(&str, &str)]) -> Piece {
    let attributes = attributes
        .iter()
        .map(|(name, value)| Attribute {
            name: QualName::new(None, ns!(), LocalName::from(*name)),
            value: StrTendril::from_slice(value),
        })
        .collect();
    Piece::Open(OpenTag {
        name: LocalName::from(name),
        attributes,
    })
}

pub(crate) fn generated_close(name: &str) -> Piece {
    Piece::Close(LocalName::from(name))
}

impl Emitter {
    fn new() -> Self {
        let options = SerializeOpts {
            create_missing_parent: true,
            ..SerializeOpts::default()
        };
        Self {
            serializer: HtmlSerializer::new(Vec::new(), options),
            keeps_ids: false,
        }
    }

    pub(crate) fn keeping_ids() -> Self {
        Self {
            keeps_ids: true,
            ..Self::new()
        }
    }

    pub(crate) fn piece(&mut self, piece: &Piece) {
        match piece {
            Piece::Open(tag) => self.open(tag),
            Piece::Close(name) => self.close(name),
            Piece::Text(text) => self.text(text),
        }
    }

    fn open(&mut self, tag: &OpenTag) {
        let attributes = tag
            .attributes
            .iter()
            .filter(|attribute| self.keeps_ids || attribute.name.local != local_name!("id"))
            .map(|attribute| (&attribute.name, &*attribute.value));
        let _ = self.serializer.start_elem(html_name(&tag.name), attributes);
    }

    fn close(&mut self, name: &LocalName) {
        let _ = self.serializer.end_elem(html_name(name));
    }

    pub(crate) fn text(&mut self, text: &str) {
        let _ = self.serializer.write_text(text);
    }

    pub(crate) fn finish(self) -> String {
        String::from_utf8_lossy(&self.serializer.writer).into_owned()
    }
}

fn html_name(name: &LocalName) -> QualName {
    QualName::new(None, ns!(html), name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ammonia::{Builder, UrlRelative};
    use ui::Lang;

    const ARTICLE_ID: i64 = 7;
    const POST: &str = "https://example.com/post/";
    const NTIETZ: &str = "https://ntietz.com/blog/where-ive-been/?utm_source=atom&utm_medium=feed";
    const NTIETZ_ESCAPED: &str =
        "https://ntietz.com/blog/where-ive-been/?utm_source=atom&amp;utm_medium=feed";
    const DEEP: usize = 50_000;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn clean_with_ids(html: &str, base: &Url) -> String {
        let mut builder = Builder::default();
        builder
            .add_generic_attributes(&["id"])
            .link_rel(None)
            .url_relative(UrlRelative::RewriteWithBase(base.clone()));
        builder.clean(html).to_string()
    }

    fn footnoted_at(base: &str, html: &str) -> String {
        let base = url(base);
        attach_popovers_to_clean(
            &clean_with_ids(html, &base),
            Some(&base),
            ARTICLE_ID,
            Lang::ZhHant,
        )
    }

    fn footnoted(html: &str) -> String {
        footnoted_at(POST, html)
    }

    fn button(number: usize, label: &str) -> String {
        format!(
            r#"<button type="button" popovertarget="note-{ARTICLE_ID}-{number}"><span class="visually-hidden">註腳 </span>{label}</button>"#
        )
    }

    fn superscript_button(number: usize, label: &str) -> String {
        format!("<sup>{}</sup>", button(number, label))
    }

    fn popover_of(number: usize, content: &str) -> String {
        format!(r#"<div popover="" id="note-{ARTICLE_ID}-{number}">{content}</div>"#)
    }

    fn popovers(output: &str) -> usize {
        output.matches("<div popover").count()
    }

    fn buttons(output: &str) -> usize {
        output.matches("<button").count()
    }

    fn without_generated_ids(output: &str) -> String {
        (1..=9).fold(output.to_owned(), |text, number| {
            text.replace(&format!(r#" id="note-{ARTICLE_ID}-{number}""#), "")
        })
    }

    #[test]
    fn ntietz_notes_become_a_popover_and_keep_the_end_list() {
        let output = footnoted_at(
            NTIETZ,
            concat!(
                r##"<p>I was at 6 or 7 on the pain scale<sup class="footnote-reference" id="fr-pain-scale-1"><a href="#fn-pain-scale">[1]</a></sup>.</p>"##,
                "\n<hr><ol class=\"footnotes-list\">\n",
                r##"<li id="fn-pain-scale">"##,
                "\n<p>If you're wondering, I think <a href=\"https://myhealth.alberta.ca/Health/pages/conditions.aspx?hwid=stp1310\">this one</a> is the clearest. ",
                r##"<a href="#fr-pain-scale-1">↩</a></p>"##,
                "\n</li>\n</ol>",
            ),
        );
        let link = r#"<a href="https://myhealth.alberta.ca/Health/pages/conditions.aspx?hwid=stp1310">this one</a>"#;
        let expected = format!(
            concat!(
                "<p>I was at 6 or 7 on the pain scale<sup>{button}</sup>.</p>",
                "\n<hr><ol>\n<li>\n<p>If you're wondering, I think {link} is the clearest. ",
                r#"<a href="{base}#fr-pain-scale-1">↩</a></p>"#,
                "\n</li>\n</ol>{popover}",
            ),
            button = button(1, "[1]"),
            link = link,
            base = NTIETZ_ESCAPED,
            popover = popover_of(
                1,
                &format!("<p>If you're wondering, I think {link} is the clearest.</p>")
            ),
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn dan_luu_text_and_paragraph_notes_drop_return_links_and_spacing() {
        let output = footnoted_at(
            "https://danluu.com/googlebot-monopoly/",
            concat!(
                r##"<p>found at Bell Labs<sup class="footnote-ref" id="fnref:A"><a rel="footnote" href="#fn:A">1</a></sup>, e.g., this.</p>"##,
                r##"<p>accidentally<sup class="footnote-ref" id="fnref:2"><a rel="footnote" href="#fn:2">2</a></sup> ban.</p>"##,
                "\n<div class=\"footnotes\">\n\n<hr />\n\n<ol>\n",
                "<li id=\"fn:A\">At least until this page gets indexed.\n ",
                r##"<a class="footnote-return" href="#fnref:A"><sup>[return]</sup></a></li>"##,
                "\n<li id=\"fn:2\"><p>I don't object.</p>\n\n<p>Second paragraph.",
                r##"<a class="footnote-return" href="#fnref:2"><sup>[return]</sup></a></p></li>"##,
                "\n</ol>\n</div>",
            ),
        );
        let base = "https://danluu.com/googlebot-monopoly/";
        let expected = format!(
            concat!(
                "<p>found at Bell Labs<sup>{one}</sup>, e.g., this.</p>",
                "<p>accidentally<sup>{two}</sup> ban.</p>",
                "\n<div>\n\n<hr>\n\n<ol>\n",
                "<li>At least until this page gets indexed.\n ",
                r#"<a href="{base}#fnref:A"><sup>[return]</sup></a></li>"#,
                "\n<li><p>I don't object.</p>\n\n<p>Second paragraph.",
                r#"<a href="{base}#fnref:2"><sup>[return]</sup></a></p></li>"#,
                "\n</ol>\n</div>{first}{second}",
            ),
            one = button(1, "1"),
            two = button(2, "2"),
            base = base,
            first = popover_of(1, "<p>At least until this page gets indexed.</p>"),
            second = popover_of(2, "<p>I don't object.</p>\n\n<p>Second paragraph.</p>"),
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn jekyll_note_drops_the_space_before_its_backlink() {
        let output = footnoted_at(
            "https://blog.yossarian.net/2026/08/31/Introducing-vulnbrocards-com",
            concat!(
                r##"<p>link rot<sup id="fnref:blog"><a href="#fn:blog" class="footnote" rel="footnote" role="doc-noteref">1</a></sup>.</p>"##,
                "\n<hr />\n<div class=\"footnotes\" role=\"doc-endnotes\">\n  <ol>\n    <li id=\"fn:blog\">\n",
                "      <p>My blog’s URLs should be very stable, but a separate domain and site\n     should be even more so. ",
                r##"<a href="#fnref:blog" class="reversefootnote" role="doc-backlink">&#8617;</a></p>"##,
                "\n    </li>\n  </ol>\n</div>",
            ),
        );
        let copy = popover_of(
            1,
            "<p>My blog’s URLs should be very stable, but a separate domain and site\n     should be even more so.</p>",
        );
        assert!(output.starts_with(&format!("<p>link rot<sup>{}</sup>.</p>", button(1, "1"))));
        assert!(output.ends_with(&copy), "{output}");
        assert_eq!(output.matches("fnref:blog").count(), 1);
    }

    #[test]
    fn hugo_note_with_absolute_href_and_title_becomes_a_popover() {
        let base = "https://shkspr.mobi/blog/2026/12/book-review/";
        let output = footnoted_at(
            base,
            &format!(
                concat!(
                    r#"<p>witticisms<sup id="fnref:fnfn"><a href="{base}#fn:fnfn" class="footnote-ref" title="And, indeed." role="doc-noteref">0</a></sup>.</p>"#,
                    "\n<div class=\"footnotes\" role=\"doc-endnotes\">\n<hr aria-label=\"Footnotes\">\n<ol start=\"0\">\n\n",
                    r#"<li id="fn:fnfn">"#,
                    "\n<p>And, indeed, a healthy appreciation for the humble footnote.&nbsp;",
                    r#"<a href="{base}#fnref:fnfn" class="footnote-backref" role="doc-backlink">↩︎</a></p>"#,
                    "\n</li>\n\n</ol>\n</div>",
                ),
                base = base
            ),
        );
        assert!(output.starts_with(&format!("<p>witticisms<sup>{}</sup>.</p>", button(1, "0"))));
        assert!(output.contains(r#"<ol start="0">"#));
        assert!(output.ends_with(&popover_of(
            1,
            "<p>And, indeed, a healthy appreciation for the humble footnote.</p>"
        )));
    }

    #[test]
    fn ken_shirriff_span_reference_gets_a_superscript_and_the_nbsp_goes() {
        let base = "http://www.righto.com/2026/12/intel-8087-logarithm-microcode.html";
        let output = footnoted_at(
            base,
            concat!(
                r##"<p>by a factor of 100.<span id="fnref:speedup"><a class="ref" href="#fn:speedup">1</a></span></p>"##,
                "\n<div class=\"footnote\">\n<ol>\n<li id=\"fn:speedup\">\n<p>Intel's documentation provides a comparison, so logarithm should be similar.&#160;",
                r##"<a class="footnote-backref" href="#fnref:speedup" title="Jump back to footnote 1 in the text">&#8617;</a></p>"##,
                "\n</li>\n</ol>\n</div>",
            ),
        );
        assert!(output.starts_with(&format!(
            "<p>by a factor of 100.<span>{}</span></p>",
            superscript_button(1, "1")
        )));
        assert!(output.ends_with(&popover_of(
            1,
            "<p>Intel's documentation provides a comparison, so logarithm should be similar.</p>"
        )));
        assert_eq!(output.matches("fnref:speedup").count(), 1);
    }

    #[test]
    fn pandoc_reference_with_inner_superscript_has_no_superscript_in_the_button() {
        let base = "https://wickstrom.tech/2024-05-23-python-312.html";
        let output = footnoted_at(
            base,
            concat!(
                r##"<p>in Python.<a href="#fn1" class="footnote-ref" id="fnref1" role="doc-noteref"><sup>1</sup></a> The <code>eval</code> function.</p>"##,
                "<section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\" role=\"doc-endnotes\"> <hr /> <ol> ",
                r##"<li id="fn1"><p>See <a href="https://eli.thegreenplace.net/">On Recursion</a> for more.<a href="#fnref1" class="footnote-back" role="doc-backlink">↩︎</a></p></li>"##,
                " </ol> </section>",
            ),
        );
        let expected_start = format!(
            "<p>in Python.{} The <code>eval</code> function.</p>",
            superscript_button(1, "1")
        );
        assert!(output.starts_with(&expected_start), "{output}");
        assert!(!output.contains("<sup><sup>"));
        assert!(!output.contains("<button type=\"button\" popovertarget=\"note-7-1\"><sup>"));
        assert!(output.ends_with(&popover_of(
            1,
            r#"<p>See <a href="https://eli.thegreenplace.net/">On Recursion</a> for more.</p>"#
        )));
    }

    #[test]
    fn every_button_has_the_same_shape() {
        let output = footnoted(concat!(
            r##"<p>a<sup><a href="#n1">one</a></sup> b<a href="#n2"> two </a> c<span><a href="#n1">three</a></span></p>"##,
            r#"<ol><li id="n1">first</li><li id="n2">second</li></ol>"#,
        ));
        assert_eq!(buttons(&output), 3);
        for expected in [
            superscript_button(1, "one"),
            superscript_button(2, "two"),
            superscript_button(1, "three"),
        ] {
            assert!(output.contains(&expected), "{expected} in {output}");
        }
    }

    #[test]
    fn superscript_wraps_only_when_none_is_open() {
        let output = footnoted(concat!(
            r##"<p>a<sup><a href="#n">1</a></sup> b<sup><span><a href="#n">2</a></span></sup> c<a href="#n">3</a></p>"##,
            r#"<ol><li id="n">note</li></ol>"#,
        ));
        let expected = format!(
            "<p>a<sup>{}</sup> b<sup><span>{}</span></sup> c<sup>{}</sup></p>",
            button(1, "1"),
            button(1, "2"),
            button(1, "3"),
        );
        assert!(output.starts_with(&expected), "{output}");
        assert!(!output.contains("<sup><sup>"));
    }

    #[test]
    fn empty_reference_text_becomes_the_note_number() {
        let output = footnoted(concat!(
            r##"<p>a<a href="#n2"></a> b<a href="#n1">  </a></p>"##,
            r#"<ol><li id="n1">first</li><li id="n2">second</li></ol>"#,
        ));
        assert!(output.contains(&superscript_button(1, "1")));
        assert!(output.contains(&superscript_button(2, "2")));
    }

    #[test]
    fn references_to_one_note_share_one_popover_numbered_by_first_reference() {
        let output = footnoted(concat!(
            r##"<p><a href="#b">x</a> <a href="#a">y</a> <a href="#b">z</a></p>"##,
            r#"<ol><li id="a">note a</li><li id="b">note b</li></ol>"#,
        ));
        let expected_start = format!(
            "<p><sup>{}</sup> <sup>{}</sup> <sup>{}</sup></p>",
            button(1, "x"),
            button(2, "y"),
            button(1, "z"),
        );
        assert!(output.starts_with(&expected_start), "{output}");
        assert_eq!(popovers(&output), 2);
        assert!(output.ends_with(&format!(
            "{}{}",
            popover_of(1, "<p>note b</p>"),
            popover_of(2, "<p>note a</p>")
        )));
    }

    #[test]
    fn unreferenced_notes_get_no_popover() {
        let output = footnoted(concat!(
            r##"<p><a href="#a">x</a></p>"##,
            r##"<ol><li id="a">note a</li><li id="b">note b <a href="#a">back</a></li></ol>"##,
        ));
        assert_eq!(popovers(&output), 1);
        assert!(!output.contains("<p>note b"));
    }

    #[test]
    fn backlink_to_a_wrapping_element_is_dropped_but_other_links_stay() {
        let output = footnoted(concat!(
            r##"<p>a<span id="ref"><a href="#n">1</a></span></p>"##,
            r##"<ol><li id="n">see <a href="https://other.example/">this</a> <a href="#ref">↩</a></li></ol>"##,
        ));
        assert!(output.ends_with(&popover_of(
            1,
            r#"<p>see <a href="https://other.example/">this</a></p>"#
        )));
        assert!(output.contains(&format!(r#"<a href="{POST}#ref">↩</a></li>"#)));
    }

    #[test]
    fn backlink_to_the_reference_itself_is_dropped() {
        let output = footnoted(concat!(
            r##"<p>a<a id="r1" href="#n">1</a></p>"##,
            r##"<ol><li id="n">text <a href="#r1">↩</a></li></ol>"##,
        ));
        assert!(output.ends_with(&popover_of(1, "<p>text</p>")));
    }

    #[test]
    fn bare_text_note_is_wrapped_in_a_paragraph() {
        let output = footnoted(concat!(
            r##"<p><a href="#n">1</a></p>"##,
            "<ol><li id=\"n\">\n  plain <code>code</code> and <em>emphasis</em>\n</li></ol>",
        ));
        assert!(output.ends_with(&popover_of(
            1,
            "<p>plain <code>code</code> and <em>emphasis</em></p>"
        )));
    }

    #[test]
    fn note_made_of_an_aside_is_copied_without_an_empty_paragraph() {
        let output = footnoted(concat!(
            r##"<p><a href="#n">1</a></p>"##,
            "<ol><li id=\"n\"><aside>side note</aside></li></ol>",
        ));
        assert!(output.ends_with(&popover_of(1, "<aside>side note</aside>")));
        assert!(!output.contains("<p></p>"));
    }

    #[test]
    fn note_with_block_children_and_images_is_copied_without_a_wrapper() {
        let content = concat!(
            "<p>one</p><pre><code>let x = 1;</code></pre>",
            "<blockquote><p>quoted</p></blockquote>",
            r#"<img src="https://example.com/a.png" alt="pic">"#,
        );
        let output = footnoted(&format!(
            r##"<p><a href="#n">1</a></p><ol><li id="n">{content}</li></ol>"##
        ));
        assert!(output.ends_with(&popover_of(1, content)), "{output}");
    }

    #[test]
    fn nested_note_is_copied_inside_the_outer_note_only() {
        let output = footnoted(concat!(
            r##"<p>x<a href="#a">1</a></p>"##,
            r##"<ol><li id="a">outer <a href="#b">inner ref</a><ol><li id="b">inner note <a href="#a">up</a></li></ol></li></ol>"##,
        ));
        let inner_ref = format!(r#"<a href="{POST}#b">inner ref</a>"#);
        let copy =
            format!(r#"outer {inner_ref}<ol><li>inner note <a href="{POST}#a">up</a></li></ol>"#);
        assert_eq!(popovers(&output), 1);
        assert_eq!(buttons(&output), 1);
        assert_eq!(output.matches(&inner_ref).count(), 2);
        assert!(output.ends_with(&popover_of(1, &copy)), "{output}");
    }

    #[test]
    fn reference_inside_a_note_stays_a_link_and_creates_no_popover() {
        let output = footnoted(concat!(
            r##"<p><a href="#a">1</a></p>"##,
            r##"<ol><li id="a">first <a href="#b">see two</a></li><li id="b">second</li></ol>"##,
        ));
        assert_eq!(popovers(&output), 1);
        assert_eq!(buttons(&output), 1);
        assert_eq!(output.matches(r#"">see two</a>"#).count(), 2);
    }

    #[test]
    fn links_that_are_not_footnote_references_stay_unchanged() {
        let input = concat!(
            r##"<h2 id="intro">Intro</h2><p><a href="#intro">top</a> <a href="#missing">gone</a> "##,
            r##"<a href="https://other.example/post/#n">elsewhere</a> <a href="#">bare</a></p>"##,
            r##"<ol><li id="n">not a target of this page</li></ol>"##,
        );
        let output = footnoted(input);
        let expected = format!(
            concat!(
                r##"<h2>Intro</h2><p><a href="{post}#intro">top</a> <a href="{post}#missing">gone</a> "##,
                r##"<a href="https://other.example/post/#n">elsewhere</a> <a href="{post}#">bare</a></p>"##,
                "<ol><li>not a target of this page</li></ol>",
            ),
            post = POST
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn a_duplicate_id_after_the_first_is_not_a_note() {
        let output = footnoted(concat!(
            r##"<p><a href="#n">1</a></p><p id="n">heading-like</p>"##,
            r##"<ol><li id="n">later</li></ol>"##,
        ));
        assert_eq!(popovers(&output), 0);
        assert_eq!(buttons(&output), 0);
    }

    #[test]
    fn no_feed_id_survives_when_nothing_is_recognized() {
        let output = footnoted(
            r#"<div id="note-7-1"><p id="x">text</p><span id="top"><a id="y" href="https://other.example/">z</a></span></div>"#,
        );
        assert!(!output.contains("id="), "{output}");
        assert!(output.contains("text"));
    }

    #[test]
    fn only_generated_note_ids_survive_when_notes_are_recognized() {
        let output = footnoted(concat!(
            r##"<div id="note-7-1"><p id="x"><sup id="r"><a id="y" href="#n">1</a></sup></p></div>"##,
            r##"<ol id="list"><li id="n"><span id="inside">text</span> <a href="#r">↩</a></li></ol>"##,
        ));
        assert!(output.ends_with(&popover_of(1, "<p><span>text</span></p>")));
        let stripped = without_generated_ids(&output);
        assert!(!stripped.contains("id="), "{stripped}");
    }

    #[test]
    fn unrecognized_article_round_trips_byte_for_byte() {
        let html = concat!(
            r#"<p>Tom &amp; Jerry&nbsp;said &lt;hi&gt; to "you" 'now'</p>"#,
            r#"<p>line<br>break<hr><img src="https://example.com/a.png?x=1&amp;y=2" alt="a &quot;b&quot;"></p>"#,
            r#"<pre>  keep\n  space</pre><table><tbody><tr><td>cell</td></tr></tbody></table>"#,
            r#"<ul><li><a href="https://example.com/x?a=1&amp;b=2">link</a></li></ul><p>日本語 註腳</p>"#,
        );
        let base = url(POST);
        let cleaned = clean_with_ids(html, &base);
        assert_eq!(
            attach_popovers_to_clean(&cleaned, Some(&base), ARTICLE_ID, Lang::ZhHant),
            cleaned
        );
    }

    #[test]
    fn without_a_base_nothing_is_recognized_and_ids_still_go() {
        let html = r##"<p id="a"><a href="https://example.com/post/#n">1</a></p><ol><li id="n">note</li></ol>"##;
        let output = attach_popovers_to_clean(html, None, ARTICLE_ID, Lang::ZhHant);
        assert_eq!(
            output,
            r#"<p><a href="https://example.com/post/#n">1</a></p><ol><li>note</li></ol>"#
        );
    }

    #[test]
    fn unbalanced_end_tags_do_not_panic() {
        let output = attach_popovers_to_clean(
            "</p></div><p>x</span></p></p>",
            None,
            ARTICLE_ID,
            Lang::ZhHant,
        );
        assert!(output.contains("x"));
    }

    #[test]
    fn cjk_id_matches_a_raw_href_that_the_url_crate_percent_encodes() {
        let html = concat!(
            r##"<p>字<sup id="fnref:註1"><a href="#fn:註1">1</a></sup></p>"##,
            r##"<ol><li id="fn:註1">註腳內容 <a href="#fnref:註1">↩</a></li></ol>"##,
        );
        let base = url(POST);
        assert!(clean_with_ids(html, &base).contains("%E8%A8%BB1"));
        let output = footnoted(html);
        assert!(output.starts_with(&format!("<p>字<sup>{}</sup></p>", button(1, "1"))));
        assert!(
            output.ends_with(&popover_of(1, "<p>註腳內容</p>")),
            "{output}"
        );
    }

    #[test]
    fn cjk_id_matches_an_already_encoded_href() {
        let output = footnoted(concat!(
            r##"<p><a href="#fn:%E8%A8%BB1">1</a></p>"##,
            r##"<ol><li id="fn:註1">內容</li></ol>"##,
        ));
        assert_eq!(buttons(&output), 1);
        assert!(output.ends_with(&popover_of(1, "<p>內容</p>")));
    }

    #[test]
    fn id_containing_an_escape_sequence_matches_its_own_link() {
        let output = footnoted(concat!(
            r##"<p><a href="#a%20b">1</a></p>"##,
            r##"<ol><li id="a%20b">內容</li></ol>"##,
        ));
        assert_eq!(buttons(&output), 1);
    }

    #[test]
    fn percent_decoding_handles_valid_invalid_and_truncated_escapes() {
        assert_eq!(percent_decoded("plain"), "plain");
        assert_eq!(percent_decoded("a%2Fb%2f"), "a/b/");
        assert_eq!(percent_decoded("%E8%A8%BB"), "註");
        assert_eq!(percent_decoded("100%"), "100%");
        assert_eq!(percent_decoded("%zz%4"), "%zz%4");
        assert_eq!(percent_decoded("%E8%A8"), "\u{fffd}");
    }

    fn nested_notes_input(depth: usize) -> String {
        let mut input = String::from(r#"<p><a href="https://a.b/#n0">x</a></p>"#);
        for level in 0..depth {
            input.push_str(&format!(
                r#"<ol><li id="n{level}"><a href="https://a.b/#n{}">y</a>"#,
                level + 1
            ));
        }
        input.push_str(&"</li></ol>".repeat(depth));
        input
    }

    #[test]
    fn nested_notes_copy_only_the_outermost() {
        let input = nested_notes_input(DEEP);
        let output =
            attach_popovers_to_clean(&input, Some(&url("https://a.b/")), ARTICLE_ID, Lang::ZhHant);
        assert_eq!(popovers(&output), 1);
        assert_eq!(buttons(&output), 1);
        assert_eq!(output.matches("<a href").count(), 2 * DEEP);
        assert!(output.len() <= 2 * input.len() + 200);
    }

    #[test]
    fn only_the_outermost_of_nested_notes_is_recorded() {
        let document = Document::new(&nested_notes_input(DEEP), Some(&url("https://a.b/")));
        let notes = document.find_notes(&document.index());
        assert_eq!(notes.list.len(), 1);
        assert_eq!(notes.by_key.len(), 1);
    }

    #[test]
    fn deep_chain_of_ids_keeps_output_within_the_size_bound() {
        let mut input = String::new();
        for level in 0..DEEP {
            input.push_str(&format!(r#"<span id="s{level}">"#));
        }
        input.push_str(&r#"<a href="https://a.b/#n">1</a>"#.repeat(DEEP));
        input.push_str(&"</span>".repeat(DEEP));
        input.push_str(r#"<ol><li id="n">note</li></ol>"#);
        let output =
            attach_popovers_to_clean(&input, Some(&url("https://a.b/")), ARTICLE_ID, Lang::ZhHant);
        assert_eq!(buttons(&output), DEEP);
        assert_eq!(popovers(&output), 1);
        assert!(!output.contains(r#"id="s"#));
        assert!(output.len() <= 2 * input.len() + 200 * DEEP);
    }

    #[test]
    fn deep_ancestors_are_marked_once() {
        let mut open = OpenElements::default();
        let mut visited = 0;
        for position in 0..DEEP {
            open.push(position);
            visited += open.take_unmarked().len();
            visited += open.take_unmarked().len();
        }
        assert_eq!(visited, DEEP);
    }

    #[test]
    fn popped_elements_leave_only_unmarked_entries_to_visit() {
        let mut open = OpenElements::default();
        open.push(1);
        open.push(2);
        assert_eq!(open.take_unmarked(), [1, 2]);
        open.pop();
        open.push(3);
        assert_eq!(open.take_unmarked(), [3]);
        open.pop();
        open.pop();
        open.push(4);
        assert_eq!(open.take_unmarked(), [4]);
    }
}
