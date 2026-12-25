use crate::full_text::{FullTextError, Page, extract, fetch};
use crate::net::test_server::{Reply, TestServer, endless, redirect, response};
use crate::net::{FEED_LIMIT, FetchError};
use encoding_rs::BIG5;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::thread;
use ui::Lang;
use url::Url;

const HTML: &str = "text/html";
const SENTENCE: &str =
    "The quick brown fox jumps over the lazy dog, and then it rests for a while. ";
const CHINESE: &str = "這是一篇中文文章的內容，包含足夠的文字讓程式找得到它。";
const TAG_LIMIT: usize = 10_000;
const SMALL_CALLER_STACK: usize = 256 * 1024;
const SCAN_WINDOW: usize = 4096;

fn prose() -> String {
    SENTENCE.repeat(10)
}

fn document(head: &str, body: &str) -> String {
    format!(
        "<html><head>{head}<title>Title</title></head><body><article>{body}</article></body></html>"
    )
}

fn plain_document() -> String {
    document("", &format!("<p>{}</p><p>{}</p>", prose(), prose()))
}

fn chinese_document(head: &str) -> String {
    let text = CHINESE.repeat(10);
    document(head, &format!("<p>{text}</p><p>{text}</p>"))
}

fn page(bytes: Vec<u8>, content_type: Option<&str>) -> Page {
    Page {
        bytes,
        content_type: content_type.map(str::to_owned),
        final_url: Url::parse("https://example.com/post").unwrap(),
    }
}

fn extract_typed(content_type: Option<&str>) -> Result<String, FullTextError> {
    extract(page(plain_document().into_bytes(), content_type))
}

fn big5(text: &str) -> Vec<u8> {
    let (bytes, _, unmappable) = BIG5.encode(text);
    assert!(!unmappable);
    bytes.into_owned()
}

fn assert_decodes(bytes: Vec<u8>, content_type: &str) {
    let content = extract(page(bytes, Some(content_type))).unwrap();
    assert!(content.contains(CHINESE), "{content}");
}

fn own_errors() -> [FullTextError; 4] {
    [
        FullTextError::NotPage,
        FullTextError::TooComplex,
        FullTextError::NoText,
        FullTextError::Internal,
    ]
}

fn fetch_errors() -> Vec<FetchError> {
    vec![
        FetchError::Blocked,
        FetchError::Timeout,
        FetchError::Connect,
        FetchError::HostNotFound,
        FetchError::TooManyRedirects,
        FetchError::Tls,
        FetchError::Status(403),
        FetchError::Status(500),
        FetchError::TooLarge,
        FetchError::NotFeed,
        FetchError::InvalidXml,
        FetchError::NoFeedFound,
    ]
}

fn assert_messages(error: FullTextError, zh: &str, en: &str) {
    assert_eq!(error.message(Lang::ZhHant), zh);
    assert_eq!(error.message(Lang::En), en);
}

#[test]
fn every_own_error_reads_back_from_its_code() {
    for error in own_errors() {
        assert_eq!(FullTextError::from_code(&error.code()), Some(error));
    }
}

#[test]
fn own_errors_have_the_codes_of_the_contract() {
    let codes = own_errors().map(|error| error.code());
    assert_eq!(codes, ["not-page", "too-complex", "no-text", "internal"]);
}

#[test]
fn a_fetch_error_keeps_its_code_and_reads_back_from_it() {
    for inner in fetch_errors() {
        let code = inner.code();
        let error = FullTextError::Fetch(inner);
        assert_eq!(error.code(), code);
        assert_eq!(FullTextError::from_code(&code), Some(error));
    }
}

#[test]
fn a_fetch_error_keeps_its_message_in_both_languages() {
    for inner in fetch_errors() {
        for lang in [Lang::ZhHant, Lang::En] {
            let expected = inner.message(lang);
            assert_eq!(FullTextError::Fetch(inner.clone()).message(lang), expected);
        }
    }
}

#[test]
fn unknown_codes_read_as_no_error() {
    for code in [
        "",
        "nope",
        "NotPage",
        "not-page ",
        "status-",
        "status-abc",
        "status-99999999",
        "<script>",
    ] {
        assert_eq!(FullTextError::from_code(code), None, "{code:?}");
    }
}

