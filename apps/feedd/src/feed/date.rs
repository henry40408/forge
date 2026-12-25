type Triple = (i64, i64, i64);

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

const CHINESE_MONTHS: [&str; 12] = [
    "一月",
    "二月",
    "三月",
    "四月",
    "五月",
    "六月",
    "七月",
    "八月",
    "九月",
    "十月",
    "十一月",
    "十二月",
];

const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

const CHINESE_WEEK_PREFIXES: [&str; 3] = ["週", "周", "星期"];

const CHINESE_WEEKDAYS: [&str; 8] = ["一", "二", "三", "四", "五", "六", "日", "天"];

const ZONE_ABBREVIATIONS: [(&str, i64); 12] = [
    ("UT", 0),
    ("GMT", 0),
    ("UTC", 0),
    ("Z", 0),
    ("EST", -300),
    ("EDT", -240),
    ("CST", -360),
    ("CDT", -300),
    ("MST", -420),
    ("MDT", -360),
    ("PST", -480),
    ("PDT", -420),
];

pub fn parse_date(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    parse_rfc3339(raw)
        .or_else(|| parse_rfc2822(raw))
        .or_else(|| parse_rfc1123(raw))
}

fn parse_rfc3339(raw: &str) -> Option<i64> {
    match raw.split_once('T') {
        Some((date, rest)) => parse_rfc3339_datetime(date, rest),
        None => to_unix(parse_ymd(raw)?, (0, 0, 0), 0),
    }
}

fn parse_rfc3339_datetime(date: &str, rest: &str) -> Option<i64> {
    let zone_start = rest.find(['+', '-', 'Z', 'z'])?;
    let (time, zone) = rest.split_at(zone_start);
    let time = time.split('.').next()?;
    to_unix(parse_ymd(date)?, parse_clock(time)?, zone_offset(zone)?)
}

fn parse_rfc2822(raw: &str) -> Option<i64> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    parse_mail_tokens(strip_day_name(&tokens, is_weekday_name))
}

fn parse_rfc1123(raw: &str) -> Option<i64> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    parse_mail_tokens(strip_day_name(&tokens, is_short_label))
}

