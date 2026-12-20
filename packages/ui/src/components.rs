use crate::shell::escape;
use forge_log::{utc_clock, utc_date, utc_timestamp};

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

pub fn time_element(unix: i64) -> String {
    format!(
        r#"<time datetime="{}">{} UTC</time>"#,
        utc_timestamp(unix),
        format_time(unix),
    )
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
}
