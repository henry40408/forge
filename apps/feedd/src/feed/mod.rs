pub mod date;
pub mod decode;
mod parse;

use url::Url;

#[derive(Debug, PartialEq, Eq)]
pub enum FeedError {
    NotFeed,
    InvalidXml,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedFeed {
    pub title: String,
    pub site_url: Url,
    pub icon_url: Option<Url>,
    pub entries: Vec<ParsedEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedEntry {
    pub key: String,
    pub id: Option<String>,
    pub title: Option<String>,
    pub link: Option<Url>,
    pub published: Option<i64>,
    pub content: Option<String>,
}

pub fn parse_feed(bytes: &[u8], feed_url: &Url) -> Result<ParsedFeed, FeedError> {
    parse::parse_feed(&decode::to_utf8(bytes), feed_url)
}
