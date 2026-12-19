use crate::html::{self, feed_display_name};
use crate::store::subscriptions::Subscription;
use axum::response::Html;
use ui::{escape, fallback_icon, icon_label, image_icon, time_element};

const NO_TIME: &str = "—";

pub struct SubscriptionRow {
    pub subscription: Subscription,
    pub favicon_version: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: u32,
    pub skipped: u32,
}

#[derive(Default)]
pub struct Messages<'a> {
    pub import_summary: Option<ImportSummary>,
    pub subscribe_error: Option<&'a str>,
    pub subscribe_url: &'a str,
    pub import_error: Option<&'a str>,
}

pub fn display_name(subscription: &Subscription) -> String {
    feed_display_name(&subscription.title, &subscription.feed_url)
}

pub fn manage_page(
    can_log_out: bool,
    rows: &[SubscriptionRow],
    messages: &Messages,
) -> Html<String> {
    let notice = messages
        .import_summary
        .map(import_notice)
        .unwrap_or_default();
    let subscribe_error = alert(messages.subscribe_error);
    let subscribe_form = subscribe_form(messages.subscribe_url);
    let import_error = alert(messages.import_error);
    let list = subscription_list(rows);
    let body = format!(
        r#"<h1>管理訂閱</h1>{notice}<h2>訂閱</h2>{subscribe_error}{subscribe_form}<h2>OPML</h2>{import_error}{IMPORT_FORM}<p><a href="/subscriptions/export" download="subscriptions.opml">匯出 OPML</a></p><h2>訂閱清單</h2>{list}"#
    );
    html::page("管理訂閱", "/subscriptions", can_log_out, &body)
}

pub fn unsubscribe_page(can_log_out: bool, row: &SubscriptionRow) -> Html<String> {
    let subscription = &row.subscription;
    let label = row_label(row);
    let feed_url = escape(&subscription.feed_url);
    let action = format!("/subscriptions/{}/delete", subscription.feed_id);
    let body = format!(
        r#"<h1>取消訂閱</h1><p><strong>{label}</strong></p><p class="meta">{feed_url}</p><p>取消後，這個網站的文章會從你的列表消失。</p><form method="post" action="{action}"><button type="submit">取消訂閱</button></form><p><a href="/subscriptions">返回</a></p>"#
    );
    html::page("取消訂閱", "", can_log_out, &body)
}

const IMPORT_FORM: &str = r#"<form method="post" action="/subscriptions/import" enctype="multipart/form-data"><label>OPML 檔<input type="file" name="file" accept=".opml,.xml,text/x-opml,application/xml" required></label><button type="submit">匯入</button></form>"#;

fn subscribe_form(url: &str) -> String {
    let url = escape(url);
    format!(
        r#"<form method="post" action="/subscriptions"><label>網站或 feed 網址<input type="text" inputmode="url" autocapitalize="off" autocorrect="off" spellcheck="false" aria-describedby="url-help" name="url" required value="{url}" placeholder="https://example.com"></label><p class="meta" id="url-help">貼上網站網址或 feed 網址都可以。貼的是網站網址時，會從頁面找出第一個 RSS 或 Atom feed。</p><button type="submit">訂閱</button></form>"#
    )
}

