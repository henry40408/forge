use crate::html::{self, escape, fallback_icon, feed_display_name, time_element};
use crate::store::articles::{ArticleSummary, Cursor};
use axum::response::Html;
use url::Url;

const EMPTY_TITLE: &str = "（無標題）";
const NO_ARTICLES: &str = "<p>還沒有文章。</p>";
const NO_SUBSCRIPTIONS: &str = r#"<p>還沒有任何訂閱。到<a href="/subscriptions">管理訂閱</a>貼上 feed 網址，或匯入 OPML 檔。</p>"#;

pub struct Row {
    pub summary: ArticleSummary,
    pub icon_version: Option<i64>,
}

pub struct Listing {
    pub rows: Vec<Row>,
    pub older: Option<Cursor>,
    pub subscribed: bool,
}

pub struct Detail {
    pub row: Row,
    pub body: String,
    pub original_url: Option<Url>,
}

pub fn list_page(can_log_out: bool, listing: &Listing) -> Html<String> {
    html::page("feed-reader", can_log_out, &list_body(listing))
}

pub fn article_page(can_log_out: bool, detail: &Detail) -> Html<String> {
    let title = display_title(&detail.row.summary.title);
    let body = format!(
        r#"<article><h1>{}</h1><p class="meta">{}</p>{}{}</article>"#,
        escape(title),
        meta(&detail.row),
        detail.body,
        original_link(detail.original_url.as_ref()),
    );
    html::page(title, can_log_out, &body)
}

fn list_body(listing: &Listing) -> String {
    if listing.rows.is_empty() {
        return format!("<h1>文章</h1>{}", empty_message(listing.subscribed));
    }
    let items: String = listing.rows.iter().map(list_item).collect();
    let older = listing.older.as_ref().map(older_link).unwrap_or_default();
    format!(r#"<h1>文章</h1><ul class="list">{items}</ul>{older}"#)
}

fn empty_message(subscribed: bool) -> &'static str {
    if subscribed {
        return NO_ARTICLES;
    }
    NO_SUBSCRIPTIONS
}

fn list_item(row: &Row) -> String {
    format!(
        r#"<li><div class="meta">{}</div><a href="/articles/{}">{}</a></li>"#,
        meta(row),
        row.summary.id,
        escape(display_title(&row.summary.title)),
    )
}

fn meta(row: &Row) -> String {
    format!(
        r#"{}{} · {}"#,
        icon(row),
        escape(&feed_name(row)),
        time_element(row.summary.published_at),
    )
}

fn icon(row: &Row) -> String {
    match row.icon_version {
        Some(version) => format!(
            r#"<img class="icon" src="/favicons/{}?v={version}" alt="" width="16" height="16">"#,
            row.summary.feed_id
        ),
        None => fallback_icon(&feed_name(row)),
    }
}

fn feed_name(row: &Row) -> String {
    feed_display_name(&row.summary.feed_title, &row.summary.feed_url)
}

fn older_link(cursor: &Cursor) -> String {
    format!(
        r#"<p><a href="/?before={}.{}">較舊的文章</a></p>"#,
        cursor.published_at, cursor.id
    )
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

    #[test]
    fn list_rows_render_time_element() {
        let listing = Listing {
            rows: vec![row("a")],
            older: None,
            subscribed: true,
        };
        let html = list_page(false, &listing).0;
        assert!(
            html.contains(r#"<time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time>"#)
        );
    }

    #[test]
    fn empty_list_without_subscriptions_points_to_subscriptions() {
        let listing = Listing {
            rows: Vec::new(),
            older: None,
            subscribed: false,
        };
        let html = list_page(true, &listing).0;
        assert!(html.contains(r#"<a href="/subscriptions">管理訂閱</a>"#));
    }

    #[test]
    fn empty_list_with_subscriptions_says_no_articles_yet() {
        let listing = Listing {
            rows: Vec::new(),
            older: None,
            subscribed: true,
        };
        let html = list_page(true, &listing).0;
        assert!(html.contains("還沒有文章"));
        assert!(!html.contains("還沒有任何訂閱"));
    }

    #[test]
    fn untitled_rows_get_placeholder_and_escaped_title() {
        let listing = Listing {
            rows: vec![row("  "), row("<b>x</b>")],
            older: None,
            subscribed: true,
        };
        let html = list_page(false, &listing).0;
        assert!(html.contains(EMPTY_TITLE));
        assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"));
    }

    #[test]
    fn older_link_carries_cursor() {
        let listing = Listing {
            rows: vec![row("a")],
            older: Some(Cursor {
                published_at: 5,
                id: 9,
            }),
            subscribed: true,
        };
        let html = list_page(false, &listing).0;
        assert!(html.contains(r#"href="/?before=5.9""#));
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
