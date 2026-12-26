use croner::parser::{CronParser, FixedTimeRule, Seconds, Year};
use jiff::Timestamp;
use jiff::tz::TimeZone;

pub const MAX_LENGTH: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    text: String,
    pattern: Box<croner::Cron>,
}

impl Cron {
    pub fn parse(text: &str) -> Option<Cron> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() > MAX_LENGTH {
            return None;
        }
        let pattern = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            .fixed_time_rule(FixedTimeRule::All)
            .build()
            .parse(&text)
            .ok()?;
        Some(Cron {
            text,
            pattern: Box::new(pattern),
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn next(&self, zone: &TimeZone, after: i64) -> Option<i64> {
        let after = Timestamp::from_second(after).ok()?;
        let after = after.to_zoned_datetime(zone.clone());
        let next = self.pattern.find_next_occurrence(&after, false).ok()?;
        Some(next.timestamp().as_second())
    }
}

pub fn zone(name: &str) -> Option<TimeZone> {
    jiff::tz::db().get(name).ok()
}

pub fn zone_names() -> Vec<String> {
    let mut names: Vec<String> = jiff::tz::db()
        .available()
        .map(|name| name.to_string())
        .collect();
    names.sort_unstable();
    names
}
