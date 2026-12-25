use crate::feed::decode::to_utf8;
use crate::url_input::absolute_http_url;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer, XmlVersion};
use ui::{Lang, Text};
use url::Url;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_ITEMS: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct OpmlEntry {
    pub title: String,
    pub feed_url: Option<Url>,
    pub site_url: Option<Url>,
}

#[derive(Debug, PartialEq)]
pub enum OpmlError {
    TooLarge,
    TooManyItems,
    Doctype,
    Invalid,
}

impl OpmlError {
    pub fn message(&self, lang: Lang) -> &'static str {
        let text = match self {
            Self::TooLarge => Text {
                en: "The file is larger than 1 MB",
                zh: "檔案超過 1 MB",
            },
            Self::TooManyItems => Text {
                en: "More than 1000 entries",
                zh: "超過 1000 個項目",
            },
            Self::Doctype => Text {
                en: "OPML must not contain a DTD",
                zh: "OPML 不得包含 DTD",
            },
            Self::Invalid => Text {
                en: "Not a valid OPML file",
                zh: "不是有效的 OPML 檔",
            },
        };
        text.get(lang)
    }
}

impl From<quick_xml::errors::Error> for OpmlError {
    fn from(_: quick_xml::errors::Error) -> Self {
        Self::Invalid
    }
}

pub fn parse_opml(bytes: &[u8]) -> Result<Vec<OpmlEntry>, OpmlError> {
    if bytes.len() > MAX_BYTES {
        return Err(OpmlError::TooLarge);
    }
    read_entries(&to_utf8(bytes))
}

fn read_entries(text: &str) -> Result<Vec<OpmlEntry>, OpmlError> {
    let mut reader = Reader::from_str(text);
    let mut entries = Vec::new();
    let mut open_elements = 0_usize;
    let mut seen_root = false;
    loop {
        match reader.read_event()? {
            Event::Eof if seen_root && open_elements == 0 => return Ok(entries),
            Event::Eof => return Err(OpmlError::Invalid),
            Event::DocType(_) => return Err(OpmlError::Doctype),
            Event::Start(tag) => {
                open_elements += 1;
                visit_element(&mut entries, &mut seen_root, &tag)?;
            }
            Event::Empty(tag) => visit_element(&mut entries, &mut seen_root, &tag)?,
            Event::End(_) => open_elements = open_elements.saturating_sub(1),
            _ => {}
        }
    }
}

fn visit_element(
    entries: &mut Vec<OpmlEntry>,
    seen_root: &mut bool,
    tag: &BytesStart,
) -> Result<(), OpmlError> {
    if !*seen_root {
        return match tag.name().as_ref() {
            "opml" => {
                *seen_root = true;
                Ok(())
            }
            _ => Err(OpmlError::Invalid),
        };
    }
    if tag.name().as_ref() == "outline" {
        push_outline(entries, tag)?;
    }
    Ok(())
}

fn push_outline(entries: &mut Vec<OpmlEntry>, tag: &BytesStart) -> Result<(), OpmlError> {
    let attributes = read_attributes(tag)?;
    let Some(xml_url) = attributes.xml_url else {
        return Ok(());
    };
    if entries.len() == MAX_ITEMS {
        return Err(OpmlError::TooManyItems);
    }
    entries.push(OpmlEntry {
        title: attributes.title.or(attributes.text).unwrap_or_default(),
        feed_url: absolute_http_url(&xml_url, None),
        site_url: attributes
            .html_url
            .and_then(|raw| absolute_http_url(&raw, None)),
    });
    Ok(())
}

#[derive(Default)]
struct OutlineAttributes {
    title: Option<String>,
    text: Option<String>,
    xml_url: Option<String>,
    html_url: Option<String>,
}

fn read_attributes(tag: &BytesStart) -> Result<OutlineAttributes, quick_xml::errors::Error> {
    let mut attributes = OutlineAttributes::default();
    for attribute in tag.attributes() {
        let attribute = attribute?;
        let value = attribute.normalized_value(XmlVersion::Implicit1_0)?;
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let slot = match attribute.key.as_ref() {
            "title" => &mut attributes.title,
            "text" => &mut attributes.text,
            "xmlUrl" => &mut attributes.xml_url,
            "htmlUrl" => &mut attributes.html_url,
            _ => continue,
        };
        *slot = Some(value.to_owned());
    }
    Ok(attributes)
}