fn strip_day_name<'a>(tokens: &'a [&'a str], is_day: fn(&str) -> bool) -> &'a [&'a str] {
    match tokens.split_first() {
        Some((first, rest)) if first.ends_with(',') && is_day(first.trim_end_matches(',')) => rest,
        _ => tokens,
    }
}

fn parse_mail_tokens(tokens: &[&str]) -> Option<i64> {
    let [first, second, year, time, zone] = tokens else {
        return None;
    };
    let (day, month) = if month_number(first).is_some() {
        (second, first)
    } else {
        (first, second)
    };
    let date = (full_year(year)?, month_number(month)?, number(day)?);
    to_unix(date, parse_clock(time)?, zone_offset(zone)?)
}

fn to_unix(date: Triple, clock: Triple, offset_minutes: i64) -> Option<i64> {
    let (year, month, day) = date;
    let (hour, minute, second) = clock;
    if !is_valid_date(year, month, day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60)
}

fn parse_ymd(date: &str) -> Option<Triple> {
    let mut fields = date.split('-');
    let year = number(fields.next()?)?;
    let month = number(fields.next()?)?;
    let day = number(fields.next()?)?;
    fields.next().is_none().then_some((year, month, day))
}

fn parse_clock(time: &str) -> Option<Triple> {
    let mut fields = time.split(':');
    let hour = number(fields.next()?)?;
    let minute = number(fields.next()?)?;
    let second = match fields.next() {
        Some(text) => number(text)?,
        None => 0,
    };
    let hour = if hour == 24 { 0 } else { hour };
    fields.next().is_none().then_some((hour, minute, second))
}

fn zone_offset(zone: &str) -> Option<i64> {
    ZONE_ABBREVIATIONS
        .iter()
        .find(|entry| entry.0.eq_ignore_ascii_case(zone))
        .map(|entry| entry.1)
        .or_else(|| numeric_offset(zone))
}

fn numeric_offset(zone: &str) -> Option<i64> {
    let sign = match zone.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let (hours, minutes) = split_offset_digits(zone.get(1..)?)?;
    (minutes < 60).then_some(sign * (hours * 60 + minutes))
}

fn split_offset_digits(digits: &str) -> Option<(i64, i64)> {
    let (hours, minutes) = if digits.get(2..3) == Some(":") {
        (digits.get(..2)?, digits.get(3..)?)
    } else {
        (digits.get(..2)?, digits.get(2..)?)
    };
    if hours.len() != 2 || minutes.len() != 2 {
        return None;
    }
    Some((number(hours)?, number(minutes)?))
}

fn full_year(token: &str) -> Option<i64> {
    let year = number(token)?;
    match token.len() {
        2 if year < 50 => Some(2000 + year),
        2 => Some(1900 + year),
        4 => Some(year),
        _ => None,
    }
}

fn month_number(token: &str) -> Option<i64> {
    english_month_number(token).or_else(|| chinese_month_number(token))
}

fn chinese_month_number(token: &str) -> Option<i64> {
    CHINESE_MONTHS
        .iter()
        .position(|month| *month == token)
        .map(|index| index as i64 + 1)
}

fn english_month_number(token: &str) -> Option<i64> {
    if !is_alphabetic_word(token) {
        return None;
    }
    let prefix = token.get(..3)?;
    MONTHS
        .iter()
        .position(|month| month.eq_ignore_ascii_case(prefix))
        .map(|index| index as i64 + 1)
}

fn number(token: &str) -> Option<i64> {
    if token.is_empty() || token.len() > 4 || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    token.parse().ok()
}

fn is_weekday_name(word: &str) -> bool {
    is_english_weekday(word) || is_chinese_weekday(word)
}

fn is_chinese_weekday(word: &str) -> bool {
    CHINESE_WEEK_PREFIXES
        .iter()
        .filter_map(|prefix| word.strip_prefix(prefix))
        .any(|day| CHINESE_WEEKDAYS.contains(&day))
}

fn is_english_weekday(word: &str) -> bool {
    is_alphabetic_word(word)
        && word
            .get(..3)
            .is_some_and(|prefix| WEEKDAYS.iter().any(|day| day.eq_ignore_ascii_case(prefix)))
}

fn is_short_label(word: &str) -> bool {
    word.len() == 3 && is_alphabetic_word(word)
}

fn is_alphabetic_word(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphabetic())
}

