use super::span::{DAY, HOUR, LONGEST, MINUTE, SpanError, parse, show};
use ui::Lang;

#[test]
fn numbers_with_units_are_added_up() {
    let cases = [
        ("1 天", DAY),
        ("1天", DAY),
        ("2 日", 2 * DAY),
        ("1d", DAY),
        ("1 day", DAY),
        ("3 days", 3 * DAY),
        ("6 小時", 6 * HOUR),
        ("6 時", 6 * HOUR),
        ("1h", HOUR),
        ("1 hr", HOUR),
        ("1 hour", HOUR),
        ("2 hours", 2 * HOUR),
        ("30 分鐘", 30 * MINUTE),
        ("30 分", 30 * MINUTE),
        ("30m", 30 * MINUTE),
        ("30 min", 30 * MINUTE),
        ("1 minute", MINUTE),
        ("30 minutes", 30 * MINUTE),
        ("30 MINUTES", 30 * MINUTE),
        ("1D 12H", DAY + 12 * HOUR),
        ("1d 12h", DAY + 12 * HOUR),
        ("1 天 2 小時 3 分鐘", DAY + 2 * HOUR + 3 * MINUTE),
        ("90 分鐘", 90 * MINUTE),
        ("  2 天  ", 2 * DAY),
    ];
    for (text, seconds) in cases {
        assert_eq!(parse(text), Ok(seconds), "{text:?}");
    }
}

#[test]
fn text_without_a_number_and_a_unit_is_unreadable() {
    let cases = [
        "",
        "   ",
        "10",
        "天",
        "abc",
        "1 week",
        "30 seconds",
        "30s",
        "1.5h",
        "-1 day",
        "1 day x",
        "1 day 5",
        "一天",
    ];
    for text in cases {
        assert_eq!(parse(text), Err(SpanError::Unreadable), "{text:?}");
    }
}

#[test]
fn a_span_lasts_from_1_minute_to_365_days() {
    assert_eq!(parse("1 分鐘"), Ok(MINUTE));
    assert_eq!(parse("365 天"), Ok(LONGEST));
    for text in ["0 分鐘", "366 天", "365d 1m", "525601 分鐘"] {
        assert_eq!(parse(text), Err(SpanError::OutOfRange), "{text:?}");
    }
}

#[test]
fn a_huge_number_is_refused_without_overflow() {
    for text in [
        "9223372036854775807 天",
        "99999999999999999999999 天",
        "9223372036854775807m 9223372036854775807m",
    ] {
        assert!(parse(text).is_err(), "{text:?}");
    }
}

#[test]
fn an_exact_span_is_shown_in_the_largest_unit_that_divides_it() {
    let cases = [
        (45, "45 秒", "45 seconds"),
        (1, "1 秒", "1 second"),
        (MINUTE, "1 分鐘", "1 minute"),
        (30 * MINUTE, "30 分鐘", "30 minutes"),
        (90 * MINUTE, "90 分鐘", "90 minutes"),
        (HOUR, "1 小時", "1 hour"),
        (36 * HOUR, "36 小時", "36 hours"),
        (DAY, "1 天", "1 day"),
        (DAY + MINUTE, "1441 分鐘", "1441 minutes"),
        (365 * DAY, "365 天", "365 days"),
    ];
    for (seconds, chinese, english) in cases {
        assert_eq!(show(seconds, Lang::ZhHant), chinese);
        assert_eq!(show(seconds, Lang::En), english);
    }
}

#[test]
fn an_uneven_span_is_shown_in_its_two_largest_units() {
    let cases = [
        (90, "1 分鐘 30 秒", "1 minute", "30 seconds"),
        (HOUR + MINUTE + 1, "1 小時 1 分鐘", "1 hour", "1 minute"),
        (
            DAY + 2 * HOUR + 3 * MINUTE + 4,
            "1 天 2 小時",
            "1 day",
            "2 hours",
        ),
        (DAY + 1, "1 天 1 秒", "1 day", "1 second"),
    ];
    for (seconds, chinese, first, second) in cases {
        assert_eq!(show(seconds, Lang::ZhHant), chinese);
        let english = show(seconds, Lang::En);
        assert!(english.starts_with(first), "{english}");
        assert!(english.ends_with(second), "{english}");
    }
}

#[test]
fn no_time_at_all_is_less_than_a_second() {
    assert_eq!(show(0, Lang::ZhHant), "不到 1 秒");
    assert_eq!(show(0, Lang::En), "less than 1 second");
}

#[test]
fn a_shown_setting_reads_back_as_the_same_setting() {
    let settings = [
        MINUTE,
        90 * MINUTE,
        25 * HOUR,
        36 * HOUR,
        DAY + HOUR + MINUTE,
        LONGEST - MINUTE,
        LONGEST,
    ];
    for seconds in settings {
        for lang in [Lang::ZhHant, Lang::En] {
            let shown = show(seconds, lang);
            assert_eq!(parse(&shown), Ok(seconds), "{shown}");
        }
    }
}
