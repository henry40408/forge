use crate::built_size;
use crate::net::{Conditional, FEED_LIMIT, FetchError, Fetched, Fetcher};
use dom_smoothie::Readability;
use encoding_rs::{Encoding, UTF_8};
use std::thread;
use ui::{Lang, Text};
use url::Url;

const TAG_LIMIT: usize = 10_000;
const BUILT_LIMIT: usize = 25_000;
const CHARSET_SCAN: usize = 4096;
const EXTRACT_STACK: usize = 16 * 1024 * 1024;
const PAGE_TYPES: [&str; 2] = ["text/html", "application/xhtml+xml"];

#[derive(Debug, PartialEq, Eq)]
pub enum FullTextError {
    Fetch(FetchError),
    NotPage,
    TooComplex,
    NoText,
    Internal,
}

impl FullTextError {
    pub fn code(&self) -> String {
        let code = match self {
            FullTextError::Fetch(error) => return error.code(),
            FullTextError::NotPage => "not-page",
            FullTextError::TooComplex => "too-complex",
            FullTextError::NoText => "no-text",
            FullTextError::Internal => "internal",
        };
        code.to_owned()
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [
            FullTextError::NotPage,
            FullTextError::TooComplex,
            FullTextError::NoText,
            FullTextError::Internal,
        ]
        .into_iter()
        .find(|error| error.code() == code)
        .or_else(|| FetchError::from_code(code).map(FullTextError::Fetch))
    }

    pub fn message(&self, lang: Lang) -> String {
        let text = match self {
            FullTextError::Fetch(error) => return error.message(lang),
            FullTextError::NotPage => Text {
                en: "The address is not a web page",
                zh: "這個網址不是網頁",
            },
            FullTextError::TooComplex => Text {
                en: "The page is too complex",
                zh: "網頁太複雜",
            },
            FullTextError::NoText => Text {
                en: "No article text found on the page",
                zh: "網頁裡找不到文章內容",
            },
            FullTextError::Internal => Text {
                en: "Internal error while processing the page",
                zh: "處理網頁時發生內部錯誤",
            },
        };
        text.get(lang).to_owned()
    }
}

pub struct Page {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    pub final_url: Url,
}

pub fn fetch(fetcher: &Fetcher, url: &Url) -> Result<String, FullTextError> {
    let fetched = fetcher
        .get(url, &Conditional::default(), FEED_LIMIT)
        .map_err(FullTextError::Fetch)?;
    let Fetched::Body {
        bytes,
        content_type,
        final_url,
        ..
    } = fetched
    else {
        return Err(FullTextError::Internal);
    };
    extract(Page {
        bytes,
        content_type,
        final_url,
    })
}

pub fn extract(page: Page) -> Result<String, FullTextError> {
    let worker = thread::Builder::new()
        .stack_size(EXTRACT_STACK)
        .spawn(move || extract_here(&page))
        .map_err(|_| FullTextError::Internal)?;
    worker.join().map_err(|_| FullTextError::Internal)?
}

fn extract_here(page: &Page) -> Result<String, FullTextError> {
    let content_type = page.content_type.as_deref();
    if content_type.is_some_and(|value| !is_page_type(value)) {
        return Err(FullTextError::NotPage);
    }
    let html = decode(&page.bytes, content_type);
    if count_tags(&html) > TAG_LIMIT || built_size::exceeds(&html, BUILT_LIMIT) {
        return Err(FullTextError::TooComplex);
    }
    readable(html, &page.final_url)
}

fn is_page_type(content_type: &str) -> bool {
    let media_type = content_type.split(';').next().unwrap_or_default().trim();
    PAGE_TYPES
        .iter()
        .any(|page_type| media_type.eq_ignore_ascii_case(page_type))
}

fn decode(bytes: &[u8], content_type: Option<&str>) -> String {
    let encoding = content_type
        .and_then(|value| charset_of(value.as_bytes()))
        .or_else(|| meta_charset(bytes))
        .unwrap_or(UTF_8);
    encoding.decode(bytes).0.into_owned()
}

fn meta_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = bytes[..bytes.len().min(CHARSET_SCAN)].to_ascii_lowercase();
    head.split(|byte| *byte == b'<')
        .filter(|tag| tag.starts_with(b"meta"))
        .filter_map(|tag| tag.split(|byte| *byte == b'>').next())
        .find_map(charset_of)
        .map(Encoding::output_encoding)
}

fn charset_of(value: &[u8]) -> Option<&'static Encoding> {
    const NAME: &[u8] = b"charset";
    let position = value
        .windows(NAME.len())
        .position(|window| window.eq_ignore_ascii_case(NAME))?;
    let after_name = value[position + NAME.len()..].trim_ascii_start();
    let mut label = after_name.strip_prefix(b"=")?.trim_ascii_start();
    if let [b'"' | b'\'', quoted @ ..] = label {
        label = quoted;
    }
    let end = label
        .iter()
        .position(|byte| matches!(byte, b'"' | b'\'' | b';' | b'/') || byte.is_ascii_whitespace())
        .unwrap_or(label.len());
    Encoding::for_label(&label[..end])
}

fn count_tags(html: &str) -> usize {
    html.as_bytes()
        .windows(2)
        .filter(|pair| pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || pair[1] == b'/'))
        .count()
}

fn readable(html: String, url: &Url) -> Result<String, FullTextError> {
    let article = Readability::new(html, Some(url.as_str()), None)
        .and_then(|mut readability| readability.parse())
        .map_err(|_| FullTextError::NoText)?;
    if article.text_content.trim().is_empty() {
        return Err(FullTextError::NoText);
    }
    let content = article.content.to_string();
    if built_size::exceeds(&content, BUILT_LIMIT) {
        return Err(FullTextError::TooComplex);
    }
    Ok(content)
}
