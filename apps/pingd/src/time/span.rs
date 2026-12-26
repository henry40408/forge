use ui::Lang;

pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;
pub const SHORTEST: i64 = MINUTE;
pub const LONGEST: i64 = 365 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanError {
    Unreadable,
    OutOfRange,
}

pub fn parse(text: &str) -> Result<i64, SpanError> {
    let mut rest = text.trim();
    let mut total: i64 = 0;
    loop {
        let (seconds, tail) = parse_part(rest).ok_or(SpanError::Unreadable)?;
        total = total.saturating_add(seconds);
        rest = tail.trim_start();
        if rest.is_empty() {
            break;
        }
    }
    if !(SHORTEST..=LONGEST).contains(&total) {
        return Err(SpanError::OutOfRange);
    }
    Ok(total)
}

fn parse_part(text: &str) -> Option<(i64, &str)> {
    let digits_end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at(digits_end);
    if digits.is_empty() {
        return None;
    }
    let rest = rest.trim_start();
    let unit_end = rest
        .find(|c: char| c.is_whitespace() || c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (unit, tail) = rest.split_at(unit_end);
    let number: i64 = digits.parse().unwrap_or(i64::MAX);
    Some((number.saturating_mul(unit_seconds(unit)?), tail))
}

fn unit_seconds(unit: &str) -> Option<i64> {
    match unit.to_lowercase().as_str() {
        "天" | "日" | "d" | "day" | "days" => Some(DAY),
        "小時" | "時" | "h" | "hr" | "hour" | "hours" => Some(HOUR),
        "分鐘" | "分" | "m" | "min" | "minute" | "minutes" => Some(MINUTE),
        _ => None,
    }
}

pub fn show(seconds: i64, lang: Lang) -> String {
    let exact = [DAY, HOUR, MINUTE]
        .into_iter()
        .find(|&size| seconds >= size && seconds % size == 0);
    match exact {
        Some(size) => amount(seconds / size, size, lang),
        None => show_two_largest(seconds, lang),
    }
}

fn show_two_largest(seconds: i64, lang: Lang) -> String {
    let mut rest = seconds;
    let mut parts = Vec::new();
    for size in [DAY, HOUR, MINUTE, 1] {
        if rest >= size {
            parts.push(amount(rest / size, size, lang));
            rest %= size;
        }
    }
    parts.truncate(2);
    if parts.is_empty() {
        return pick(lang, "less than 1 second", "不到 1 秒").to_string();
    }
    parts.join(" ")
}

fn amount(count: i64, size: i64, lang: Lang) -> String {
    let (one, many, chinese) = match size {
        DAY => ("day", "days", "天"),
        HOUR => ("hour", "hours", "小時"),
        MINUTE => ("minute", "minutes", "分鐘"),
        _ => ("second", "seconds", "秒"),
    };
    let english = if count == 1 { one } else { many };
    format!("{count} {}", pick(lang, english, chinese))
}

fn pick(lang: Lang, english: &'static str, chinese: &'static str) -> &'static str {
    match lang {
        Lang::En => english,
        Lang::ZhHant => chinese,
    }
}
