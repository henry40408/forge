use crate::assets::{local_time_href, style_href};
use axum::response::Html;

const SECONDS_PER_DAY: i64 = 86_400;

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn page(title: &str, can_log_out: bool, body: &str) -> Html<String> {
    let title = escape(title);
    let nav = nav(can_log_out);
    let style = style_href();
    let script = local_time_href();
    Html(format!(
        r#"<!doctype html><html lang="zh-Hant"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title}</title><link rel="stylesheet" href="{style}"><script src="{script}" defer></script></head><body>{nav}<main>{body}</main></body></html>"#
    ))
}

fn nav(can_log_out: bool) -> String {
    format!(
        r#"<nav><a href="/">首頁</a><a href="/subscriptions">管理訂閱</a>{}</nav>"#,
        logout_form(can_log_out)
    )
}

fn logout_form(can_log_out: bool) -> &'static str {
    if !can_log_out {
        return "";
    }
    r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
}

pub fn feed_display_name(title: &str, feed_url: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return feed_url.to_owned();
    }
    title.to_owned()
}

pub fn site_icon(feed_id: i64, icon_version: Option<i64>, site_name: &str) -> String {
    match icon_version {
        Some(version) => format!(
            r#"<img class="icon" src="/favicons/{feed_id}?v={version}" alt="" width="16" height="16">"#
        ),
        None => fallback_icon(site_name),
    }
}

pub fn fallback_icon(site_name: &str) -> String {
    let letter: String = site_name.chars().take(1).collect();
    format!(
        r#"<span class="icon" aria-hidden="true">{}</span>"#,
        escape(&letter)
    )
}

pub(crate) fn time_element(unix: i64) -> String {
    format!(
        r#"<time datetime="{}">{} UTC</time>"#,
        format_iso(unix),
        format_time(unix),
    )
}

fn format_time(unix: i64) -> String {
    let (year, month, day) = utc_date(unix);
    let (hour, minute, _) = utc_clock(unix);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn format_iso(unix: i64) -> String {
    let (year, month, day) = utc_date(unix);
    let (hour, minute, second) = utc_clock(unix);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn utc_date(unix: i64) -> (i64, i64, i64) {
    civil_from_days(unix.div_euclid(SECONDS_PER_DAY))
}

fn utc_clock(unix: i64) -> (i64, i64, i64) {
    let seconds = unix.rem_euclid(SECONDS_PER_DAY);
    (seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_replaces_all_five_characters() {
        assert_eq!(escape("&<>\"'"), "&amp;&lt;&gt;&quot;&#39;");
    }

    #[test]
    fn page_without_logout_has_no_logout_form() {
        let html = page("feed-reader", false, "").0;
        assert!(!html.contains("/logout"));
    }

    #[test]
    fn page_with_logout_has_logout_form() {
        let html = page("feed-reader", true, "").0;
        assert!(html.contains(r#"<form method="post" action="/logout">"#));
    }

    #[test]
    fn nav_links_home_and_subscriptions() {
        let html = page("feed-reader", false, "").0;
        assert!(
            html.contains(
                r#"<nav><a href="/">首頁</a><a href="/subscriptions">管理訂閱</a></nav>"#
            )
        );
    }

    #[test]
    fn page_links_shared_assets_and_has_no_inline_code() {
        let html = page("feed-reader", true, "").0;
        let link = format!(r#"<link rel="stylesheet" href="{}">"#, style_href());
        let script = format!(r#"<script src="{}" defer></script>"#, local_time_href());
        assert!(html.contains(&link));
        assert!(html.contains(&script));
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn site_icon_points_to_the_stored_favicon_with_its_version() {
        assert_eq!(
            site_icon(3, Some(9), "Feed"),
            r#"<img class="icon" src="/favicons/3?v=9" alt="" width="16" height="16">"#
        );
    }

    #[test]
    fn site_icon_without_a_favicon_falls_back_to_the_first_letter() {
        assert_eq!(
            site_icon(3, None, "Feed"),
            r#"<span class="icon" aria-hidden="true">F</span>"#
        );
    }

    #[test]
    fn fallback_icon_uses_first_character_of_multibyte_name() {
        assert_eq!(
            fallback_icon("小明的技術筆記"),
            r#"<span class="icon" aria-hidden="true">小</span>"#
        );
    }

    #[test]
    fn fallback_icon_escapes_first_character() {
        assert_eq!(
            fallback_icon("<b>"),
            r#"<span class="icon" aria-hidden="true">&lt;</span>"#
        );
    }

    #[test]
    fn fallback_icon_is_empty_letter_for_empty_name() {
        assert_eq!(
            fallback_icon(""),
            r#"<span class="icon" aria-hidden="true"></span>"#
        );
    }

    #[test]
    fn format_time_renders_utc_date_and_minutes() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        assert_eq!(format_time(1_700_000_000), "2023-11-14 22:13");
        assert_eq!(format_time(-1), "1969-12-31 23:59");
    }

    #[test]
    fn format_iso_renders_utc_with_seconds() {
        assert_eq!(format_iso(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_iso(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn time_element_prints_utc_minutes_and_iso_datetime() {
        assert_eq!(
            time_element(0),
            r#"<time datetime="1970-01-01T00:00:00Z">1970-01-01 00:00 UTC</time>"#
        );
        assert_eq!(
            time_element(1_700_000_000),
            r#"<time datetime="2023-11-14T22:13:20Z">2023-11-14 22:13 UTC</time>"#
        );
        assert_eq!(
            time_element(951_782_400),
            r#"<time datetime="2000-02-29T00:00:00Z">2000-02-29 00:00 UTC</time>"#
        );
        assert_eq!(
            time_element(-1),
            r#"<time datetime="1969-12-31T23:59:59Z">1969-12-31 23:59 UTC</time>"#
        );
    }
}