pub(crate) fn is_valid_date(year: i64, month: i64, day: i64) -> bool {
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED_RS_VECTORS: [(&str, i64); 13] = [
        ("Fri, Oct 7 2022 10:15:00 -0400", 1665152100),
        ("26 August 2019 10:00:00 +0000", 1566813600),
        ("Mon, 01 Jan 0001 00:00:00 UTC", -62135596800),
        ("Wed, 22 Jan 2020 10:58:02 -0000", 1579690682),
        ("Wed, 25 Aug 2012 03:25:42 GMT", 1345865142),
        ("2 September 2019 20:00:00 +0000", 1567454400),
        ("2016-10-01T00:00:00+10:00", 1475244000),
        ("24 Sep 2013 1:27 PDT", 1380011220),
        ("5 Jun 2017 24:05 PDT", 1496646300),
        ("Tue, 15 Nov 2022 20:15:04 Z", 1668543304),
        ("mer, 16 nov 2022 00:38:15 +0100", 1668555495),
        ("2014-12-29T14:53:35+02:00", 1419857615),
        ("2014-12-29T14:53:35+0200", 1419857615),
    ];

    #[test]
    fn parses_feed_rs_rss2_vectors() {
        for (raw, expected) in &FEED_RS_VECTORS[..11] {
            assert_eq!(parse_date(raw), Some(*expected), "{raw}");
        }
    }

    #[test]
    fn parses_feed_rs_atom_vectors() {
        for (raw, expected) in &FEED_RS_VECTORS[11..] {
            assert_eq!(parse_date(raw), Some(*expected), "{raw}");
        }
    }

    #[test]
    fn rfc822_two_digit_years_pivot_at_fifty() {
        assert_eq!(parse_date("Tue, 15 Nov 22 20:15:04 GMT"), Some(1668543304));
        assert_eq!(parse_date("15 Nov 49 00:00:00 GMT"), Some(2520547200));
        assert_eq!(parse_date("15 Nov 50 00:00:00 GMT"), Some(-603676800));
        assert_eq!(parse_date("15 Nov 99 00:00:00 GMT"), Some(942624000));
    }

    #[test]
    fn timezone_abbreviations_map_to_offsets() {
        let cases = [
            ("15 Nov 2022 10:00 UT", 1668506400),
            ("15 Nov 2022 10:00 GMT", 1668506400),
            ("15 Nov 2022 10:00 Z", 1668506400),
            ("15 Nov 2022 10:00 EST", 1668524400),
            ("15 Nov 2022 10:00 EDT", 1668520800),
            ("15 Nov 2022 10:00 CST", 1668528000),
            ("15 Nov 2022 10:00 CDT", 1668524400),
            ("15 Nov 2022 10:00 MST", 1668531600),
            ("15 Nov 2022 10:00 MDT", 1668528000),
            ("15 Nov 2022 10:00 PST", 1668535200),
            ("15 Nov 2022 10:00 PDT", 1668531600),
        ];
        for (raw, expected) in cases {
            assert_eq!(parse_date(raw), Some(expected), "{raw}");
        }
    }

    #[test]
    fn every_chinese_month_is_read() {
        let cases = [
            ("一月", 1767271980),
            ("二月", 1769950380),
            ("三月", 1772369580),
            ("四月", 1775047980),
            ("五月", 1777639980),
            ("六月", 1780318380),
            ("七月", 1782910380),
            ("八月", 1785588780),
            ("九月", 1788267180),
            ("十月", 1790859180),
            ("十一月", 1793537580),
            ("十二月", 1796129580),
        ];
        for (month, expected) in cases {
            let raw = format!("週二, 1 {month} 2026 12:53:00 +0000");
            assert_eq!(parse_date(&raw), Some(expected), "{raw}");
        }
    }

    #[test]
    fn every_chinese_weekday_is_skipped() {
        for prefix in ["週", "周", "星期"] {
            for day in ["一", "二", "三", "四", "五", "六", "日", "天"] {
                let raw = format!("{prefix}{day}, 1 九月 2026 12:53:00 +0000");
                assert_eq!(parse_date(&raw), Some(1788267180), "{raw}");
            }
        }
    }

    #[test]
    fn unknown_chinese_names_are_rejected() {
        for raw in [
            "週八, 1 九月 2026 12:53:00 +0000",
            "週, 1 九月 2026 12:53:00 +0000",
            "週二, 1 十三月 2026 12:53:00 +0000",
            "週二, 1 月 2026 12:53:00 +0000",
            "週二, 31 九月 2026 12:53:00 +0000",
        ] {
            assert_eq!(parse_date(raw), None, "{raw}");
        }
    }

    #[test]
    fn rejects_impossible_dates_and_garbage() {
        assert_eq!(parse_date(""), None);
        assert_eq!(parse_date("30 Feb 2022 10:00:00 +0000"), None);
        assert_eq!(parse_date("15 Foo 2022 10:00:00 +0000"), None);
        assert_eq!(parse_date("15 Nov 2022 10:00:00 XYZ"), None);
    }

    #[test]
    fn multibyte_input_never_panics() {
        let mut seeds: Vec<&str> = FEED_RS_VECTORS.iter().map(|(raw, _)| *raw).collect();
        seeds.extend([
            "二, 16 十一月 2022",
            "週二, 1 九月 2026 12:53:00 +0000",
            "Tue, 1é Nov 2022 10:00:00 +0000",
            "2022-1€-01",
        ]);
        for seed in seeds {
            for end in seed
                .char_indices()
                .map(|(index, _)| index)
                .chain([seed.len()])
            {
                let _ = parse_date(&seed[..end]);
            }
            for (index, _) in seed.char_indices().chain([(seed.len(), ' ')]) {
                for insert in ["é", "中", "€", "𝄞"] {
                    let mut tricky = seed.to_owned();
                    tricky.insert_str(index, insert);
                    let _ = parse_date(&tricky);
                }
            }
        }
    }
}
