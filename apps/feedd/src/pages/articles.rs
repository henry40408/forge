use crate::full_text::FullTextError;
use crate::html::{self, feed_display_name, site_icon};
use crate::store::articles::ArticleSummary;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, icon_label, time_element};
use url::Url;

const EMPTY_TITLE: Text = Text {
    en: "(untitled)",
    zh: "（無標題）",
};
const NO_ARTICLES: Text = Text {
    en: "No articles yet.",
    zh: "還沒有文章。",
};
const READ: Text = Text {
    en: " (read)",
    zh: "（已讀）",
};
const READ_ORIGINAL: Text = Text {
    en: "Read the original",
    zh: "閱讀原文",
};
const GET_FULL_TEXT: Text = Text {
    en: "Get the full text",
    zh: "抓取全文",
};
const FULL_TEXT_NOTE: Text = Text {
    en: "Full text taken from the original page. It may be incomplete.",
    zh: "這是從原網頁抓取的全文，可能不完整。",
};
const SHOW_FEED_VERSION: Text = Text {
    en: "Show the feed version",
    zh: "改回 feed 的內容",
};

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

pub enum FullTextState {
    Unavailable,
    Offered { error: Option<FullTextError> },
    Shown,
}

pub struct Detail {
    pub row: Row,
    pub body: String,
    pub original_url: Option<Url>,
    pub full_text: FullTextState,
}

pub fn article_page(viewer: Viewer, detail: &Detail) -> Html<String> {
    let title = display_title(&detail.row.summary.title, viewer.lang);
    let body = format!(
        r#"<article data-remember-position><h1>{}</h1><p class="meta">{}</p>{}{}{}</article>"#,
        escape(title),
        article_meta(&detail.row),
        detail.body,
        full_text_controls(detail, viewer.lang),
        original_link(detail.original_url.as_ref(), viewer.lang),
    );
    html::page(title, "", viewer, &body)
}

pub fn no_articles(lang: Lang) -> String {
    format!("<p>{}</p>", NO_ARTICLES.get(lang))
}