#[test]
fn not_page_message_is_in_both_languages() {
    assert_messages(
        FullTextError::NotPage,
        "這個網址不是網頁",
        "The address is not a web page",
    );
}

#[test]
fn too_complex_message_is_in_both_languages() {
    assert_messages(
        FullTextError::TooComplex,
        "網頁太複雜",
        "The page is too complex",
    );
}

#[test]
fn no_text_message_is_in_both_languages() {
    assert_messages(
        FullTextError::NoText,
        "網頁裡找不到文章內容",
        "No article text found on the page",
    );
}

#[test]
fn internal_message_speaks_of_the_page_not_the_feed() {
    assert_messages(
        FullTextError::Internal,
        "處理網頁時發生內部錯誤",
        "Internal error while processing the page",
    );
}

#[test]
fn html_and_xhtml_content_types_are_accepted() {
    for content_type in [
        "text/html",
        "text/html; charset=utf-8",
        "Text/HTML;charset=UTF-8",
        "application/xhtml+xml",
    ] {
        let result = extract_typed(Some(content_type));
        assert!(result.is_ok(), "{content_type}: {result:?}");
    }
}

#[test]
fn other_content_types_are_not_a_page() {
    for content_type in [
        "text/plain",
        "application/pdf",
        "application/json",
        "application/xml",
        "application/rss+xml",
        "image/png",
        "text/htmlx",
        "text/plain; note=text/html",
    ] {
        assert_eq!(
            extract_typed(Some(content_type)),
            Err(FullTextError::NotPage),
            "{content_type}"
        );
    }
}

#[test]
fn a_missing_content_type_is_accepted() {
    let content = extract_typed(None).unwrap();
    assert!(content.contains("quick brown fox"), "{content}");
}

#[test]
fn a_page_without_a_declared_encoding_is_utf8() {
    assert_decodes(chinese_document("").into_bytes(), HTML);
}

#[test]
fn the_header_charset_decodes_the_page() {
    assert_decodes(big5(&chinese_document("")), "text/html; charset=big5");
}

#[test]
fn a_quoted_header_charset_decodes_the_page() {
    assert_decodes(big5(&chinese_document("")), r#"text/html; charset="Big5""#);
}

#[test]
fn a_meta_charset_decodes_the_page() {
    let head = r#"<meta charset="big5">"#;
    assert_decodes(big5(&chinese_document(head)), HTML);
}

#[test]
fn an_http_equiv_charset_decodes_the_page() {
    let head = r#"<meta http-equiv="Content-Type" content="text/html; charset=big5">"#;
    assert_decodes(big5(&chinese_document(head)), HTML);
}

#[test]
fn a_utf8_bom_beats_the_header_charset() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend_from_slice(chinese_document("").as_bytes());
    assert_decodes(bytes, "text/html; charset=big5");
}

