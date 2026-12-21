use crate::feed::decode::to_utf8;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer,
    TokenizerOpts,
};
use std::cell::{Cell, RefCell};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkTag {
    pub rel: Option<String>,
    pub media_type: Option<String>,
    pub href: Option<String>,
}

impl LinkTag {
    pub fn has_rel_token(&self, token: &str) -> bool {
        self.rel.as_deref().is_some_and(|rel| {
            rel.split_ascii_whitespace()
                .any(|candidate| candidate.eq_ignore_ascii_case(token))
        })
    }
}

pub fn head_links(bytes: &[u8]) -> Vec<LinkTag> {
    let sink = LinkSink::default();
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(&to_utf8(bytes)));
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.links.into_inner()
}

#[derive(Default)]
struct LinkSink {
    links: RefCell<Vec<LinkTag>>,
    finished: Cell<bool>,
}

impl TokenSink for LinkSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        if let TagToken(tag) = token {
            self.visit(&tag);
        }
        TokenSinkResult::Continue
    }
}

impl LinkSink {
    fn visit(&self, tag: &Tag) {
        if self.finished.get() {
            return;
        }
        if is_head_end(tag) {
            self.finished.set(true);
        } else if is_link(tag) {
            self.links.borrow_mut().push(link_of(tag));
        }
    }
}

fn is_head_end(tag: &Tag) -> bool {
    (tag.kind == TagKind::EndTag && &*tag.name == "head")
        || (tag.kind == TagKind::StartTag && &*tag.name == "body")
}

fn is_link(tag: &Tag) -> bool {
    tag.kind == TagKind::StartTag && &*tag.name == "link"
}

fn link_of(tag: &Tag) -> LinkTag {
    LinkTag {
        rel: attribute(tag, "rel"),
        media_type: attribute(tag, "type"),
        href: attribute(tag, "href"),
    }
}

fn attribute(tag: &Tag, name: &str) -> Option<String> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| attribute.value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(rel: Option<&str>, media_type: Option<&str>, href: Option<&str>) -> LinkTag {
        let owned = |value: Option<&str>| value.map(str::to_owned);
        LinkTag {
            rel: owned(rel),
            media_type: owned(media_type),
            href: owned(href),
        }
    }

    #[test]
    fn links_report_rel_type_and_href_in_document_order() {
        let html = "<head><link rel=\"icon\" href=\"/a.png\"><link rel=\"alternate\" type=\"application/rss+xml\" href=\"/feed\"><link></head>";
        assert_eq!(
            head_links(html.as_bytes()),
            [
                link(Some("icon"), None, Some("/a.png")),
                link(
                    Some("alternate"),
                    Some("application/rss+xml"),
                    Some("/feed")
                ),
                link(None, None, None),
            ]
        );
    }

    #[test]
    fn tags_other_than_link_are_ignored() {
        let html = "<head><a href=\"/x\" rel=\"icon\"><meta rel=\"icon\"></link></head>";
        assert!(head_links(html.as_bytes()).is_empty());
    }

    #[test]
    fn links_stop_at_head_end_and_at_body_start() {
        let after_head = "<head><link href=\"/a\"></head><link href=\"/b\">";
        let after_body = "<body><link href=\"/c\">";
        assert_eq!(head_links(after_head.as_bytes()).len(), 1);
        assert!(head_links(after_body.as_bytes()).is_empty());
    }

    #[test]
    fn rel_tokens_match_case_insensitively_as_whole_words() {
        let tag = link(Some("SHORTCUT Icon"), None, None);
        assert!(tag.has_rel_token("icon"));
        assert!(tag.has_rel_token("shortcut"));
        assert!(!link(Some("apple-touch-icon"), None, None).has_rel_token("icon"));
        assert!(!link(None, None, None).has_rel_token("icon"));
    }

    #[test]
    fn utf16_pages_are_decoded_before_scanning() {
        let html = "<head><link rel=\"icon\" href=\"/a.png\"></head>";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(html.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(head_links(&bytes).len(), 1);
    }
}
