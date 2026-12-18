use crate::feed::decode::to_utf8;
use crate::image_type::{ImageType, sniff};
use crate::net::{FAVICON_LIMIT, Fetcher, HOMEPAGE_LIMIT, Page};
use crate::url_input::absolute_http_url;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer,
    TokenizerOpts,
};
use std::cell::{Cell, RefCell};
use url::Url;

pub struct Lookup<'a> {
    pub fetcher: &'a Fetcher,
    pub site_url: &'a Url,
    pub feed_icon_url: Option<&'a Url>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: ImageType,
    pub body: Vec<u8>,
}

pub fn find(lookup: &Lookup<'_>) -> Option<Found> {
    let linked = homepage_icon_urls(lookup.fetcher, lookup.site_url);
    let fallback = lookup.site_url.join("/favicon.ico").ok();
    linked
        .iter()
        .chain(lookup.feed_icon_url)
        .chain(fallback.iter())
        .find_map(|url| fetch_icon(lookup.fetcher, url))
}

fn homepage_icon_urls(fetcher: &Fetcher, site_url: &Url) -> Vec<Url> {
    match fetcher.get_prefix(site_url, HOMEPAGE_LIMIT) {
        Ok(page) => icon_urls(&page),
        Err(_) => Vec::new(),
    }
}

fn icon_urls(page: &Page) -> Vec<Url> {
    let sink = LinkSink::default();
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(&to_utf8(&page.bytes)));
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer
        .sink
        .hrefs
        .into_inner()
        .iter()
        .filter_map(|href| absolute_http_url(href, Some(&page.final_url)))
        .collect()
}

fn fetch_icon(fetcher: &Fetcher, url: &Url) -> Option<Found> {
    let page = fetcher.get_prefix(url, FAVICON_LIMIT + 1).ok()?;
    if page.bytes.len() as u64 > FAVICON_LIMIT {
        return None;
    }
    let kind = sniff(&page.bytes).filter(|kind| *kind != ImageType::Avif)?;
    Some(Found {
        kind,
        body: page.bytes,
    })
}

#[derive(Default)]
struct LinkSink {
    hrefs: RefCell<Vec<String>>,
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
        } else if is_icon_link(tag) {
            self.hrefs.borrow_mut().extend(attribute(tag, "href"));
        }
    }
}

fn is_head_end(tag: &Tag) -> bool {
    (tag.kind == TagKind::EndTag && &*tag.name == "head")
        || (tag.kind == TagKind::StartTag && &*tag.name == "body")
}

fn is_icon_link(tag: &Tag) -> bool {
    tag.kind == TagKind::StartTag
        && &*tag.name == "link"
        && attribute(tag, "rel").is_some_and(|rel| has_icon_token(&rel))
}

