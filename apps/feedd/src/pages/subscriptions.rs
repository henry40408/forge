use crate::html::{self, feed_display_name};
use crate::level::Level;
use crate::store::subscriptions::Subscription;
use auth::Viewer;
use axum::response::Html;
use ui::{escape, fallback_icon, icon_label, image_icon, relative_time_element};

const LEVEL_HELP: &str = r#"<p class="meta">立即：每一批都有，超過 30 個時輪流。正常：輪流出現。較少：輪流出現，篇數約是正常的 1/7。只收藏：不出現在首頁。自動：平常是正常；訂閱滿 28 天，而且最近 28 天的文章都沒打開過，就變成較少；打開 1 篇就恢復。</p>"#;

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
    viewer: Viewer,
    rows: &[SubscriptionRow],
    messages: &Messages,
    now: i64,
) -> Html<String> {
    let notice = messages
        .import_summary
        .map(import_notice)
        .unwrap_or_default();
    let subscribe_error = alert(messages.subscribe_error);
    let subscribe_form = subscribe_form(messages.subscribe_url);
    let import_error = alert(messages.import_error);
    let list = subscription_list(rows, now);
    let body = format!(
        r#"<h1>管理訂閱</h1>{notice}<h2>訂閱</h2>{subscribe_error}{subscribe_form}<h2>OPML</h2>{import_error}{IMPORT_FORM}<p><a href="/subscriptions/export" download="subscriptions.opml">匯出 OPML</a></p><h2>訂閱清單</h2>{LEVEL_HELP}{list}"#
    );
    html::page("管理訂閱", "/subscriptions", viewer, &body)
}

