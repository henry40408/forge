use crate::feed::decode::to_utf8;
use crate::html_links::{LinkTag, head_links};
use crate::ingest::{self, FeedToFetch, FetchOutcome};
use crate::net::{Conditional, FEED_LIMIT, FetchError, Fetched, Fetcher, HOMEPAGE_LIMIT};
use crate::url_input::{absolute_http_url, normalize_user_url};
use url::Url;

const XML_SNIFF_LENGTH: usize = 1024;
const XML_ROOTS: [&str; 4] = ["<?xml", "<rss", "<feed", "<rdf:rdf"];
const FEED_MEDIA_TYPES: [&str; 2] = ["application/rss+xml", "application/atom+xml"];
const XML_MEDIA_TYPES: [&str; 2] = ["application/xml", "text/xml"];
const FEED_XML_SUFFIXES: [&str; 3] = ["rss+xml", "atom+xml", "rdf+xml"];

#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    Feed { url: Url, outcome: FetchOutcome },
    Rejected(FetchError),
}

struct Landing {
    bytes: Vec<u8>,
    final_url: Url,
    content_type: Option<String>,
}

pub fn resolve(fetcher: &Fetcher, url: &Url) -> Resolved {
    let (landing, outcome) = match fetcher.get(url, &Conditional::default(), FEED_LIMIT) {
        Ok(Fetched::Body {
            bytes,
            etag,
            last_modified,
            final_url,
            content_type,
        }) => {
            let outcome = ingest::parse_body(&bytes, url, etag, last_modified);
            let landing = Landing {
                bytes,
                final_url,
                content_type,
            };
            (landing, outcome)
        }
        Ok(Fetched::NotModified) => return Resolved::Rejected(FetchError::NotFeed),
        Err(error) => return Resolved::Rejected(error),
    };
    match outcome {
        FetchOutcome::Failed(parse_error) => discover(fetcher, &landing, parse_error),
        parsed => resolved(url.clone(), parsed),
    }
}

fn resolved(url: Url, outcome: FetchOutcome) -> Resolved {
    match outcome {
        FetchOutcome::Parsed { .. } => Resolved::Feed { url, outcome },
        FetchOutcome::Failed(error) => Resolved::Rejected(error),
        FetchOutcome::NotModified => Resolved::Rejected(FetchError::NotFeed),
    }
}

fn discover(fetcher: &Fetcher, landing: &Landing, parse_error: FetchError) -> Resolved {
    if let Some(link) = feed_link(scanned_prefix(&landing.bytes), &landing.final_url) {
        return fetch_linked_feed(fetcher, link);
    }
    if looks_like_xml(&landing.bytes, landing.content_type.as_deref()) {
        return Resolved::Rejected(parse_error);
    }
    Resolved::Rejected(FetchError::NoFeedFound)
}

fn fetch_linked_feed(fetcher: &Fetcher, url: Url) -> Resolved {
    let feed = FeedToFetch {
        id: 0,
        url: url.to_string(),
        etag: None,
        last_modified: None,
    };
    let outcome = ingest::fetch_feed(fetcher, &feed);
    resolved(url, outcome)
}

fn scanned_prefix(bytes: &[u8]) -> &[u8] {
    let limit = usize::try_from(HOMEPAGE_LIMIT).unwrap_or(usize::MAX);
    &bytes[..bytes.len().min(limit)]
}

fn feed_link(bytes: &[u8], base: &Url) -> Option<Url> {
    head_links(bytes)
        .iter()
        .filter(|link| is_feed_link(link))
        .find_map(|link| feed_url(link.href.as_deref()?, base))
}

fn is_feed_link(link: &LinkTag) -> bool {
    link.has_rel_token("alternate") && link.media_type.as_deref().is_some_and(is_feed_media_type)
}

fn is_feed_media_type(media_type: &str) -> bool {
    let essence = media_type_essence(media_type);
    FEED_MEDIA_TYPES
        .iter()
        .any(|feed_type| essence.eq_ignore_ascii_case(feed_type))
}

fn media_type_essence(media_type: &str) -> &str {
    media_type.split(';').next().unwrap_or_default().trim()
}

fn feed_url(href: &str, base: &Url) -> Option<Url> {
    let absolute = absolute_http_url(href, Some(base))?;
    normalize_user_url(absolute.as_str())
}

