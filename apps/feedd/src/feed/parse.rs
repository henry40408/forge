use super::FeedError;
use super::ParsedEntry;
use super::ParsedFeed;
use super::date::parse_date;
use crate::url_input::absolute_http_url;
use quick_xml::escape::{escape, resolve_predefined_entity};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::borrow::Cow;
use url::Url;

const MAX_ENTRIES: usize = 500;
const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Link,
    Id,
    Date,
    Updated,
    Content,
    Summary,
    Icon,
}

#[derive(Default)]
struct Raw {
    title: Option<String>,
    link: Option<String>,
    id: Option<String>,
    date: Option<String>,
    updated: Option<String>,
    content: Option<String>,
    summary: Option<String>,
    icon: Option<String>,
    xml_base: Option<String>,
}

impl Raw {
    fn slot(&mut self, field: Field) -> &mut Option<String> {
        match field {
            Field::Title => &mut self.title,
            Field::Link => &mut self.link,
            Field::Id => &mut self.id,
            Field::Date => &mut self.date,
            Field::Updated => &mut self.updated,
            Field::Content => &mut self.content,
            Field::Summary => &mut self.summary,
            Field::Icon => &mut self.icon,
        }
    }
}

struct Capture {
    field: Field,
    escape: bool,
    depth: usize,
    text: String,
}

#[derive(Default)]
struct Parser {
    seen_root: bool,
    root_base: Option<String>,
    stack: Vec<String>,
    feed: Raw,
    entries: Vec<Raw>,
    entry_depth: Option<usize>,
    capture: Option<Capture>,
}

pub fn parse_feed(xml: &str, feed_url: &Url) -> Result<ParsedFeed, FeedError> {
    let mut reader = Reader::from_str(xml);
    let mut parser = Parser::default();
    loop {
        let event = reader.read_event().map_err(|_| FeedError::InvalidXml)?;
        match event {
            Event::Eof => return parser.finish(feed_url),
            Event::Start(tag) => parser.start(&mut reader, &tag)?,
            Event::Empty(tag) => parser.empty(&tag)?,
            Event::End(_) => parser.end(),
            Event::Text(text) => parser.text(&text.xml10_content()),
            Event::CData(text) => parser.text(&text.xml10_content()),
            Event::GeneralRef(reference) => parser.text(&resolve_reference(&reference)),
            _ => {}
        }
    }
}

impl Parser {
    fn start(&mut self, reader: &mut Reader<&[u8]>, tag: &BytesStart) -> Result<(), FeedError> {
        let name = local_name(tag);
        self.check_root(&name, tag)?;
        let field = self.field_for(&name);
        self.offer_link(field, tag);
        match field {
            Some(field @ (Field::Content | Field::Summary)) if is_xhtml(tag) => {
                self.store_xhtml(reader, field, tag)
            }
            _ => self.open(name, field, tag),
        }
    }

    fn empty(&mut self, tag: &BytesStart) -> Result<(), FeedError> {
        let name = local_name(tag);
        self.check_root(&name, tag)?;
        let field = self.field_for(&name);
        self.offer_link(field, tag);
        Ok(())
    }

    fn end(&mut self) {
        if self.entry_depth == Some(self.stack.len()) {
            self.entry_depth = None;
        }
        if self
            .capture
            .as_ref()
            .is_some_and(|c| c.depth == self.stack.len())
        {
            self.finish_capture();
        }
        self.stack.pop();
    }

    fn text(&mut self, text: &str) {
        if let Some(capture) = self.capture.as_mut() {
            capture.text.push_str(text);
        }
    }

    fn check_root(&mut self, name: &str, tag: &BytesStart) -> Result<(), FeedError> {
        if self.seen_root {
            return Ok(());
        }
        if !matches!(name, "rss" | "RDF" | "feed" | "entry") {
            return Err(FeedError::NotFeed);
        }
        self.seen_root = true;
        self.root_base = attribute(tag, "xml:base");
        Ok(())
    }