fn has_icon_token(rel: &str) -> bool {
    rel.split_ascii_whitespace()
        .any(|token| token.eq_ignore_ascii_case("icon"))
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

    const HTML_HEAD: &str = "<!DOCTYPE html><html><head>";

    fn page(final_url: &str, html: &str) -> Page {
        Page {
            bytes: html.as_bytes().to_vec(),
            final_url: Url::parse(final_url).unwrap(),
        }
    }

    fn hrefs_of(html: &str) -> Vec<String> {
        icon_urls(&page("https://a.test/blog/", html))
            .into_iter()
            .map(String::from)
            .collect()
    }
    #[test]
    fn link_icon_is_collected_when_rel_contains_icon_token() {
        let html = format!(
            "{HTML_HEAD}<link rel=\"icon\" href=\"/a.png\">\
             <link rel=\"shortcut icon\" href=\"/b.png\">\
             <link rel=\"apple-touch-icon\" href=\"/c.png\">\
             <link rel=\"stylesheet\" href=\"/d.css\"></head>"
        );
        assert_eq!(
            hrefs_of(&html),
            ["https://a.test/a.png", "https://a.test/b.png"]
        );
    }

    #[test]
    fn relative_hrefs_resolve_against_final_url() {
        let html = format!("{HTML_HEAD}<link rel=\"icon\" href=\"img/x.png\"></head>");
        assert_eq!(hrefs_of(&html), ["https://a.test/blog/img/x.png"]);
    }

    #[test]
    fn javascript_and_data_hrefs_are_ignored() {
        let html = format!(
            "{HTML_HEAD}<link rel=\"icon\" href=\"javascript:alert(1)\">\
             <link rel=\"icon\" href=\"data:image/png;base64,AAAA\"></head>"
        );
        assert!(hrefs_of(&html).is_empty());
    }

    #[test]
    fn links_after_head_end_are_ignored() {
        let html = format!("{HTML_HEAD}</head><body><link rel=\"icon\" href=\"/late.png\">");
        assert!(hrefs_of(&html).is_empty());
    }

    use crate::net::test_server::{Reply, TestServer, response};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const ICO: &[u8] = b"\x00\x00\x01\x00\x01\x00";
    const AVIF: &[u8] = b"\x00\x00\x00\x0Cftypavif";

    fn serve(routes: Vec<(&'static str, Vec<u8>)>) -> TestServer {
        TestServer::start(move |request| route(&routes, &request.path))
    }

    fn route(routes: &[(&str, Vec<u8>)], path: &str) -> Reply {
        match routes.iter().find(|(route, _)| *route == path) {
            Some((_, body)) => response("200 OK", &[], body),
            None => response("404 Not Found", &[], b""),
        }
    }

    fn find_on(server: &TestServer, feed_icon: Option<&Url>) -> Option<Found> {
        let fetcher = server.fetcher();
        let site = server.url("/");
        find(&Lookup {
            fetcher: &fetcher,
            site_url: &site,
            feed_icon_url: feed_icon,
        })
    }

    #[test]
    fn link_icon_wins_over_feed_icon_and_favicon_ico() {
        let server = serve(vec![
            ("/", b"<link rel=\"icon\" href=\"/link.png\">".to_vec()),
            ("/link.png", PNG.to_vec()),
            ("/feed.png", ICO.to_vec()),
            ("/favicon.ico", ICO.to_vec()),
        ]);
        let feed_icon = server.url("/feed.png");
        let found = find_on(&server, Some(&feed_icon)).unwrap();
        assert_eq!(
            found,
            Found {
                kind: ImageType::Png,
                body: PNG.to_vec()
            }
        );
        assert!(
            !server
                .requests()
                .iter()
                .any(|request| request.path == "/feed.png")
        );
    }

    #[test]
    fn feed_icon_is_used_when_homepage_has_no_usable_link() {
        let server = serve(vec![
            (
                "/",
                b"<head><link rel=\"icon\" href=\"/notes.txt\"></head>".to_vec(),
            ),
            ("/notes.txt", b"hello".to_vec()),
            ("/feed.png", PNG.to_vec()),
            ("/favicon.ico", ICO.to_vec()),
        ]);
        let feed_icon = server.url("/feed.png");
        let found = find_on(&server, Some(&feed_icon)).unwrap();
        assert_eq!(found.kind, ImageType::Png);
        assert!(
            !server
                .requests()
                .iter()
                .any(|request| request.path == "/favicon.ico")
        );
    }

    #[test]
    fn favicon_ico_is_the_last_resort() {
        let server = serve(vec![("/favicon.ico", ICO.to_vec())]);
        let found = find_on(&server, None).unwrap();
        assert_eq!(
            found,
            Found {
                kind: ImageType::Ico,
                body: ICO.to_vec()
            }
        );
    }

    #[test]
    fn avif_and_html_candidates_are_skipped() {
        let server = serve(vec![
            (
                "/",
                b"<head><link rel=\"icon\" href=\"/a.avif\"></head>".to_vec(),
            ),
            ("/a.avif", AVIF.to_vec()),
            ("/feed.png", b"<html><svg/></html>".to_vec()),
            ("/favicon.ico", PNG.to_vec()),
        ]);
        let feed_icon = server.url("/feed.png");
        let found = find_on(&server, Some(&feed_icon)).unwrap();
        assert_eq!(found.kind, ImageType::Png);
    }

    #[test]
    fn no_candidate_yields_none() {
        let server = serve(Vec::new());
        assert!(find_on(&server, None).is_none());
    }

    #[test]
    fn icon_of_exactly_the_limit_is_accepted() {
        let at_limit = sized_png(FAVICON_LIMIT as usize);
        let server = serve(vec![("/favicon.ico", at_limit.clone())]);
        assert_eq!(find_on(&server, None).unwrap().body, at_limit);
    }

    #[test]
    fn icon_one_byte_over_the_limit_moves_to_next_candidate() {
        let server = serve(vec![
            (
                "/",
                b"<head><link rel=\"icon\" href=\"/big.png\"></head>".to_vec(),
            ),
            ("/big.png", sized_png(FAVICON_LIMIT as usize + 1)),
            ("/favicon.ico", ICO.to_vec()),
        ]);
        let found = find_on(&server, None).unwrap();
        assert_eq!(found.kind, ImageType::Ico);
    }

    fn sized_png(length: usize) -> Vec<u8> {
        let mut bytes = PNG.to_vec();
        bytes.resize(length, 0);
        bytes
    }
}