fn looks_like_xml(bytes: &[u8], content_type: Option<&str>) -> bool {
    content_type.is_some_and(is_xml_media_type) || starts_like_xml(bytes)
}

fn is_xml_media_type(content_type: &str) -> bool {
    let essence = media_type_essence(content_type).to_ascii_lowercase();
    XML_MEDIA_TYPES.contains(&essence.as_str())
        || FEED_XML_SUFFIXES
            .iter()
            .any(|suffix| essence.ends_with(suffix))
}

fn starts_like_xml(bytes: &[u8]) -> bool {
    let text = to_utf8(&bytes[..bytes.len().min(XML_SNIFF_LENGTH)]);
    let root = skip_prolog(&text);
    XML_ROOTS
        .iter()
        .any(|prefix| starts_with_ignoring_case(root, prefix))
}

fn skip_prolog(text: &str) -> &str {
    let before_doctype = skip_comments(text);
    match strip_doctype(before_doctype) {
        Some(after_doctype) => skip_comments(after_doctype),
        None => before_doctype,
    }
}

fn skip_comments(text: &str) -> &str {
    let mut rest = text.trim_start();
    while let Some(comment) = rest.strip_prefix("<!--") {
        let Some(end) = comment.find("-->") else {
            return rest;
        };
        rest = comment[end + "-->".len()..].trim_start();
    }
    rest
}

fn strip_doctype(text: &str) -> Option<&str> {
    if !starts_with_ignoring_case(text, "<!doctype") {
        return None;
    }
    let end = text.find('>')?;
    Some(&text[end + 1..])
}

fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{TestServer, redirect, response};

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Example Feed</title><link>https://example.com/</link><item><guid>a</guid><title>First</title><pubDate>Tue, 01 Nov 2022 10:00:00 +0000</pubDate><description>one</description></item></channel></rss>"#;
    const RSS_LINK: &str = r#"<link rel="alternate" type="application/rss+xml" href="/feed.xml">"#;
    const BLOCKED_TARGETS: [&str; 2] = ["http://127.0.0.1:9/feed", "http://10.1.2.3/feed"];

    fn page_with(head: &str) -> String {
        format!("<!DOCTYPE html><html><head>{head}</head><body>hello</body></html>")
    }

    fn site_serving(home: Vec<u8>) -> TestServer {
        TestServer::start(move |request| match request.path.as_str() {
            "/" => response("200 OK", &[], &home),
            "/feed.xml" => response("200 OK", &[], RSS.as_bytes()),
            "/article.html" => response("200 OK", &[], b"<html><body>post</body></html>"),
            _ => response("404 Not Found", &[], b""),
        })
    }

    fn resolve_home(server: &TestServer) -> Resolved {
        resolve(&server.fetcher(), &server.url("/"))
    }

    fn requested(server: &TestServer) -> Vec<String> {
        server
            .requests()
            .into_iter()
            .map(|request| request.path)
            .collect()
    }

    fn base() -> Url {
        Url::parse("https://a.test/blog/").unwrap()
    }

    fn link_in(head: &str) -> Option<String> {
        feed_link(page_with(head).as_bytes(), &base()).map(String::from)
    }

    fn utf16(text: &str, bom: [u8; 2], encode: fn(u16) -> [u8; 2]) -> Vec<u8> {
        let mut bytes = bom.to_vec();
        bytes.extend(text.encode_utf16().flat_map(encode));
        bytes
    }

    #[test]
    fn rss_and_atom_alternate_links_are_feed_links() {
        let rss = r#"<link rel="alternate" type="application/rss+xml" href="/rss">"#;
        let atom = r#"<link rel="alternate" type="application/atom+xml" href="/atom">"#;
        assert_eq!(link_in(rss).as_deref(), Some("https://a.test/rss"));
        assert_eq!(link_in(atom).as_deref(), Some("https://a.test/atom"));
    }

    #[test]
    fn case_parameters_and_extra_rel_tokens_are_ignored() {
        let head =
            r#"<link rel="ALTERNATE home" type="Application/Atom+XML; charset=utf-8" href="/a">"#;
        assert_eq!(link_in(head).as_deref(), Some("https://a.test/a"));
    }

    #[test]
    fn relative_hrefs_resolve_against_the_base() {
        let head = r#"<link rel="alternate" type="application/rss+xml" href="feed.xml">"#;
        assert_eq!(
            link_in(head).as_deref(),
            Some("https://a.test/blog/feed.xml")
        );
    }

    #[test]
    fn other_links_are_not_feed_links() {
        let heads = [
            r#"<link rel="alternate" type="text/html" href="/x">"#,
            r#"<link rel="stylesheet" type="application/rss+xml" href="/x">"#,
            r#"<link rel="alternate" href="/x">"#,
            r#"<link type="application/rss+xml" href="/x">"#,
            r#"<link rel="alternate" type="application/rss+xml">"#,
            r#"<link rel="alternate" type="application/rss+xml" href="javascript:alert(1)">"#,
            r#"<link rel="alternate" type="application/rss+xml" href="mailto:a@a.test">"#,
            r#"<link rel="alternate" type="application/rss+xml" href="https://u:p@a.test/x">"#,
        ];
        for head in heads {
            assert_eq!(link_in(head), None, "{head}");
        }
    }

    #[test]
    fn links_after_head_end_are_not_feed_links() {
        let html = format!("<head></head><body>{RSS_LINK}</body>");
        assert_eq!(feed_link(html.as_bytes(), &base()), None);
    }

    #[test]
    fn the_first_usable_link_in_document_order_wins() {
        let head = r#"<link rel="alternate" type="application/rss+xml" href="javascript:x"><link rel="alternate" type="application/atom+xml" href="/second"><link rel="alternate" type="application/rss+xml" href="/third">"#;
        assert_eq!(link_in(head).as_deref(), Some("https://a.test/second"));
    }

    #[test]
    fn fragments_are_removed_from_feed_links() {
        let head = r#"<link rel="alternate" type="application/rss+xml" href="/feed#top">"#;
        assert_eq!(link_in(head).as_deref(), Some("https://a.test/feed"));
    }

    #[test]
    fn xml_is_recognized_by_its_start() {
        let little = |unit: u16| unit.to_le_bytes();
        let big = |unit: u16| unit.to_be_bytes();
        let cases: Vec<(Vec<u8>, bool)> = vec![
            (br#"<?xml version="1.0"?><rss>"#.to_vec(), true),
            (b"<rss version=\"2.0\">".to_vec(), true),
            (b"<RSS>".to_vec(), true),
            (
                b"<feed xmlns=\"http://www.w3.org/2005/Atom\">".to_vec(),
                true,
            ),
            (b"<rdf:RDF xmlns:rdf=\"x\">".to_vec(), true),
            (b"  \r\n\t<rss>".to_vec(), true),
            (b"<!-- c --><rss>".to_vec(), true),
            (b"<!-- a -->\n<!-- b --> <feed>".to_vec(), true),
            (b"<!DOCTYPE rss><rss>".to_vec(), true),
            (b"<!doctype rss>\n<rss>".to_vec(), true),
            (b"<!-- c --><!DOCTYPE rss><rss>".to_vec(), true),
            (b"<!DOCTYPE rss><!-- c --><rss>".to_vec(), true),
            (b"\xEF\xBB\xBF<?xml version=\"1.0\"?>".to_vec(), true),
            (
                utf16("<?xml version=\"1.0\"?><rss>", [0xFF, 0xFE], little),
                true,
            ),
            (utf16("<rss>", [0xFE, 0xFF], big), true),
            (b"<!DOCTYPE html><html><head>".to_vec(), false),
            (b"<html><head>".to_vec(), false),
            (b"<!-- c --><html>".to_vec(), false),
            (b"<!-- never closed <rss>".to_vec(), false),
            (b"<!DOCTYPE never closed".to_vec(), false),
            (b"hello <rss>".to_vec(), false),
            (b"{\"feed\": 1}".to_vec(), false),
            (Vec::new(), false),
        ];
        for (bytes, expected) in cases {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            assert_eq!(looks_like_xml(&bytes, None), expected, "{text:?}");
        }
    }

    #[test]
    fn xml_is_recognized_by_content_type() {
        let cases = [
            ("application/xml", true),
            ("text/xml", true),
            ("text/xml; charset=utf-8", true),
            ("application/rss+xml", true),
            ("application/atom+xml; charset=UTF-8", true),
            ("application/rdf+xml", true),
            (" APPLICATION/RSS+XML ", true),
            ("application/xhtml+xml", false),
            ("image/svg+xml", false),
            ("text/html", false),
            ("text/html; charset=xml", false),
            ("application/json", false),
            ("application/xmlfoo", false),
            ("", false),
        ];
        for (content_type, expected) in cases {
            let found = looks_like_xml(b"<html>", Some(content_type));
            assert_eq!(found, expected, "{content_type:?}");
        }
    }

    #[test]
    fn only_the_first_kilobyte_is_sniffed_for_xml() {
        let late_root = format!("<!-- {} --><rss>", "x".repeat(XML_SNIFF_LENGTH));
        assert!(!looks_like_xml(late_root.as_bytes(), None));
    }

    #[test]
    fn a_url_that_is_already_a_feed_is_fetched_once() {
        let server = TestServer::start(|_| response("200 OK", &[], RSS.as_bytes()));
        let url = server.url("/feed.xml");
        let resolved = resolve(&server.fetcher(), &url);
        let Resolved::Feed {
            url: found,
            outcome,
        } = resolved
        else {
            panic!("expected a feed");
        };
        assert_eq!(found, url);
        assert!(matches!(outcome, FetchOutcome::Parsed { .. }));
        assert_eq!(requested(&server), ["/feed.xml"]);
    }

    #[test]
    fn a_page_with_a_feed_link_resolves_to_the_linked_feed() {
        let server = site_serving(page_with(RSS_LINK).into_bytes());
        let Resolved::Feed { url, outcome } = resolve_home(&server) else {
            panic!("expected a feed");
        };
        assert_eq!(url, server.url("/feed.xml"));
        let FetchOutcome::Parsed { feed, .. } = outcome else {
            panic!("expected a parsed feed");
        };
        assert_eq!(feed.title, "Example Feed");
        assert_eq!(requested(&server), ["/", "/feed.xml"]);
    }

    #[test]
    fn a_relative_link_resolves_against_the_final_url_after_a_redirect() {
        let home = page_with(r#"<link rel="alternate" type="application/rss+xml" href="rss.xml">"#);
        let server = TestServer::start(move |request| match request.path.as_str() {
            "/old" => redirect("/blog/"),
            "/blog/" => response("200 OK", &[], home.as_bytes()),
            "/blog/rss.xml" => response("200 OK", &[], RSS.as_bytes()),
            _ => response("404 Not Found", &[], b""),
        });
        let resolved = resolve(&server.fetcher(), &server.url("/old"));
        let Resolved::Feed { url, .. } = resolved else {
            panic!("expected a feed");
        };
        assert_eq!(url, server.url("/blog/rss.xml"));
        assert_eq!(requested(&server), ["/old", "/blog/", "/blog/rss.xml"]);
    }

    #[test]
    fn only_the_first_feed_link_is_requested() {
        let links = r#"<link rel="alternate" type="application/rss+xml" href="/first.xml"><link rel="alternate" type="application/rss+xml" href="/feed.xml">"#;
        let server = site_serving(page_with(links).into_bytes());
        assert_eq!(
            resolve_home(&server),
            Resolved::Rejected(FetchError::Status(404))
        );
        assert_eq!(requested(&server), ["/", "/first.xml"]);
    }

    #[test]
    fn a_linked_page_that_is_not_a_feed_is_rejected_with_its_reason() {
        let link = r#"<link rel="alternate" type="application/rss+xml" href="/article.html">"#;
        let server = site_serving(page_with(link).into_bytes());
        assert_eq!(
            resolve_home(&server),
            Resolved::Rejected(FetchError::NotFeed)
        );
    }

    #[test]
    fn a_failing_first_fetch_is_rejected_without_a_second_request() {
        let server = site_serving(Vec::new());
        let resolved = resolve(&server.fetcher(), &server.url("/missing"));
        assert_eq!(resolved, Resolved::Rejected(FetchError::Status(404)));
        assert_eq!(requested(&server), ["/missing"]);
    }

    #[test]
    fn a_page_without_a_feed_link_is_no_feed_found() {
        let pages = [
            page_with(""),
            page_with(r#"<link rel="alternate" type="text/html" href="/x">"#),
            "<!DOCTYPE html><html><head></head><body><p>hi</p></body></html>".to_owned(),
            "<!DOCTYPE html><html>".to_owned(),
            "just some text".to_owned(),
        ];
        for page in pages {
            let server = site_serving(page.clone().into_bytes());
            assert_eq!(
                resolve_home(&server),
                Resolved::Rejected(FetchError::NoFeedFound),
                "{page}"
            );
            assert_eq!(requested(&server), ["/"]);
        }
    }

    #[test]
    fn an_xhtml_page_without_a_feed_link_is_no_feed_found() {
        let server = TestServer::start(|_| {
            response(
                "200 OK",
                &[("Content-Type", "application/xhtml+xml")],
                page_with("").as_bytes(),
            )
        });
        assert_eq!(
            resolve_home(&server),
            Resolved::Rejected(FetchError::NoFeedFound)
        );
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn broken_feeds_keep_their_parse_error() {
        let truncated = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>x"#;
        let little = |unit: u16| unit.to_le_bytes();
        let cases: Vec<(&str, Vec<u8>, Option<&str>, FetchError)> = vec![
            (
                "truncated feed",
                truncated.as_bytes().to_vec(),
                None,
                FetchError::InvalidXml,
            ),
            (
                "xml that is not a feed",
                br#"<?xml version="1.0"?><foo/>"#.to_vec(),
                None,
                FetchError::NotFeed,
            ),
            (
                "comment then doctype",
                b"<!-- c --><!DOCTYPE rss><rss><channel>".to_vec(),
                None,
                FetchError::InvalidXml,
            ),
            (
                "utf-16 with bom",
                utf16(truncated, [0xFF, 0xFE], little),
                None,
                FetchError::InvalidXml,
            ),
            (
                "no declaration but an xml content type",
                b"<channel><title>x".to_vec(),
                Some("application/rss+xml"),
                FetchError::NotFeed,
            ),
        ];
        for (name, body, content_type, expected) in cases {
            let headers: Vec<(&str, &str)> = content_type
                .map(|value| ("Content-Type", value))
                .into_iter()
                .collect();
            let server = TestServer::start(move |_| response("200 OK", &headers, &body));
            let resolved = resolve(&server.fetcher(), &server.url("/"));
            assert_eq!(resolved, Resolved::Rejected(expected), "{name}");
            assert_eq!(server.requests().len(), 1, "{name}");
        }
    }

    #[test]
    fn an_xhtml_page_with_a_feed_link_is_discovered() {
        let xhtml = format!(
            r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head>{RSS_LINK}</head><body/></html>"#
        );
        let server = site_serving(xhtml.into_bytes());
        let Resolved::Feed { url, .. } = resolve_home(&server) else {
            panic!("expected a feed");
        };
        assert_eq!(url, server.url("/feed.xml"));
    }

    #[test]
    fn a_link_to_a_blocked_address_is_blocked() {
        for target in BLOCKED_TARGETS {
            let link =
                format!(r#"<link rel="alternate" type="application/rss+xml" href="{target}">"#);
            let server = site_serving(page_with(&link).into_bytes());
            assert_eq!(
                resolve_home(&server),
                Resolved::Rejected(FetchError::Blocked),
                "{target}"
            );
            assert_eq!(requested(&server), ["/"]);
        }
    }

    #[test]
    fn a_link_that_redirects_to_a_blocked_address_is_blocked() {
        for target in BLOCKED_TARGETS {
            let home = page_with(RSS_LINK);
            let server = TestServer::start(move |request| match request.path.as_str() {
                "/" => response("200 OK", &[], home.as_bytes()),
                _ => redirect(target),
            });
            assert_eq!(
                resolve_home(&server),
                Resolved::Rejected(FetchError::Blocked),
                "{target}"
            );
        }
    }

    #[test]
    fn a_link_inside_the_first_256_kib_is_found_and_a_later_one_is_not() {
        let padding = format!("<!--{}-->", "x".repeat(260 * 1024));
        let early = page_with(&format!("{RSS_LINK}{padding}"));
        let late = page_with(&format!("{padding}{RSS_LINK}"));
        let found = site_serving(early.into_bytes());
        assert!(matches!(resolve_home(&found), Resolved::Feed { .. }));
        let missed = site_serving(late.into_bytes());
        assert_eq!(
            resolve_home(&missed),
            Resolved::Rejected(FetchError::NoFeedFound)
        );
    }

    #[test]
    fn a_homepage_over_five_mebibytes_is_too_large() {
        let size = usize::try_from(FEED_LIMIT).unwrap() + 1;
        let server = site_serving(vec![b' '; size]);
        assert_eq!(
            resolve_home(&server),
            Resolved::Rejected(FetchError::TooLarge)
        );
        assert_eq!(requested(&server), ["/"]);
    }
}