    fn open(
        &mut self,
        name: String,
        field: Option<Field>,
        tag: &BytesStart,
    ) -> Result<(), FeedError> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(FeedError::InvalidXml);
        }
        let opens_entry = self.entry_depth.is_none() && is_entry(&name);
        let escape = escapes(&name, field, attribute(tag, "type").as_deref());
        self.stack.push(name);
        if opens_entry {
            self.open_entry(tag);
        }
        if let Some(field) = field {
            let depth = self.stack.len();
            self.capture = Some(Capture {
                field,
                escape,
                depth,
                text: String::new(),
            });
        }
        Ok(())
    }

    fn open_entry(&mut self, tag: &BytesStart) {
        self.entries.push(Raw {
            xml_base: attribute(tag, "xml:base"),
            ..Raw::default()
        });
        self.entry_depth = Some(self.stack.len());
    }

    fn store_xhtml(
        &mut self,
        reader: &mut Reader<&[u8]>,
        field: Field,
        tag: &BytesStart,
    ) -> Result<(), FeedError> {
        let markup = reader
            .read_text(tag.name())
            .map_err(|_| FeedError::InvalidXml)?;
        self.store(field, markup.xml10_content().into_owned());
        Ok(())
    }

    fn offer_link(&mut self, field: Option<Field>, tag: &BytesStart) {
        if field != Some(Field::Link) {
            return;
        }
        let rel = attribute(tag, "rel");
        if rel.as_deref().is_some_and(|rel| rel != "alternate") {
            return;
        }
        if let Some(href) = attribute(tag, "href") {
            self.store(Field::Link, href);
        }
    }

    fn finish_capture(&mut self) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        let text = if capture.escape {
            escape(&capture.text).into_owned()
        } else {
            capture.text
        };
        self.store(capture.field, text);
    }

    fn store(&mut self, field: Field, value: String) {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return;
        }
        self.current()
            .slot(field)
            .get_or_insert_with(|| trimmed.to_owned());
    }

    fn current(&mut self) -> &mut Raw {
        match (self.entry_depth, self.entries.last_mut()) {
            (Some(_), Some(entry)) => entry,
            _ => &mut self.feed,
        }
    }

    fn field_for(&self, name: &str) -> Option<Field> {
        let parent = self.stack.last().map(String::as_str);
        match self.entry_depth {
            Some(_) if matches!(parent, Some("item" | "entry")) => entry_field(name),
            Some(_) => None,
            None => feed_field(parent, name),
        }
    }

    fn finish(self, feed_url: &Url) -> Result<ParsedFeed, FeedError> {
        if !self.seen_root {
            return Err(FeedError::NotFeed);
        }
        if !self.stack.is_empty() {
            return Err(FeedError::InvalidXml);
        }
        let feed_base = self
            .root_base
            .as_deref()
            .and_then(|raw| absolute_http_url(raw, Some(feed_url)))
            .unwrap_or_else(|| feed_url.clone());
        let site_url = self
            .feed
            .link
            .as_deref()
            .and_then(|raw| absolute_http_url(raw, Some(&feed_base)))
            .unwrap_or_else(|| origin(feed_url));
        let icon_url = self
            .feed
            .icon
            .as_deref()
            .and_then(|raw| absolute_http_url(raw, Some(&site_url)));
        let entries = self
            .entries
            .into_iter()
            .take(MAX_ENTRIES)
            .map(|raw| build_entry(raw, &feed_base, &site_url))
            .collect();
        Ok(ParsedFeed {
            title: self.feed.title.unwrap_or_default(),
            site_url,
            icon_url,
            entries,
        })
    }
}

fn build_entry(raw: Raw, feed_base: &Url, site_url: &Url) -> ParsedEntry {
    let entry_base = raw
        .xml_base
        .as_deref()
        .and_then(|raw| absolute_http_url(raw, Some(feed_base)))
        .unwrap_or_else(|| site_url.clone());
    let link = raw
        .link
        .as_deref()
        .and_then(|raw| absolute_http_url(raw, Some(&entry_base)));
    let published = raw
        .date
        .as_deref()
        .into_iter()
        .chain(raw.updated.as_deref())
        .find_map(parse_date);
    let raw_date = raw
        .date
        .as_deref()
        .or(raw.updated.as_deref())
        .unwrap_or_default();
    let key = dedup_key(
        raw.id.as_deref(),
        link.as_ref(),
        raw.title.as_deref(),
        raw_date,
    );
    ParsedEntry {
        key,
        id: raw.id,
        title: raw.title,
        link,
        published,
        content: raw.content.or(raw.summary),
    }
}

fn dedup_key(id: Option<&str>, link: Option<&Url>, title: Option<&str>, raw_date: &str) -> String {
    match (id, link) {
        (Some(id), _) => format!("id:{id}"),
        (None, Some(link)) => format!("link:{link}"),
        (None, None) => format!("title:{}\n{raw_date}", title.unwrap_or_default()),
    }
}