pub fn read_marker(lang: Lang) -> String {
    format!(r#"<span class="visually-hidden">{}</span>"#, READ.get(lang))
}

pub fn article_item(item: &ItemView, followed_by: &str, lang: Lang) -> String {
    let title = escape(display_title(item.title, lang));
    let (class, link) = if item.is_read {
        (r#" class="muted""#, format!("{title}{}", read_marker(lang)))
    } else {
        ("", format!("<strong>{title}</strong>"))
    };
    format!(
        r#"<li{class}><a href="/articles/{}">{link}</a> <span class="meta">{}</span>{followed_by}</li>"#,
        item.id,
        time_element(item.published_at),
    )
}

fn article_meta(row: &Row) -> String {
    format!(
        r#"<a href="/sites/{}">{}</a> · {}"#,
        row.summary.feed_id,
        icon_label(&icon(row), &feed_name(row)),
        time_element(row.summary.published_at),
    )
}

fn icon(row: &Row) -> String {
    site_icon(row.summary.feed_id, row.icon_version, &feed_name(row))
}

fn feed_name(row: &Row) -> String {
    feed_display_name(&row.summary.feed_title, &row.summary.feed_url)
}

fn original_link(url: Option<&Url>, lang: Lang) -> String {
    url.map(|url| {
        format!(
            r#"<p><a href="{}" target="_blank" rel="noopener noreferrer">{}</a></p>"#,
            escape(url.as_str()),
            READ_ORIGINAL.get(lang)
        )
    })
    .unwrap_or_default()
}

fn full_text_controls(detail: &Detail, lang: Lang) -> String {
    let id = detail.row.summary.id;
    match &detail.full_text {
        FullTextState::Unavailable => String::new(),
        FullTextState::Offered { error } => format!(
            "{}{}",
            error
                .as_ref()
                .map(|error| full_text_alert(error, lang))
                .unwrap_or_default(),
            post_button(
                &format!("/articles/{id}/full-text"),
                GET_FULL_TEXT.get(lang)
            ),
        ),
        FullTextState::Shown => format!(
            r#"<p class="meta">{}</p>{}"#,
            FULL_TEXT_NOTE.get(lang),
            post_button(
                &format!("/articles/{id}/full-text/delete"),
                SHOW_FEED_VERSION.get(lang)
            ),
        ),
    }
}

fn full_text_alert(error: &FullTextError, lang: Lang) -> String {
    let reason = error.message(lang);
    let sentence = match lang {
        Lang::En => format!("Could not get the full text: {reason}"),
        Lang::ZhHant => format!("抓不到全文：{reason}"),
    };
    format!(
        r#"<p role="alert" id="full-text">{}</p>"#,
        escape(&sentence)
    )
}

fn post_button(action: &str, label: &str) -> String {
    format!(
        r#"<form method="post" action="{action}" data-replace-page="full-text"><button type="submit">{label}</button></form>"#
    )
}

pub fn display_title(title: &str, lang: Lang) -> &str {
    if title.trim().is_empty() {
        return EMPTY_TITLE.get(lang);
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::Lang;

    const SIGNED_IN: Viewer = Viewer {
        can_log_out: true,
        is_admin: false,
        lang: Lang::ZhHant,
    };
    use crate::sanitize::{ArticleHtml, sanitize_article};

    fn sanitized(html: &str, base: Option<&Url>, article_id: i64, lang: Lang) -> String {
        sanitize_article(&ArticleHtml {
            html,
            base,
            article_id,
            full_text_at: None,
            lang,
        })
    }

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

    fn render(detail: &Detail) -> String {
        let html = article_page(SIGNED_IN, detail).0;
        ui::assert_contract(&html);
        html
    }

    fn item(title: &str, is_read: bool) -> String {
        article_item(
            &ItemView {
                id: 7,
                title,
                published_at: 1_700_000_000,
                is_read,
            },
            "",
            Lang::ZhHant,
        )
    }

    #[test]
    fn unread_item_shows_a_bold_title_then_the_time() {
        assert_eq!(
            item("hello", false),
            r#"<li><a href="/articles/7"><strong>hello</strong></a> <span class="meta"><time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time></span></li>"#
        );
    }

    #[test]
    fn read_item_is_muted_and_says_read_to_screen_readers_inside_the_link() {
        assert_eq!(
            item("hello", true),
            r#"<li class="muted"><a href="/articles/7">hello<span class="visually-hidden">（已讀）</span></a> <span class="meta"><time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time></span></li>"#
        );
    }

    #[test]
    fn unread_item_has_no_read_marker() {
        assert!(!item("hello", false).contains("已讀"));
    }

    #[test]
    fn item_title_is_escaped_and_blank_title_gets_placeholder() {
        assert!(item("<b>x</b>", false).contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(item("  ", false).contains(EMPTY_TITLE.zh));
    }

    #[test]
    fn article_meta_links_the_site_page_around_icon_and_name() {
        let detail = Detail {
            row: row("a"),
            body: String::new(),
            original_url: None,
            full_text: FullTextState::Unavailable,
        };
        let html = render(&detail);
        assert!(html.contains(
            r#"<p class="meta"><a href="/sites/3"><span><span class="icon" aria-hidden="true">F</span><span>Feed</span></span></a> · <time"#
        ));
    }

    #[test]
    fn article_page_marks_no_link_as_current() {
        let detail = Detail {
            row: row("a"),
            body: String::new(),
            original_url: None,
            full_text: FullTextState::Unavailable,
        };
        assert!(!render(&detail).contains("aria-current"));
    }

    #[test]
    fn article_without_original_url_has_no_original_link() {
        let detail = Detail {
            row: row("a"),
            body: "<p>b</p>".into(),
            original_url: None,
            full_text: FullTextState::Unavailable,
        };
        let html = render(&detail);
        assert!(html.contains("<p>b</p>"));
        assert!(!html.contains("閱讀原文"));
    }

    const RICH_BODY: &str = r#"<h2 class="x" style="color:red" onclick="a()">Heading</h2><p id="y">text <small>small</small> <code>code</code></p><pre>fn main() {}</pre><table><tr><td>cell</td></tr></table><ul><li>item</li></ul><figure><img src="https://img.example.net/a.png" alt="x"><figcaption>caption</figcaption></figure><blockquote>quote</blockquote><script>alert(1)</script><style>p{}</style><p>write style="x" or class="y" in text</p>"#;

    const FOOTNOTED_BODY: &str = r##"<p>one<sup id="r1"><a href="#n1">1</a></sup> two<sup id="r2"><a href="#n2">2</a></sup> again<sup id="r3"><a href="#n1">1</a></sup></p><ol><li id="n1"><p>first <a href="#r1">↩</a></p></li><li id="n2">second <a href="#r2">↩</a></li></ol>"##;

    #[test]
    fn article_with_footnote_popovers_satisfies_the_contract() {
        let base = Url::parse("https://example.com/post").unwrap();
        let detail = Detail {
            row: row("a"),
            body: sanitized(FOOTNOTED_BODY, Some(&base), 7, Lang::ZhHant),
            original_url: Some(base),
            full_text: FullTextState::Unavailable,
        };
        let html = render(&detail);
        assert_eq!(
            html.matches(r#"<button type="button" popovertarget="note-"#)
                .count(),
            3
        );
        assert_eq!(html.matches(r#"popovertarget="note-7-1""#).count(), 2);
        assert_eq!(html.matches(r#"popovertarget="note-7-2""#).count(), 1);
        assert_eq!(html.matches(r#"<div popover="" id="note-7-"#).count(), 2);
        let article = &html[html.find("<article ").unwrap()..html.find("</article>").unwrap()];
        assert!(article.contains(r#"<div popover="" id="note-7-2"><p>second</p></div><p><a href="https://example.com/post" target="_blank" rel="noopener noreferrer">閱讀原文</a></p>"#));
    }

    #[test]
    fn article_page_asks_to_remember_the_reading_position_once() {
        let detail = Detail {
            row: row("a"),
            body: sanitized(
                "<article data-remember-position><p>b</p></article>",
                None,
                7,
                Lang::ZhHant,
            ),
            original_url: None,
            full_text: FullTextState::Unavailable,
        };
        let html = render(&detail);
        assert_eq!(html.matches("data-remember-position").count(), 1);
        assert!(html.contains("<article data-remember-position><h1>"));
    }

    #[test]
    fn article_with_a_rich_sanitized_body_satisfies_the_contract() {
        let detail = Detail {
            row: row("a"),
            body: sanitized(RICH_BODY, None, 7, Lang::ZhHant),
            original_url: None,
            full_text: FullTextState::Unavailable,
        };
        let html = render(&detail);
        assert!(html.contains(r#"<pre tabindex="0">fn main() {}</pre>"#));
        assert!(html.contains("<figcaption>caption</figcaption>"));
        assert!(html.contains(r#"write style="x" or class="y" in text"#));
        assert!(!html.contains("alert(1)"));
    }
}
