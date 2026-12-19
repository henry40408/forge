use crate::html::{self, escape, feed_display_name, site_icon, time_element};
use crate::store::articles::ArticleSummary;
use axum::response::Html;
use url::Url;

const EMPTY_TITLE: &str = "（無標題）";
pub const NO_ARTICLES: &str = "<p>還沒有文章。</p>";

pub struct Row {
    pub summary: ArticleSummary,
    pub icon_version: Option<i64>,
}

pub struct ItemView<'a> {
    pub id: i64,
    pub title: &'a str,
    pub published_at: i64,
    pub is_read: bool,
}

pub struct Detail {
    pub row: Row,
    pub body: String,
    pub original_url: Option<Url>,
}

pub fn article_page(can_log_out: bool, detail: &Detail) -> Html<String> {
    let title = display_title(&detail.row.summary.title);
    let body = format!(
        r#"<article><h1>{}</h1><p class="meta">{}</p>{}{}</article>"#,
        escape(title),
        article_meta(&detail.row),
        detail.body,
        original_link(detail.original_url.as_ref()),
    );
    html::page(title, can_log_out, &body)
}

pub fn article_item(item: &ItemView) -> String {
    let class = if item.is_read { r#" class="read""# } else { "" };
    format!(
        r#"<li{class}><a href="/articles/{}">{}</a> <span class="meta">{}</span></li>"#,
        item.id,
        escape(display_title(item.title)),
        time_element(item.published_at),
    )
}

fn article_meta(row: &Row) -> String {
    format!(
        r#"<a href="/sites/{}">{}{}</a> · {}"#,
        row.summary.feed_id,
        icon(row),
        escape(&feed_name(row)),
        time_element(row.summary.published_at),
    )
}

fn icon(row: &Row) -> String {
    site_icon(row.summary.feed_id, row.icon_version, &feed_name(row))
}

fn feed_name(row: &Row) -> String {
    feed_display_name(&row.summary.feed_title, &row.summary.feed_url)
}

fn original_link(url: Option<&Url>) -> String {
    url.map(|url| {
        format!(
            r#"<p><a href="{}" rel="noopener noreferrer">閱讀原文</a></p>"#,
            escape(url.as_str())
        )
    })
    .unwrap_or_default()
}

fn display_title(title: &str) -> &str {
    if title.trim().is_empty() {
        return EMPTY_TITLE;
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(title: &str, url: Option<&str>) -> ArticleSummary {
        ArticleSummary {
            id: 7,
            feed_id: 3,
            feed_title: "Feed".into(),
            feed_url: "https://example.com/feed.xml".into(),
            title: title.into(),
            url: url.map(Into::into),
            published_at: 1_700_000_000,
        }
    }

    fn row(title: &str) -> Row {
        Row {
            summary: summary(title, None),
            icon_version: None,
        }
    }

    fn item(title: &str, is_read: bool) -> String {
        article_item(&ItemView {
            id: 7,
            title,
            published_at: 1_700_000_000,
            is_read,
        })
    }

    #[test]
    fn unread_item_has_no_class_and_shows_title_then_time() {
        assert_eq!(
            item("hello", false),
            r#"<li><a href="/articles/7">hello</a> <span class="meta"><time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time></span></li>"#
        );
    }

    #[test]
    fn read_item_carries_the_read_class() {
        assert!(item("hello", true).starts_with(r#"<li class="read"><a href="/articles/7">"#));
    }

    #[test]
    fn item_title_is_escaped_and_blank_title_gets_placeholder() {
        assert!(item("<b>x</b>", false).contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(item("  ", false).contains(EMPTY_TITLE));
    }

    #[test]
    fn article_meta_links_the_site_page_around_icon_and_name() {
        let detail = Detail {
            row: row("a"),
            body: String::new(),
            original_url: None,
        };
        let html = article_page(true, &detail).0;
        assert!(html.contains(
            r#"<p class="meta"><a href="/sites/3"><span class="icon" aria-hidden="true">F</span>Feed</a> · <time"#
        ));
    }

    #[test]
    fn article_without_original_url_has_no_original_link() {
        let detail = Detail {
            row: row("a"),
            body: "<p>b</p>".into(),
            original_url: None,
        };
        let html = article_page(true, &detail).0;
        assert!(html.contains("<p>b</p>"));
        assert!(!html.contains("閱讀原文"));
    }
}