fn alert(message: Option<&str>) -> String {
    match message {
        Some(message) => format!(r#"<p role="alert">{}</p>"#, escape(message)),
        None => String::new(),
    }
}

fn import_notice(summary: ImportSummary) -> String {
    let skipped = match summary.skipped {
        0 => String::new(),
        count => format!("，略過 {count} 個（網址無效、檔案內重複或已經訂閱）"),
    };
    format!(
        r#"<p role="status">已匯入 {} 個訂閱{skipped}。</p>"#,
        summary.imported
    )
}

fn subscription_list(rows: &[SubscriptionRow]) -> String {
    if rows.is_empty() {
        return "<p>還沒有任何訂閱。</p>".to_owned();
    }
    let items: String = rows.iter().map(list_item).collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}

fn list_item(row: &SubscriptionRow) -> String {
    let subscription = &row.subscription;
    let label = row_label(row);
    let site_url = escape(&subscription.site_url);
    let feed_url = escape(&subscription.feed_url);
    let status = status(subscription);
    let updated = updated_at(subscription.updated_at);
    let feed_id = subscription.feed_id;
    format!(
        r#"<li><div><a href="{site_url}">{label}</a></div><div class="meta">{feed_url}</div><div class="meta">{status} · 最後更新：{updated}</div><div><a href="/subscriptions/{feed_id}/delete">取消訂閱</a></div></li>"#
    )
}

fn row_label(row: &SubscriptionRow) -> String {
    icon_label(&icon(row), &display_name(&row.subscription))
}

fn icon(row: &SubscriptionRow) -> String {
    match row.favicon_version {
        Some(version) => image_icon(&format!(
            "/favicons/{}?v={version}",
            row.subscription.feed_id
        )),
        None => fallback_icon(&display_name(&row.subscription)),
    }
}

fn status(subscription: &Subscription) -> String {
    match subscription.fetch_status.as_str() {
        "ok" => "正常".to_owned(),
        "failed" => failure(subscription.fetch_error.as_deref()),
        _ => "等待第一次抓取".to_owned(),
    }
}

fn failure(reason: Option<&str>) -> String {
    let text = match reason {
        Some(reason) => format!("失敗：{}", escape(reason)),
        None => "失敗".to_owned(),
    };
    format!(r#"<span class="error">{text}</span>"#)
}

fn updated_at(timestamp: Option<i64>) -> String {
    timestamp.map_or_else(|| NO_TIME.to_owned(), time_element)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subscription(feed_id: i64, status: &str, error: Option<&str>) -> Subscription {
        Subscription {
            feed_id,
            feed_url: format!("https://feed{feed_id}.example/rss"),
            title: format!("Title {feed_id}"),
            site_url: format!("https://site{feed_id}.example/"),
            fetch_status: status.to_owned(),
            fetch_error: error.map(str::to_owned),
            updated_at: None,
        }
    }

    fn row(feed_id: i64, status: &str, error: Option<&str>) -> SubscriptionRow {
        SubscriptionRow {
            subscription: subscription(feed_id, status, error),
            favicon_version: None,
        }
    }

    fn render(rows: &[SubscriptionRow], messages: &Messages) -> String {
        let html = manage_page(true, rows, messages).0;
        ui::assert_contract(&html);
        html
    }

    fn render_unsubscribe(row: &SubscriptionRow) -> String {
        let html = unsubscribe_page(true, row).0;
        ui::assert_contract(&html);
        html
    }

    #[test]
    fn missing_update_time_is_a_dash() {
        assert_eq!(updated_at(None), "—");
    }

    #[test]
    fn list_item_marks_update_time_for_local_conversion() {
        let mut updated = row(1, "ok", None);
        updated.subscription.updated_at = Some(1_700_000_000);
        let html = render(&[updated], &Messages::default());
        assert!(html.contains(
            r#"正常 · 最後更新：<time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time>"#
        ));
    }

    #[test]
    fn list_item_shows_three_fetch_states() {
        let rows = [
            row(1, "ok", None),
            row(2, "failed", Some("伺服器回應 HTTP 503")),
            row(3, "pending", None),
        ];
        let html = render(&rows, &Messages::default());
        assert!(html.contains("正常 · 最後更新：—"));
        assert!(html.contains(r#"<span class="error">失敗：伺服器回應 HTTP 503</span>"#));
        assert!(html.contains("等待第一次抓取 · 最後更新：—"));
        assert!(html.contains(r#"<a href="/subscriptions/2/delete">取消訂閱</a>"#));
    }

    #[test]
    fn remote_strings_are_escaped() {
        let mut hostile = row(1, "failed", Some("<script>alert(1)</script>"));
        hostile.subscription.title = r#"<img src=x onerror="y">"#.to_owned();
        hostile.subscription.feed_url = r#"https://e.example/"><b>"#.to_owned();
        hostile.subscription.site_url = r#"https://s.example/"><i>"#.to_owned();
        let html = render(&[hostile], &Messages::default());
        for raw in ["<script>", "<img src=x", "\"><b>", "\"><i>"] {
            assert!(!html.contains(raw), "{raw}");
        }
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    }

    #[test]
    fn favicon_is_linked_when_present_else_first_letter() {
        let mut with_icon = row(7, "ok", None);
        with_icon.favicon_version = Some(42);
        let html = render(&[with_icon, row(8, "ok", None)], &Messages::default());
        assert!(html.contains(
            r#"<img class="icon" src="/favicons/7?v=42" alt="" width="16" height="16">"#
        ));
        assert!(html.contains(
            r#"<span class="icon" aria-hidden="true">T</span><span>Title 8</span></span>"#
        ));
        assert!(!html.contains("data:"));
    }

    #[test]
    fn empty_title_falls_back_to_feed_url() {
        let mut untitled = row(1, "pending", None);
        untitled.subscription.title = "  ".to_owned();
        let html = render(&[untitled], &Messages::default());
        assert!(html.contains(
            r#"<span class="icon" aria-hidden="true">h</span><span>https://feed1.example/rss</span></span></a>"#
        ));
    }

    fn ampersand_row(title: &str) -> SubscriptionRow {
        let mut feed = row(1, "ok", None);
        feed.subscription.title = title.to_owned();
        feed.subscription.feed_url = "https://feed.example/rss?a=1&b=2".to_owned();
        feed
    }

    #[test]
    fn ampersands_in_the_manage_page_are_escaped_exactly_once() {
        let html = render(
            &[ampersand_row("Q&A"), ampersand_row("")],
            &Messages::default(),
        );
        assert!(html.contains(r#"<div class="meta">https://feed.example/rss?a=1&amp;b=2</div>"#));
        assert!(html.contains("<span>Q&amp;A</span></span></a>"));
        assert!(html.contains("<span>https://feed.example/rss?a=1&amp;b=2</span></span></a>"));
        assert!(!html.contains("&amp;amp;"));
    }

    #[test]
    fn ampersands_in_the_unsubscribe_page_are_escaped_exactly_once() {
        let html = render_unsubscribe(&ampersand_row(""));
        assert!(html.contains(r#"<p class="meta">https://feed.example/rss?a=1&amp;b=2</p>"#));
        assert!(html.contains("<span>https://feed.example/rss?a=1&amp;b=2</span></span></strong>"));
        assert!(!html.contains("&amp;amp;"));
    }

    #[test]
    fn empty_list_shows_guidance() {
        let html = render(&[], &Messages::default());
        assert!(html.contains("<p>還沒有任何訂閱。</p>"));
        assert!(!html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn subscribe_form_accepts_site_urls_without_a_scheme() {
        let html = render(&[], &Messages::default());
        assert!(html.contains("<label>網站或 feed 網址<input"));
        assert!(html.contains(r#"type="text" inputmode="url" autocapitalize="off" autocorrect="off" spellcheck="false" aria-describedby="url-help" name="url""#));
        assert!(html.contains(r#"<p class="meta" id="url-help">"#));
        assert!(!html.contains(r#"type="url""#));
        assert!(html.contains("貼上網站網址或 feed 網址都可以"));
    }

    #[test]
    fn subscribe_error_keeps_escaped_input() {
        let messages = Messages {
            subscribe_error: Some("不是 RSS 或 Atom feed"),
            subscribe_url: r#"x"><script>"#,
            ..Messages::default()
        };
        let html = render(&[], &messages);
        assert!(html.contains(r#"<h2>訂閱</h2><p role="alert">不是 RSS 或 Atom feed</p><form"#));
        assert!(html.contains(r#"value="x&quot;&gt;&lt;script&gt;""#));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn import_error_is_shown_above_the_import_form() {
        let messages = Messages {
            import_error: Some("OPML 不得包含 DTD"),
            ..Messages::default()
        };
        let html = render(&[], &messages);
        assert!(html.contains(r#"<h2>OPML</h2><p role="alert">OPML 不得包含 DTD</p><form"#));
    }

    #[test]
    fn import_notice_reports_counts() {
        let summary = ImportSummary {
            imported: 4,
            skipped: 3,
        };
        let messages = Messages {
            import_summary: Some(summary),
            ..Messages::default()
        };
        let html = render(&[], &messages);
        assert!(html.contains(
            r#"<p role="status">已匯入 4 個訂閱，略過 3 個（網址無效、檔案內重複或已經訂閱）。</p>"#
        ));
        let clean = ImportSummary {
            imported: 2,
            skipped: 0,
        };
        assert_eq!(
            import_notice(clean),
            r#"<p role="status">已匯入 2 個訂閱。</p>"#
        );
    }

    #[test]
    fn manage_page_forms_post_to_same_origin_routes() {
        let html = render(&[], &Messages::default());
        assert!(html.contains(r#"<form method="post" action="/subscriptions">"#));
        assert!(html.contains(
            r#"<form method="post" action="/subscriptions/import" enctype="multipart/form-data">"#
        ));
        assert!(html.contains(
            r#"<a href="/subscriptions/export" download="subscriptions.opml">匯出 OPML</a>"#
        ));
        assert!(html.contains(r#"<link rel="stylesheet" href="/ui/style.css?v="#));
        for forbidden in ["<style", "style="] {
            assert!(!html.contains(forbidden), "{forbidden}");
        }
        assert_eq!(html.matches("<script").count(), 1);
        assert!(html.contains(r#"<script src="/ui/local-time.js?v="#));
    }

    #[test]
    fn manage_page_marks_the_subscriptions_link_as_current() {
        let html = render(&[], &Messages::default());
        assert!(html.contains(r#"<a href="/subscriptions" aria-current="page">管理訂閱</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    #[test]
    fn unsubscribe_page_marks_no_link_as_current() {
        let html = render_unsubscribe(&row(5, "ok", None));
        assert!(!html.contains("aria-current"));
    }

    #[test]
    fn unsubscribe_page_posts_to_delete_route() {
        let html = render_unsubscribe(&row(5, "ok", None));
        assert!(html.contains(r#"<form method="post" action="/subscriptions/5/delete">"#));
        assert!(html.contains(
            r#"<p><strong><span><span class="icon" aria-hidden="true">T</span><span>Title 5</span></span></strong></p>"#
        ));
        assert!(html.contains(r#"<p class="meta">https://feed5.example/rss</p>"#));
        assert!(html.contains("取消後，這個網站的文章會從你的列表消失。"));
        assert!(html.contains(r#"<a href="/subscriptions">返回</a>"#));
    }
}