fn utf16_le(text: &str) -> Vec<u8> {
    let mut bytes = b"\xFF\xFE".to_vec();
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

#[test]
fn a_utf16_bom_decodes_the_page() {
    assert_decodes(utf16_le(&chinese_document("")), "text/html; charset=utf-8");
}

#[test]
fn the_header_charset_beats_the_meta_charset() {
    let head = r#"<meta charset="utf-8">"#;
    assert_decodes(big5(&chinese_document(head)), "text/html; charset=big5");
}

#[test]
fn an_unknown_header_charset_leaves_the_meta_charset_to_decide() {
    let head = r#"<meta charset="big5">"#;
    assert_decodes(
        big5(&chinese_document(head)),
        "text/html; charset=x-no-such-label",
    );
}

fn document_with_charset_label_ending_at(end: usize) -> String {
    let meta = "<meta charset=big5>";
    let around = "<html><head><!---->".len() + meta.len() - ">".len();
    let padding = "x".repeat(end - around);
    let document = chinese_document(&format!("<!--{padding}-->{meta}"));
    assert_eq!(document.find("big5>").unwrap() + "big5".len(), end);
    document
}

#[test]
fn a_meta_charset_ending_at_byte_4096_counts() {
    let document = document_with_charset_label_ending_at(SCAN_WINDOW);
    assert_decodes(big5(&document), HTML);
}

#[test]
fn a_meta_charset_reaching_past_byte_4096_is_ignored() {
    let document = document_with_charset_label_ending_at(SCAN_WINDOW + 1);
    let result = extract(page(big5(&document), Some(HTML)));
    assert!(
        !result
            .as_ref()
            .is_ok_and(|content| content.contains(CHINESE)),
        "{result:?}"
    );
}

#[test]
fn a_utf16_label_in_a_meta_tag_means_utf8() {
    for label in ["utf-16", "UTF-16LE", "utf-16be"] {
        let head = format!(r#"<meta charset="{label}">"#);
        assert_decodes(chinese_document(&head).into_bytes(), HTML);
    }
}

fn counted_tags(html: &str) -> usize {
    html.as_bytes()
        .windows(2)
        .filter(|pair| pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || pair[1] == b'/'))
        .count()
}

fn document_with_tags(total: usize, filler: &str, extra: &str) -> String {
    let body = format!("<p>{}</p><p>{}</p>{extra}", prose(), prose());
    let base = counted_tags(&document("", &body));
    let per_filler = counted_tags(filler);
    let missing = total - base;
    let padding = filler.repeat(missing / per_filler) + &"<br>".repeat(missing % per_filler);
    let html = document("", &format!("{body}{padding}"));
    assert_eq!(counted_tags(&html), total);
    html
}

fn extract_html(html: String) -> Result<String, FullTextError> {
    extract(page(html.into_bytes(), Some(HTML)))
}

#[test]
fn a_page_with_exactly_10000_tags_is_extracted() {
    let result = extract_html(document_with_tags(TAG_LIMIT, "<br>", ""));
    assert!(result.unwrap().contains("quick brown fox"));
}

#[test]
fn a_page_with_10001_tags_is_too_complex() {
    let result = extract_html(document_with_tags(TAG_LIMIT + 1, "<br>", ""));
    assert_eq!(result, Err(FullTextError::TooComplex));
}

#[test]
fn closing_tags_count_towards_the_limit() {
    let result = extract_html(document_with_tags(TAG_LIMIT + 1, "</i>", ""));
    assert_eq!(result, Err(FullTextError::TooComplex));
}

#[test]
fn capital_tags_count_towards_the_limit() {
    let result = extract_html(document_with_tags(TAG_LIMIT + 1, "<BR>", ""));
    assert_eq!(result, Err(FullTextError::TooComplex));
}

#[test]
fn a_less_than_sign_before_other_characters_is_not_a_tag() {
    let not_tags = "a < b <3 <= <! --> <?x <中 ".repeat(1_000);
    let result = extract_html(document_with_tags(TAG_LIMIT, "<br>", &not_tags));
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn tags_are_counted_after_decoding() {
    let bytes = utf16_le(&document_with_tags(TAG_LIMIT + 1, "<br>", ""));
    let result = extract(page(bytes, Some(HTML)));
    assert_eq!(result, Err(FullTextError::TooComplex));
}

#[test]
fn deeply_nested_tables_under_the_limit_do_not_overflow_the_stack() {
    let nested = "<table><tr><td>".repeat(1_000);
    let html = format!("<html><body>{nested}{}</body></html>", prose());
    assert!(counted_tags(&html) <= TAG_LIMIT);
    let result = thread::Builder::new()
        .stack_size(SMALL_CALLER_STACK)
        .spawn(move || extract_html(html))
        .unwrap()
        .join()
        .unwrap();
    assert!(
        !matches!(
            result,
            Err(FullTextError::TooComplex | FullTextError::Internal)
        ),
        "{result:?}"
    );
}

#[test]
fn a_page_without_any_text_has_no_article() {
    for html in [
        "",
        "<html><body></body></html>",
        "<html><body> \n\t </body></html>",
        "<html><body><script>var text = 'hidden';</script></body></html>",
    ] {
        assert_eq!(
            extract_html(html.to_owned()),
            Err(FullTextError::NoText),
            "{html:?}"
        );
    }
}

#[test]
fn a_page_whose_article_is_blank_has_no_text() {
    let html = document("", r#"<p><img src="a.png" alt="a"></p>"#);
    assert_eq!(extract_html(html), Err(FullTextError::NoText));
}

#[test]
fn a_very_short_article_is_not_refused() {
    let content = extract_html(document("", "<p>Short note.</p>")).unwrap();
    assert!(content.contains("Short note."), "{content}");
}

fn serve(reply: impl Fn() -> Reply + Send + 'static) -> TestServer {
    TestServer::start(move |_| reply())
}

fn fetch_from(server: &TestServer, path: &str) -> Result<String, FullTextError> {
    fetch(&server.fetcher(), &server.url(path))
}

fn html_reply(body: &[u8], content_type: &str) -> Reply {
    response("200 OK", &[("Content-Type", content_type)], body)
}

#[test]
fn fetching_returns_the_article_of_the_page() {
    let server = serve(|| html_reply(plain_document().as_bytes(), HTML));
    let content = fetch_from(&server, "/post").unwrap();
    assert!(content.contains("quick brown fox"), "{content}");
}

#[test]
fn fetching_decodes_by_the_response_charset() {
    let bytes = big5(&chinese_document(""));
    let server = serve(move || html_reply(&bytes, "text/html; charset=big5"));
    let content = fetch_from(&server, "/post").unwrap();
    assert!(content.contains(CHINESE), "{content}");
}

#[test]
fn fetching_refuses_what_is_not_a_page() {
    let server = serve(|| html_reply(b"%PDF-1.7", "application/pdf"));
    assert_eq!(fetch_from(&server, "/a.pdf"), Err(FullTextError::NotPage));
}

#[test]
fn relative_links_and_images_resolve_against_the_address_after_redirects() {
    let body = format!(
        r#"<p>{0} <a href="next">next</a> <a href="../up">up</a></p><p><img src="pic.png" alt="pic"> {0}</p>"#,
        prose()
    );
    let html = document("", &body);
    let server = TestServer::start(move |request| match request.path.as_str() {
        "/start" => redirect("/deep/dir/article"),
        _ => html_reply(html.as_bytes(), HTML),
    });
    let content = fetch_from(&server, "/start").unwrap();
    for (attribute, path) in [
        ("href", "/deep/dir/next"),
        ("href", "/deep/up"),
        ("src", "/deep/dir/pic.png"),
    ] {
        let expected = format!(r#"{attribute}="{}""#, server.url(path));
        assert!(content.contains(&expected), "{expected}: {content}");
    }
}

#[test]
fn an_http_error_status_is_passed_through() {
    let server = serve(|| response("403 Forbidden", &[("Content-Type", HTML)], b"no"));
    assert_eq!(
        fetch_from(&server, "/post"),
        Err(FullTextError::Fetch(FetchError::Status(403)))
    );
}

#[test]
fn a_page_over_the_size_limit_is_passed_through_as_too_large() {
    let counter = Arc::new(AtomicUsize::new(0));
    let server = serve(move || endless(false, &counter));
    assert_eq!(
        fetch_from(&server, "/post"),
        Err(FullTextError::Fetch(FetchError::TooLarge))
    );
}

#[test]
fn a_page_one_byte_over_ten_mebibytes_is_too_large() {
    let body = vec![b'x'; usize::try_from(FEED_LIMIT).unwrap() + 1];
    let server = serve(move || html_reply(&body, "text/plain"));
    assert_eq!(
        fetch_from(&server, "/post"),
        Err(FullTextError::Fetch(FetchError::TooLarge))
    );
}

#[test]
fn a_page_is_asked_for_without_conditions() {
    let server = serve(|| html_reply(plain_document().as_bytes(), HTML));
    fetch_from(&server, "/post").unwrap();
    let request = &server.requests()[0];
    assert_eq!(request.header("if-none-match"), None);
    assert_eq!(request.header("if-modified-since"), None);
}

#[test]
fn a_private_address_is_blocked() {
    let server = serve(|| html_reply(plain_document().as_bytes(), HTML));
    let url = Url::parse(&format!("http://{}/post", server.address())).unwrap();
    assert_eq!(
        fetch(&server.fetcher(), &url),
        Err(FullTextError::Fetch(FetchError::Blocked))
    );
    assert!(server.requests().is_empty());
}

#[test]
fn a_redirect_to_a_private_address_is_blocked() {
    let server = serve(|| redirect("http://169.254.169.254/latest"));
    assert_eq!(
        fetch_from(&server, "/post"),
        Err(FullTextError::Fetch(FetchError::Blocked))
    );
}
