use crate::shell::escape;

const SECONDS_PER_DAY: i64 = 86_400;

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