pub fn write_opml(entries: &[OpmlEntry]) -> std::io::Result<String> {
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    writer.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    writer.write_event(Event::Start(
        BytesStart::new("opml").with_attributes([("version", "2.0")]),
    ))?;
    write_head(&mut writer)?;
    writer.write_event(Event::Start(BytesStart::new("body")))?;
    for entry in entries {
        write_outline(&mut writer, entry)?;
    }
    writer.write_event(Event::End(BytesEnd::new("body")))?;
    writer.write_event(Event::End(BytesEnd::new("opml")))?;
    Ok(String::from_utf8(writer.into_inner()).expect("writer output is UTF-8"))
}

fn write_head(writer: &mut Writer<Vec<u8>>) -> std::io::Result<()> {
    writer.write_event(Event::Start(BytesStart::new("head")))?;
    writer.write_event(Event::Start(BytesStart::new("title")))?;
    writer.write_event(Event::Text(BytesText::new("feedd")))?;
    writer.write_event(Event::End(BytesEnd::new("title")))?;
    writer.write_event(Event::End(BytesEnd::new("head")))
}

fn write_outline(writer: &mut Writer<Vec<u8>>, entry: &OpmlEntry) -> std::io::Result<()> {
    let Some(feed_url) = &entry.feed_url else {
        return Ok(());
    };
    let mut attributes = vec![
        ("type", "rss"),
        ("text", entry.title.as_str()),
        ("title", entry.title.as_str()),
        ("xmlUrl", feed_url.as_str()),
    ];
    if let Some(site_url) = &entry.site_url {
        attributes.push(("htmlUrl", site_url.as_str()));
    }
    let outline = BytesStart::new("outline").with_attributes(attributes);
    writer.write_event(Event::Empty(outline))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NESTED: &[u8] = include_bytes!("../tests/fixtures/opml/nested.opml");
    const DUPLICATES: &[u8] = include_bytes!("../tests/fixtures/opml/duplicates.opml");
    const UNSAFE_URLS: &[u8] = include_bytes!("../tests/fixtures/opml/unsafe-urls.opml");
    const DOCTYPE_EXTERNAL: &[u8] =
        include_bytes!("../tests/fixtures/opml/doctype-external-entity.opml");
    const ENTITY_BOMB: &[u8] = include_bytes!("../tests/fixtures/opml/doctype-entity-bomb.opml");

    fn entry(title: &str, feed_url: &str, site_url: Option<&str>) -> OpmlEntry {
        OpmlEntry {
            title: title.to_owned(),
            feed_url: Some(Url::parse(feed_url).unwrap()),
            site_url: site_url.map(|raw| Url::parse(raw).unwrap()),
        }
    }

    fn parse_text(text: &str) -> Result<Vec<OpmlEntry>, OpmlError> {
        parse_opml(text.as_bytes())
    }

    fn outline_with_padding(padding: usize) -> String {
        let filler = "x".repeat(padding);
        format!(
            r#"<opml><body><outline text="{filler}" xmlUrl="https://e.example/f"/></body></opml>"#
        )
    }

    fn outlines(count: usize) -> String {
        let body: String = (0..count)
            .map(|index| format!(r#"<outline xmlUrl="https://e.example/{index}"/>"#))
            .collect();
        format!("<opml><body>{body}</body></opml>")
    }

    #[test]
    fn flattens_nested_categories_and_keeps_only_feeds() {
        let entries = parse_opml(NESTED).unwrap();
        assert_eq!(
            entries,
            vec![
                entry(
                    "Deep Feed",
                    "https://deep.example/feed.xml",
                    Some("https://deep.example/")
                ),
                entry(
                    "Mid Feed",
                    "https://mid.example/rss",
                    Some("https://mid.example/")
                ),
                entry("", "https://top.example/atom.xml", None),
            ]
        );
    }

    #[test]
    fn blank_or_padded_names_fall_back_and_are_trimmed() {
        let text = r#"<opml><body><outline title=" " text="Name" xmlUrl="https://e.example/f"/><outline title="  A  " xmlUrl="https://e.example/g"/></body></opml>"#;
        let entries = parse_text(text).unwrap();
        assert_eq!(entries[0].title, "Name");
        assert_eq!(entries[1].title, "A");
    }

    #[test]
    fn outline_without_a_name_has_an_empty_title_not_the_url() {
        let text = r#"<opml><body><outline xmlUrl="https://e.example/f"/></body></opml>"#;
        assert_eq!(parse_text(text).unwrap()[0].title, "");
    }

    #[test]
    fn keeps_duplicate_entries_for_the_caller_to_skip() {
        let entries = parse_opml(DUPLICATES).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].feed_url, entries[1].feed_url);
    }

    #[test]
    fn drops_non_http_urls_and_keeps_entry_with_bad_feed_url() {
        let entries = parse_opml(UNSAFE_URLS).unwrap();
        assert_eq!(entries.len(), 5);
        assert!(entries[..4].iter().all(|entry| entry.feed_url.is_none()));
        assert_eq!(entries[0].site_url, None);
        assert_eq!(entries[1].title, "Data");
        assert_eq!(
            entries[1].site_url.as_ref().map(Url::as_str),
            Some("https://data.example/")
        );
        assert_eq!(entries[2].site_url, None);
        assert_eq!(
            entries[4].feed_url.as_ref().map(Url::as_str),
            Some("https://good.example/rss")
        );
        assert_eq!(entries[4].site_url, None);
    }

    #[test]
    fn rejects_external_entity_doctype() {
        assert_eq!(parse_opml(DOCTYPE_EXTERNAL), Err(OpmlError::Doctype));
    }

    #[test]
    fn rejects_entity_bomb_doctype_without_expanding() {
        assert_eq!(parse_opml(ENTITY_BOMB), Err(OpmlError::Doctype));
    }

    #[test]
    fn rejects_document_whose_root_is_not_opml() {
        let text = r#"<rss><channel><item xmlUrl="https://e.example/f"/></channel></rss>"#;
        assert_eq!(parse_text(text), Err(OpmlError::Invalid));
    }

    #[test]
    fn rejects_malformed_and_empty_documents() {
        assert_eq!(parse_text("<opml><body>"), Err(OpmlError::Invalid));
        assert_eq!(parse_text(""), Err(OpmlError::Invalid));
    }

    #[test]
    fn accepts_file_of_exactly_one_mib_and_rejects_one_byte_more() {
        let base = outline_with_padding(0).len();
        let exact = outline_with_padding(MAX_BYTES - base);
        assert_eq!(exact.len(), MAX_BYTES);
        assert!(parse_text(&exact).is_ok());
        let over = outline_with_padding(MAX_BYTES - base + 1);
        assert_eq!(parse_text(&over), Err(OpmlError::TooLarge));
    }

    #[test]
    fn accepts_exactly_one_thousand_items_and_rejects_one_thousand_one() {
        assert_eq!(parse_text(&outlines(MAX_ITEMS)).unwrap().len(), MAX_ITEMS);
        assert_eq!(
            parse_text(&outlines(MAX_ITEMS + 1)),
            Err(OpmlError::TooManyItems)
        );
    }

    #[test]
    fn export_escapes_markup_in_titles_and_urls() {
        let special = entry("A & B < C > \"D\"", "https://e.example/feed?x=1&y=2", None);
        let xml = write_opml(&[special]).unwrap();
        assert!(xml.contains("A &amp; B &lt; C &gt; &quot;D&quot;"));
        assert!(xml.contains("feed?x=1&amp;y=2"));
    }

    #[test]
    fn export_is_flat_with_one_outline_per_site() {
        let entries = [
            entry(
                "One",
                "https://one.example/rss",
                Some("https://one.example/"),
            ),
            entry("Two", "https://two.example/rss", None),
        ];
        let xml = write_opml(&entries).unwrap();
        assert_eq!(xml.matches("<outline").count(), 2);
        assert!(!xml.contains("</outline>"));
        assert!(xml.contains(r#"htmlUrl="https://one.example/""#));
        assert!(!xml.contains("htmlUrl=\"https://two.example"));
    }

    #[test]
    fn export_round_trips_through_parse() {
        let entries = vec![
            entry(
                "A & B < C > \"D\"",
                "https://a.example/feed?x=1&y=2",
                Some("https://a.example/"),
            ),
            entry("Plain", "https://plain.example/rss", None),
        ];
        let xml = write_opml(&entries).unwrap();
        assert_eq!(parse_opml(xml.as_bytes()).unwrap(), entries);
    }
}
