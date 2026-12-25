use crate::lang::Lang;
use crate::shell::escape;
use forge_log::{utc_clock, utc_date, utc_timestamp};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

pub fn image_icon(src: &str) -> String {
    format!(
        r#"<img class="icon" src="{}" alt="" width="16" height="16">"#,
        escape(src)
    )
}

pub fn fallback_icon(name: &str) -> String {
    let letter: String = name.chars().take(1).collect();
    format!(
        r#"<span class="icon" aria-hidden="true">{}</span>"#,
        escape(&letter)
    )
}

pub fn mark(text: &str, terms: &[String]) -> String {
    let folded = text.to_ascii_lowercase();
    let mut html = String::new();
    let mut plain_from = 0;
    let mut at = 0;
    while let Some(next) = folded[at..].chars().next() {
        let Some(length) = longest_match(&folded[at..], terms) else {
            at += next.len_utf8();
            continue;
        };
        let end = at + length;
        html.push_str(&escape(&text[plain_from..at]));
        html.push_str("<mark>");
        html.push_str(&escape(&text[at..end]));
        html.push_str("</mark>");
        at = end;
        plain_from = end;
    }
    html.push_str(&escape(&text[plain_from..]));
    html
}

fn longest_match(text: &str, terms: &[String]) -> Option<usize> {
    terms
        .iter()
        .filter(|term| !term.is_empty() && text.starts_with(term.as_str()))
        .map(String::len)
        .max()
}

pub fn time_element(unix: i64) -> String {
    format!(
        r#"<time datetime="{}">{} UTC</time>"#,
        utc_timestamp(unix),
        format_time(unix),
    )
}

pub fn relative_time_element(unix: i64, now: i64, lang: Lang) -> String {
    format!(
        r#"<time datetime="{}" title="{} UTC" data-relative>{}</time>"#,
        utc_timestamp(unix),
        format_time(unix),
        format_age(now.saturating_sub(unix), lang),
    )
}

fn format_age(seconds: i64, lang: Lang) -> String {
    if seconds < HOUR {
        return minutes_ago((seconds / MINUTE).max(1), lang);
    }
    if seconds < DAY {
        return hours_ago(seconds / HOUR, lang);
    }
    days_ago(seconds / DAY, lang)
}

fn minutes_ago(minutes: i64, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{minutes} min ago"),
        Lang::ZhHant => format!("{minutes} 分鐘前"),
    }
}

fn hours_ago(hours: i64, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{hours} hr ago"),
        Lang::ZhHant => format!("{hours} 小時前"),
    }
}

fn days_ago(days: i64, lang: Lang) -> String {
    match lang {
        Lang::En if days == 1 => "1 day ago".to_owned(),
        Lang::En => format!("{days} days ago"),
        Lang::ZhHant => format!("{days} 天前"),
    }
}

fn format_time(unix: i64) -> String {
    let (year, month, day) = utc_date(unix);
    let (hour, minute, _) = utc_clock(unix);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_icon_is_a_decorative_sixteen_pixel_image() {
        assert_eq!(
            image_icon("/favicons/3?v=9"),
            r#"<img class="icon" src="/favicons/3?v=9" alt="" width="16" height="16">"#
        );
    }

    #[test]
    fn image_icon_escapes_the_source() {
        assert_eq!(
            image_icon(r#"/a?x=1&y="2""#),
            r#"<img class="icon" src="/a?x=1&amp;y=&quot;2&quot;" alt="" width="16" height="16">"#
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

    const NOW: i64 = 1_700_000_000;

    fn assert_age(seconds: i64, expected: &str) {
        let html = relative_time_element(NOW - seconds, NOW, Lang::ZhHant);
        assert!(
            html.ends_with(&format!(" data-relative>{expected}</time>")),
            "{seconds}: {html}"
        );
    }

    #[test]
    fn relative_time_element_keeps_the_instant_in_datetime_and_title() {
        assert_eq!(
            relative_time_element(NOW, NOW + 3 * HOUR, Lang::ZhHant),
            r#"<time datetime="2023-11-14T22:13:20Z" title="2023-11-14 22:13 UTC" data-relative>3 小時前</time>"#
        );
    }

    #[test]
    fn relative_time_under_an_hour_counts_minutes_from_one() {
        assert_age(0, "1 分鐘前");
        assert_age(59, "1 分鐘前");
        assert_age(60, "1 分鐘前");
        assert_age(119, "1 分鐘前");
        assert_age(120, "2 分鐘前");
        assert_age(59 * MINUTE, "59 分鐘前");
        assert_age(HOUR - 1, "59 分鐘前");
    }

    #[test]
    fn relative_time_under_a_day_counts_whole_hours() {
        assert_age(60 * MINUTE, "1 小時前");
        assert_age(23 * HOUR + 59 * MINUTE, "23 小時前");
        assert_age(DAY - 1, "23 小時前");
    }

    #[test]
    fn relative_time_from_a_day_counts_whole_days() {
        assert_age(24 * HOUR, "1 天前");
        assert_age(2 * DAY - 1, "1 天前");
        assert_age(14 * DAY, "14 天前");
    }

    #[test]
    fn relative_time_of_a_future_instant_is_one_minute_ago() {
        assert_age(-1, "1 分鐘前");
        assert_age(-30 * DAY, "1 分鐘前");
        let html = relative_time_element(i64::MAX, i64::MIN, Lang::ZhHant);
        assert!(html.ends_with(">1 分鐘前</time>"), "{html}");
    }

    #[test]
    fn relative_time_in_english_uses_short_units_and_a_singular_day() {
        let table = [
            (0, "1 min ago"),
            (27 * MINUTE, "27 min ago"),
            (2 * HOUR, "2 hr ago"),
            (DAY, "1 day ago"),
            (3 * DAY, "3 days ago"),
        ];
        for (seconds, expected) in table {
            let html = relative_time_element(NOW - seconds, NOW, Lang::En);
            assert!(html.ends_with(&format!(">{expected}</time>")), "{html}");
        }
    }
}