pub fn unsubscribe_page(viewer: Viewer, row: &SubscriptionRow) -> Html<String> {
    let subscription = &row.subscription;
    let label = row_label(row);
    let feed_url = escape(&subscription.feed_url);
    let action = format!("/subscriptions/{}/delete", subscription.feed_id);
    let body = format!(
        r#"<h1>取消訂閱</h1><p><strong>{label}</strong></p><p class="meta">{feed_url}</p><p>取消後，這個網站的文章會從你的列表消失。</p><form method="post" action="{action}"><button type="submit">取消訂閱</button></form><p><a href="/subscriptions">返回</a></p>"#
    );
    html::page("取消訂閱", "", viewer, &body)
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

fn subscription_list(rows: &[SubscriptionRow], now: i64) -> String {
    if rows.is_empty() {
        return "<p>還沒有任何訂閱。</p>".to_owned();
    }
    let items: String = rows.iter().map(|row| list_item(row, now)).collect();
    format!(r#"<ul class="list cells">{items}</ul>"#)
}

fn list_item(row: &SubscriptionRow, now: i64) -> String {
    let subscription = &row.subscription;
    let feed_id = subscription.feed_id;
    let name = name_cell(row);
    let state = state_cell(subscription, now);
    let form = level_form(subscription);
    format!(
        r#"<li id="feed-{feed_id}">{name}{state}<a href="/subscriptions/{feed_id}/delete">取消訂閱</a>{form}</li>"#
    )
}

fn name_cell(row: &SubscriptionRow) -> String {
    let subscription = &row.subscription;
    let label = row_label(row);
    let feed_url = escape(&subscription.feed_url);
    format!(
        r#"<div><a href="/sites/{}">{label}</a><div class="meta">{feed_url}</div></div>"#,
        subscription.feed_id
    )
}

fn state_cell(subscription: &Subscription, now: i64) -> String {
    let line = state_line(subscription, now);
    let level = level_line(subscription);
    format!(r#"<div class="meta"><div>{line}</div>{level}</div>"#)
}

fn state_line(subscription: &Subscription, now: i64) -> String {
    let checked = subscription
        .checked_at
        .map(|time| format!("{}檢查", relative_time_element(time, now)));
    let updated = match subscription.last_published_at {
        Some(time) => Some(format!("{}更新", relative_time_element(time, now))),
        None => checked.is_some().then(|| "還沒有文章".to_owned()),
    };
    [Some(status(subscription)), checked, updated]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn level_line(subscription: &Subscription) -> String {
    format!("<div>層級：{}</div>", level_text(subscription))
}

fn level_text(subscription: &Subscription) -> String {
    let label = subscription.level.label();
    if subscription.level != Level::Auto {
        return label.to_owned();
    }
    let acting = if subscription.is_less {
        Level::Less
    } else {
        Level::Normal
    };
    format!("{label}（目前是{}）", acting.label())
}

fn level_form(subscription: &Subscription) -> String {
    let name = escape(&display_name(subscription));
    let buttons: String = Level::ALL
        .into_iter()
        .map(|level| level_button(level, level == subscription.level, &name))
        .collect();
    format!(
        r#"<form method="post" action="/subscriptions/{}/level"><fieldset class="group"><legend class="visually-hidden">層級：{name}</legend>{buttons}</fieldset></form>"#,
        subscription.feed_id
    )
}

fn level_button(level: Level, pressed: bool, name: &str) -> String {
    format!(
        r#"<button type="submit" name="level" value="{}" aria-pressed="{pressed}">{}<span class="visually-hidden">：{name}</span></button>"#,
        level.as_str(),
        level.label()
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED_IN: Viewer = Viewer {
        can_log_out: true,
        is_admin: false,
    };
    const NOW: i64 = 1_700_000_000;
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;

    fn subscription(feed_id: i64, status: &str, error: Option<&str>) -> Subscription {
        Subscription {
            feed_id,
            feed_url: format!("https://feed{feed_id}.example/rss"),
            title: format!("Title {feed_id}"),
            site_url: format!("https://site{feed_id}.example/"),
            fetch_status: status.to_owned(),
            fetch_error: error.map(str::to_owned),
            checked_at: None,
            last_published_at: None,
            level: Level::Auto,
            is_less: false,
        }
    }

    fn row(feed_id: i64, status: &str, error: Option<&str>) -> SubscriptionRow {
        SubscriptionRow {
            subscription: subscription(feed_id, status, error),
            favicon_version: None,
        }
    }

    fn render(rows: &[SubscriptionRow], messages: &Messages) -> String {
        let html = manage_page(SIGNED_IN, rows, messages, NOW).0;
        ui::assert_contract(&html);
        html
    }

    fn render_unsubscribe(row: &SubscriptionRow) -> String {
        let html = unsubscribe_page(SIGNED_IN, row).0;
        ui::assert_contract(&html);
        html
    }

    fn checked_row(feed_id: i64, status: &str, error: Option<&str>) -> SubscriptionRow {
        let mut checked = row(feed_id, status, error);
        checked.subscription.checked_at = Some(NOW - 27 * MINUTE);
        checked
    }

    #[test]
    fn list_item_shows_the_check_time_then_the_last_published_time() {
        let mut updated = checked_row(1, "ok", None);
        updated.subscription.last_published_at = Some(NOW - 2 * HOUR);
        let html = render(&[updated], &Messages::default());
        let expected = format!(
            r#"<div class="meta"><div>正常 · {}檢查 · {}更新</div>"#,
            relative_time_element(NOW - 27 * MINUTE, NOW),
            relative_time_element(NOW - 2 * HOUR, NOW),
        );
        assert!(html.contains(&expected), "{html}");
    }

    #[test]
    fn checked_feed_without_articles_says_so() {
        let html = render(&[checked_row(1, "ok", None)], &Messages::default());
        assert!(html.contains("檢查 · 還沒有文章</div>"));
    }

    #[test]
    fn feed_with_articles_but_no_check_time_still_shows_the_last_published_time() {
        let mut updated = row(1, "ok", None);
        updated.subscription.last_published_at = Some(NOW - 2 * HOUR);
        let html = render(&[updated], &Messages::default());
        assert!(html.contains(&format!(
            r#"<div class="meta"><div>正常 · {}更新</div>"#,
            relative_time_element(NOW - 2 * HOUR, NOW),
        )));
    }

    #[test]
    fn failed_feed_still_shows_both_times() {
        let mut failed = checked_row(2, "failed", Some("伺服器回應 HTTP 503"));
        failed.subscription.last_published_at = Some(NOW - 2 * HOUR);
        let html = render(&[failed], &Messages::default());
        assert!(html.contains(&format!(
            r#"<div class="meta"><div><span class="error">失敗：伺服器回應 HTTP 503</span> · {}檢查 · {}更新</div>"#,
            relative_time_element(NOW - 27 * MINUTE, NOW),
            relative_time_element(NOW - 2 * HOUR, NOW),
        )));
    }

    #[test]
    fn list_item_shows_three_fetch_states() {
        let rows = [
            row(1, "ok", None),
            row(2, "failed", Some("伺服器回應 HTTP 503")),
            row(3, "pending", None),
        ];
        let html = render(&rows, &Messages::default());
        assert!(html.contains(r#"<div class="meta"><div>正常</div>"#));
        assert!(html.contains(r#"<span class="error">失敗：伺服器回應 HTTP 503</span>"#));
        assert!(html.contains(r#"<div class="meta"><div>等待第一次抓取</div>"#));
        assert!(html.contains(r#"<a href="/subscriptions/2/delete">取消訂閱</a>"#));
    }

    fn leveled_row(feed_id: i64, level: Level, is_less: bool) -> SubscriptionRow {
        let mut leveled = row(feed_id, "ok", None);
        leveled.subscription.level = level;
        leveled.subscription.is_less = is_less;
        leveled
    }

    fn pressed_values(html: &str) -> Vec<&'static str> {
        Level::ALL
            .iter()
            .map(|level| level.as_str())
            .filter(|value| html.contains(&format!(r#"value="{value}" aria-pressed="true""#)))
            .collect()
    }

    #[test]
    fn list_item_links_the_name_to_the_site_page_and_can_be_targeted() {
        let html = render(&[row(7, "ok", None)], &Messages::default());
        assert!(html.contains(
            r#"<li id="feed-7"><div><a href="/sites/7"><span><span class="icon" aria-hidden="true">T</span><span>Title 7</span></span></a><div class="meta">https://feed7.example/rss</div></div>"#
        ));
        assert!(!html.contains("https://site7.example/"));
    }

    #[test]
    fn list_item_shows_the_level_and_what_automatic_means_now() {
        let cases = [
            (Level::Auto, false, "層級：自動（目前是正常）"),
            (Level::Auto, true, "層級：自動（目前是較少）"),
            (Level::Now, false, "層級：立即"),
            (Level::Normal, false, "層級：正常"),
            (Level::Less, true, "層級：較少"),
            (Level::Saved, false, "層級：只收藏"),
        ];
        for (level, is_less, line) in cases {
            let html = render(&[leveled_row(2, level, is_less)], &Messages::default());
            assert!(
                html.contains(&format!(
                    r#"<div class="meta"><div>正常</div><div>{line}</div></div>"#
                )),
                "{line}"
            );
            assert_eq!(html.matches("層級：").count(), 2, "{line}");
        }
    }

    #[test]
    fn list_item_offers_five_level_buttons_in_one_named_group() {
        let html = render(&[leveled_row(2, Level::Less, false)], &Messages::default());
        let buttons: String = [
            ("auto", "自動", "false"),
            ("now", "立即", "false"),
            ("normal", "正常", "false"),
            ("less", "較少", "true"),
            ("saved", "只收藏", "false"),
        ]
        .iter()
        .map(|(value, label, pressed)| {
            format!(
                r#"<button type="submit" name="level" value="{value}" aria-pressed="{pressed}">{label}<span class="visually-hidden">：Title 2</span></button>"#
            )
        })
        .collect();
        let expected = format!(
            r#"<div class="meta"><div>正常</div><div>層級：較少</div></div><a href="/subscriptions/2/delete">取消訂閱</a><form method="post" action="/subscriptions/2/level"><fieldset class="group"><legend class="visually-hidden">層級：Title 2</legend>{buttons}</fieldset></form></li>"#
        );
        assert!(html.contains(&expected), "{html}");
    }

    #[test]
    fn delete_link_comes_before_the_level_form_which_ends_the_row() {
        let html = render(&[leveled_row(2, Level::Less, false)], &Messages::default());
        let start = html.find(r#"<li id="feed-2">"#).expect("row starts");
        let row = &html[start..];
        let row = &row[..row.find("</li>").expect("row ends") + "</li>".len()];
        let delete = row
            .find(r#"<a href="/subscriptions/2/delete">取消訂閱</a>"#)
            .expect("delete link");
        let form = row.find("<form").expect("level form");
        assert!(delete < form, "{row}");
        assert!(row.ends_with("</form></li>"), "{row}");
    }

    #[test]
    fn exactly_one_button_is_pressed_and_it_is_the_stored_level() {
        for level in Level::ALL {
            let html = render(&[leveled_row(2, level, false)], &Messages::default());
            assert_eq!(pressed_values(&html), [level.as_str()], "{level:?}");
            assert_eq!(html.matches(r#"aria-pressed="true""#).count(), 1);
            assert_eq!(html.matches(r#"aria-pressed="false""#).count(), 4);
        }
    }

    #[test]
    fn every_row_has_its_own_level_line_and_group() {
        let rows = [
            row(1, "ok", None),
            row(2, "failed", None),
            row(3, "pending", None),
        ];
        let html = render(&rows, &Messages::default());
        assert!(html.contains(r#"<ul class="list cells"><li id="feed-1">"#));
        assert_eq!(html.matches(r#"<fieldset class="group">"#).count(), 3);
        assert_eq!(html.matches(r#"<div>層級："#).count(), 3);
        for feed_id in 1..=3 {
            assert!(html.contains(&format!(r#"action="/subscriptions/{feed_id}/level""#)));
        }
    }

    #[test]
    fn the_group_name_is_escaped_and_falls_back_to_the_feed_url() {
        let mut hostile = row(1, "ok", None);
        hostile.subscription.title = r#"<b>"x"</b>"#.to_owned();
        let mut untitled = row(2, "ok", None);
        untitled.subscription.title = " ".to_owned();
        let html = render(&[hostile, untitled], &Messages::default());
        assert!(html.contains(
            "<legend class=\"visually-hidden\">層級：&lt;b&gt;&quot;x&quot;&lt;/b&gt;</legend>"
        ));
        assert!(html.contains(
            r#"<legend class="visually-hidden">層級：https://feed2.example/rss</legend>"#
        ));
        assert!(!html.contains("<b>"));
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
        assert!(!html.contains(r#"class="list cells""#));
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
        assert_eq!(html.matches("<script").count(), 3);
        assert!(html.contains(r#"<script src="/ui/local-time.js?v="#));
        assert!(html.contains(r#"<script src="/ui/reading-position.js?v="#));
        assert!(html.contains(r#"<script src="/ui/refresh-on-return.js?v="#));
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