fn origin(feed_url: &Url) -> Url {
    feed_url.join("/").unwrap_or_else(|_| feed_url.clone())
}

fn is_entry(name: &str) -> bool {
    matches!(name, "item" | "entry")
}

fn is_xhtml(tag: &BytesStart) -> bool {
    attribute(tag, "type").as_deref() == Some("xhtml")
}

fn escapes(name: &str, field: Option<Field>, kind: Option<&str>) -> bool {
    if !matches!(field, Some(Field::Content | Field::Summary)) {
        return false;
    }
    match kind {
        Some(kind) => kind == "text",
        None => matches!(name, "content" | "summary"),
    }
}

fn feed_field(parent: Option<&str>, name: &str) -> Option<Field> {
    match (parent, name) {
        (Some("channel" | "feed"), "title") => Some(Field::Title),
        (Some("channel" | "feed"), "link") => Some(Field::Link),
        (Some("channel" | "feed"), "icon" | "logo") | (Some("image"), "url") => Some(Field::Icon),
        _ => None,
    }
}

fn entry_field(name: &str) -> Option<Field> {
    match name {
        "title" => Some(Field::Title),
        "guid" | "id" => Some(Field::Id),
        "link" => Some(Field::Link),
        "pubDate" | "published" | "date" | "issued" => Some(Field::Date),
        "updated" | "modified" => Some(Field::Updated),
        "encoded" | "content" => Some(Field::Content),
        "description" | "summary" => Some(Field::Summary),
        _ => None,
    }
}

fn local_name(tag: &BytesStart) -> String {
    let name = tag.name();
    let full: &str = name.as_ref();
    let local = full.rsplit(':').next().unwrap_or(full);
    local.to_owned()
}

fn attribute(tag: &BytesStart, key: &str) -> Option<String> {
    tag.attributes()
        .flatten()
        .find(|attr| attr.key.as_ref() == key)
        .and_then(|attr| attr.normalized_value(XmlVersion::Implicit1_0).ok())
        .map(Cow::into_owned)
}

fn resolve_reference(reference: &BytesRef) -> String {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return ch.to_string();
    }
    resolve_predefined_entity(reference)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::super::{FeedError, ParsedFeed};
    use crate::feed::parse_feed;
    use std::fs;
    use std::path::{Path, PathBuf};
    use url::Url;

    const FEED_URL: &str = "https://example.test/feed.xml";

    fn parse_str(xml: &str) -> Result<ParsedFeed, FeedError> {
        parse_feed(xml.as_bytes(), &Url::parse(FEED_URL).unwrap())
    }

    fn fixture_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                fixture_files(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "xml") {
                found.push(path);
            }
        }
    }

    fn check_fixture(path: &Path) {
        let bytes = fs::read(path).unwrap();
        let outcome = parse_feed(&bytes, &Url::parse(FEED_URL).unwrap());
        let parent = path.parent().unwrap().file_name().unwrap();
        let name = path.file_name().unwrap();
        if parent == "xml" {
            assert_eq!(
                outcome.err(),
                Some(FeedError::NotFeed),
                "{}",
                path.display()
            );
        } else if name == "rss_2.0_invalid_1.xml" {
            assert_eq!(
                outcome.err(),
                Some(FeedError::InvalidXml),
                "{}",
                path.display()
            );
        } else {
            let feed = outcome.unwrap_or_else(|error| panic!("{}: {error:?}", path.display()));
            assert!(!feed.entries.is_empty(), "{}", path.display());
        }
    }

    #[test]
    fn feed_rs_fixtures_parse_as_expected() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/feed-rs");
        let mut files = Vec::new();
        fixture_files(&root, &mut files);
        assert_eq!(files.len(), 80);
        for path in &files {
            check_fixture(path);
        }
    }

    #[test]
    fn rss_channel_and_items() {
        let feed = parse_str(
            r#"<?xml version="1.0"?><rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel><title>R &amp; D</title><link>https://r.example/</link><image><url>/icon.png</url></image>
<item><title>One</title><link>/1</link><guid>g1</guid><pubDate>Tue, 10 Jun 2003 04:00:00 GMT</pubDate><description>short</description><content:encoded><![CDATA[<p>full</p>]]></content:encoded></item>
<item><title>Two&nbsp;x</title><link>javascript:alert(1)</link></item></channel></rss>"#,
        )
        .unwrap();
        assert_eq!(feed.title, "R & D");
        assert_eq!(feed.site_url.as_str(), "https://r.example/");
        assert_eq!(
            feed.icon_url.unwrap().as_str(),
            "https://r.example/icon.png"
        );
        let first = &feed.entries[0];
        assert_eq!(first.key, "id:g1");
        assert_eq!(first.link.as_ref().unwrap().as_str(), "https://r.example/1");
        assert_eq!(first.published, Some(1055217600));
        assert_eq!(first.content.as_deref(), Some("<p>full</p>"));
        let second = &feed.entries[1];
        assert_eq!(second.title.as_deref(), Some("Two\u{a0}x"));
        assert_eq!(second.link, None);
        assert_eq!(second.key, "title:Two\u{a0}x\n");
    }

    #[test]
    fn atom_types_and_relative_links() {
        let feed = parse_str(
            r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom" xml:base="https://a.example/base/"><title>Atom</title><link rel="self" href="https://a.example/feed"/><link href="/home" rel="alternate"/><icon>/favicon.ico</icon>
<entry><id>urn:1</id><title>E1</title><link href="e1"/><updated>2003-12-13T18:30:02.25Z</updated><published>2003-12-13T00:00:00-05:00</published><summary type="text">a &lt;b&gt;</summary><content type="text">x &amp; y</content></entry>
<entry><title>E2</title><content type="html">&lt;p&gt;hi&lt;/p&gt;</content><link rel="alternate" href="https://a.example/e2"/></entry>
<entry><title>E3</title><content type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml">a <b>b</b> &amp; c</div></content></entry></feed>"#,
        )
        .unwrap();
        assert_eq!(feed.site_url.as_str(), "https://a.example/home");
        assert_eq!(
            feed.icon_url.unwrap().as_str(),
            "https://a.example/favicon.ico"
        );
        let first = &feed.entries[0];
        assert_eq!(
            first.link.as_ref().unwrap().as_str(),
            "https://a.example/e1"
        );
        assert_eq!(first.published, Some(1071291600));
        assert_eq!(first.content.as_deref(), Some("x &amp; y"));
        assert_eq!(feed.entries[1].content.as_deref(), Some("<p>hi</p>"));
        assert_eq!(feed.entries[1].key, "link:https://a.example/e2");
        assert_eq!(
            feed.entries[2].content.as_deref(),
            Some(r#"<div xmlns="http://www.w3.org/1999/xhtml">a <b>b</b> &amp; c</div>"#)
        );
    }

    #[test]
    fn javascript_site_url_falls_back_to_origin() {
        let feed =
            parse_str("<rss><channel><link>javascript:alert(1)</link></channel></rss>").unwrap();
        assert_eq!(feed.site_url.as_str(), "https://example.test/");
    }

    #[test]
    fn unknown_entities_are_dropped_without_expansion() {
        let feed = parse_str(
            r#"<!DOCTYPE rss [<!ENTITY ext SYSTEM "file:///etc/passwd"><!ENTITY big "&big;&big;">]><rss version="2.0"><channel><title>&ext;&big;x</title><item><title>&nbsp;</title><guid>a</guid></item></channel></rss>"#,
        )
        .unwrap();
        assert_eq!(feed.title, "x");
        assert_eq!(feed.entries[0].title, None);
    }

    #[test]
    fn non_feed_and_malformed_documents_are_rejected() {
        assert_eq!(
            parse_str("<html><body></body></html>").err(),
            Some(FeedError::NotFeed)
        );
        assert_eq!(
            parse_str("<rss version=\"2.0\"><channel><title>x</channel></rss>").err(),
            Some(FeedError::InvalidXml)
        );
    }

    #[test]
    fn nesting_depth_is_limited() {
        let xml = format!("<rss>{}", "<a>".repeat(300));
        assert_eq!(parse_str(&xml).err(), Some(FeedError::InvalidXml));
    }

    #[test]
    fn entries_are_capped_at_500() {
        let items: String = (0..501)
            .map(|index| format!("<item><guid>{index}</guid></item>"))
            .collect();
        let feed = parse_str(&format!("<rss><channel>{items}</channel></rss>")).unwrap();
        assert_eq!(feed.entries.len(), 500);
    }

    #[test]
    fn dedup_key_uses_title_and_raw_date_without_id_or_link() {
        let feed = parse_str(
            "<rss><channel><item><title>T</title><pubDate>Mon, 16 Nov 2022 10:00:00 GMT</pubDate></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(
            feed.entries[0].key,
            "title:T\nMon, 16 Nov 2022 10:00:00 GMT"
        );
        assert_eq!(feed.entries[0].published, Some(1668592800));
    }
}
