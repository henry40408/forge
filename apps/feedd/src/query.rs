use crate::feed::date::{days_from_civil, is_valid_date};
use ui::Lang;

const MAX_QUERY_CHARS: usize = 200;
const MAX_SITE_CHARS: usize = 190;
const MIN_UTC_OFFSET: i64 = -720;
const MAX_UTC_OFFSET: i64 = 840;
const DAY_SECONDS: i64 = 86_400;
const FIELD_NAMES: [(&str, FieldName); 5] = [
    ("title", FieldName::Text(Field::Title)),
    ("site", FieldName::Text(Field::Site)),
    ("content", FieldName::Text(Field::Content)),
    ("date", FieldName::Date),
    ("is", FieldName::State),
];

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Query {
    pub groups: Vec<Vec<Term>>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Term {
    pub excluded: bool,
    pub condition: Condition,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Condition {
    Text {
        field: Option<Field>,
        value: String,
    },
    Published {
        from: Option<i64>,
        until: Option<i64>,
    },
    IsRead(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Title,
    Site,
    Content,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum QueryError {
    TooLong,
    LoneOperator(String),
    LoneNot,
    LoneMinus,
    SpaceAfterField(String),
    EmptyQuotes,
    UnclosedQuote,
    TextAfterQuote,
    ExcludedInOr,
    UnknownExclusion(String),
    BadDate(String),
    BadState(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Candidate<'a> {
    pub title: &'a str,
    pub site: &'a str,
    pub text: &'a str,
    pub published_at: i64,
    pub is_read: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FieldName {
    Text(Field),
    Date,
    State,
}

#[derive(Clone, Copy)]
enum Value<'a> {
    Word(&'a str),
    Quoted(&'a str),
}

struct Token<'a> {
    raw: &'a str,
    minus: bool,
    field: Option<FieldName>,
    value: Value<'a>,
}

#[derive(Default)]
struct Parser {
    utc_offset_minutes: i64,
    groups: Vec<Vec<Term>>,
    joiner: Option<String>,
    negated: bool,
    previous_excluded: bool,
}

pub fn parse(raw: &str, utc_offset_minutes: i64) -> Result<Query, QueryError> {
    if raw.chars().count() > MAX_QUERY_CHARS {
        return Err(QueryError::TooLong);
    }
    let mut parser = Parser {
        utc_offset_minutes,
        ..Parser::default()
    };
    let mut rest = raw.trim_start();
    while !rest.is_empty() {
        let token = next_token(rest)?;
        rest = rest[token.raw.len()..].trim_start();
        parser.read(&token)?;
    }
    parser.finish()
}

pub fn parse_utc_offset(raw: &str) -> i64 {
    raw.parse()
        .ok()
        .filter(|minutes| (MIN_UTC_OFFSET..=MAX_UTC_OFFSET).contains(minutes))
        .unwrap_or(0)
}

pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn fold(text: &str) -> String {
    let mut folded = collapse(text);
    folded.make_ascii_lowercase();
    folded
}

pub fn site_condition(site_name: &str) -> Option<String> {
    let name = collapse(site_name);
    let longest = name
        .split('"')
        .map(str::trim)
        .max_by_key(|part| part.chars().count())?;
    let cut: String = longest.chars().take(MAX_SITE_CHARS).collect();
    let value = cut.trim_end();
    (!value.is_empty()).then(|| format!("site:\"{value}\""))
}

fn starts_a_word(text: &str) -> bool {
    text.chars().next().is_some_and(|c| !c.is_whitespace())
}

fn next_token(rest: &str) -> Result<Token<'_>, QueryError> {
    let (minus, after_minus) = match rest.strip_prefix('-') {
        Some(after) if starts_a_word(after) => (true, after),
        _ => (false, rest),
    };
    let (field, start) = match split_field(after_minus) {
        Some((field, tail)) if starts_a_word(tail) => (Some(field), tail),
        _ => (None, after_minus),
    };
    let (value, tail) = split_value(start)?;
    Ok(Token {
        raw: &rest[..rest.len() - tail.len()],
        minus,
        field,
        value,
    })
}

fn split_field(text: &str) -> Option<(FieldName, &str)> {
    let (name, tail) = text.split_once(':')?;
    FIELD_NAMES
        .iter()
        .find(|(known, _)| name.eq_ignore_ascii_case(known))
        .map(|(_, field)| (*field, tail))
}

fn split_value(text: &str) -> Result<(Value<'_>, &str), QueryError> {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text.find(char::is_whitespace).unwrap_or(text.len());
        return Ok((Value::Word(&text[..end]), &text[end..]));
    };
    let (value, tail) = quoted.split_once('"').ok_or(QueryError::UnclosedQuote)?;
    if starts_a_word(tail) {
        return Err(QueryError::TextAfterQuote);
    }
    Ok((Value::Quoted(value), tail))
}

fn is_bare_field(word: &str) -> bool {
    split_field(word).is_some_and(|(_, tail)| tail.is_empty())
}

fn is_odd_exclusion(word: &str) -> bool {
    word.starts_with('-') || word.contains([':', '：']) || matches!(word, "AND" | "OR" | "NOT")
}

impl Parser {
    fn read(&mut self, token: &Token) -> Result<(), QueryError> {
        match (token.minus, token.field, token.value) {
            (false, None, Value::Word("NOT")) => self.negate(),
            (false, None, Value::Word(word @ ("AND" | "OR"))) => self.join(word),
            (false, None, Value::Word("-")) => Err(QueryError::LoneMinus),
            (_, None, Value::Word(word)) if is_bare_field(word) => {
                Err(QueryError::SpaceAfterField(word.to_owned()))
            }
            _ => self.add(token),
        }
    }

    fn negate(&mut self) -> Result<(), QueryError> {
        if self.negated {
            return Err(QueryError::LoneNot);
        }
        self.negated = true;
        Ok(())
    }

    fn join(&mut self, word: &str) -> Result<(), QueryError> {
        if self.negated {
            return Err(QueryError::LoneNot);
        }
        if self.joiner.is_some() || self.groups.is_empty() {
            return Err(QueryError::LoneOperator(word.to_owned()));
        }
        self.joiner = Some(word.to_owned());
        Ok(())
    }

    fn add(&mut self, token: &Token) -> Result<(), QueryError> {
        let signed = token.minus || self.negated;
        let value = match token.value {
            Value::Word(word) if signed && token.field.is_none() && is_odd_exclusion(word) => {
                return Err(QueryError::UnknownExclusion(token.raw.to_owned()));
            }
            Value::Word(value) | Value::Quoted(value) => fold(value),
        };
        if value.is_empty() {
            return Err(QueryError::EmptyQuotes);
        }
        let condition = condition(token.field, value, self.utc_offset_minutes)?;
        let excluded = token.minus != self.negated;
        self.negated = false;
        self.push(resolved(excluded, condition), excluded)
    }

    fn push(&mut self, term: Term, excluded: bool) -> Result<(), QueryError> {
        let joined_by_or = self.joiner.take().is_some_and(|word| word == "OR");
        if joined_by_or && (excluded || self.previous_excluded) {
            return Err(QueryError::ExcludedInOr);
        }
        match self.groups.last_mut() {
            Some(group) if joined_by_or => group.push(term),
            _ => self.groups.push(vec![term]),
        }
        self.previous_excluded = excluded;
        Ok(())
    }

    fn finish(self) -> Result<Query, QueryError> {
        if self.negated {
            return Err(QueryError::LoneNot);
        }
        if let Some(word) = self.joiner {
            return Err(QueryError::LoneOperator(word));
        }
        Ok(Query {
            groups: self.groups,
        })
    }
}

fn resolved(excluded: bool, condition: Condition) -> Term {
    match condition {
        Condition::IsRead(read) => Term {
            excluded: false,
            condition: Condition::IsRead(read != excluded),
        },
        condition => Term {
            excluded,
            condition,
        },
    }
}

fn condition(
    field: Option<FieldName>,
    value: String,
    utc_offset_minutes: i64,
) -> Result<Condition, QueryError> {
    let field = match field {
        Some(FieldName::Date) => return published(value, utc_offset_minutes),
        Some(FieldName::State) => return read_state(value),
        Some(FieldName::Text(field)) => Some(field),
        None => None,
    };
    Ok(Condition::Text { field, value })
}

fn read_state(value: String) -> Result<Condition, QueryError> {
    match value.as_str() {
        "read" => Ok(Condition::IsRead(true)),
        "unread" => Ok(Condition::IsRead(false)),
        _ => Err(QueryError::BadState(value)),
    }
}

fn published(value: String, utc_offset_minutes: i64) -> Result<Condition, QueryError> {
    let date = value.trim_start_matches(['<', '>', '=']);
    let operator = &value[..value.len() - date.len()];
    let Some(days) = civil_days(date) else {
        return Err(QueryError::BadDate(value));
    };
    let start = days * DAY_SECONDS - utc_offset_minutes * 60;
    let next = start + DAY_SECONDS;
    let (from, until) = match operator {
        "" => (Some(start), Some(next)),
        "<" => (None, Some(start)),
        "<=" => (None, Some(next)),
        ">" => (Some(next), None),
        ">=" => (Some(start), None),
        _ => return Err(QueryError::BadDate(value)),
    };
    Ok(Condition::Published { from, until })
}

fn civil_days(date: &str) -> Option<i64> {
    let shaped = date.len() == 10
        && date.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let year = date[..4].parse().ok()?;
    let month = date[5..7].parse().ok()?;
    let day = date[8..].parse().ok()?;
    is_valid_date(year, month, day).then(|| days_from_civil(year, month, day))
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn is_rule(&self) -> bool {
        !self.is_empty()
            && self
                .terms()
                .all(|term| matches!(term.condition, Condition::Text { .. }))
    }

    pub fn depends_on_site(&self, before: &str, after: &str) -> bool {
        self.terms().any(|term| match &term.condition {
            Condition::Text {
                field: None | Some(Field::Site),
                value,
            } => before.contains(value.as_str()) != after.contains(value.as_str()),
            _ => false,
        })
    }

    pub fn matches(&self, candidate: &Candidate) -> bool {
        !self.is_empty()
            && self
                .groups
                .iter()
                .all(|group| group.iter().any(|term| term.matches(candidate)))
    }

    pub fn needs_text(&self) -> bool {
        self.terms().any(|term| {
            matches!(
                term.condition,
                Condition::Text {
                    field: None | Some(Field::Content),
                    ..
                }
            )
        })
    }

    pub fn only_read(&self) -> bool {
        self.has_group_of_state(true)
    }

    pub fn only_unread(&self) -> bool {
        self.has_group_of_state(false)
    }

    pub fn marked_terms(&self, field: Field) -> Vec<String> {
        self.terms()
            .filter(|term| !term.excluded)
            .filter_map(|term| match &term.condition {
                Condition::Text {
                    field: named,
                    value,
                } if named.is_none_or(|n| n == field) => Some(value.clone()),
                _ => None,
            })
            .collect()
    }

    fn terms(&self) -> impl Iterator<Item = &Term> {
        self.groups.iter().flatten()
    }

    fn has_group_of_state(&self, read: bool) -> bool {
        self.groups.iter().any(|group| {
            group
                .iter()
                .all(|term| term.condition == Condition::IsRead(read))
        })
    }
}

impl Term {
    pub fn matches(&self, candidate: &Candidate) -> bool {
        self.condition.matches(candidate) != self.excluded
    }
}

impl Condition {
    fn matches(&self, candidate: &Candidate) -> bool {
        match self {
            Condition::Text { field, value } => contains(candidate, *field, value),
            Condition::Published { from, until } => {
                from.is_none_or(|from| candidate.published_at >= from)
                    && until.is_none_or(|until| candidate.published_at < until)
            }
            Condition::IsRead(read) => candidate.is_read == *read,
        }
    }
}

fn contains(candidate: &Candidate, field: Option<Field>, value: &str) -> bool {
    match field {
        Some(Field::Title) => candidate.title.contains(value),
        Some(Field::Site) => candidate.site.contains(value),
        Some(Field::Content) => candidate.text.contains(value),
        None => [candidate.title, candidate.site, candidate.text]
            .iter()
            .any(|text| text.contains(value)),
    }
}

impl QueryError {
    pub fn message(&self, lang: Lang) -> String {
        match lang {
            Lang::En => self.english(),
            Lang::ZhHant => self.chinese(),
        }
    }

    fn english(&self) -> String {
        match self {
            QueryError::TooLong => "A search can have at most 200 characters.".to_owned(),
            QueryError::LoneOperator(word) => {
                format!("\"{word}\" needs a condition on both sides.")
            }
            QueryError::LoneNot => "\"NOT\" needs a condition after it.".to_owned(),
            QueryError::LoneMinus => {
                "Put the condition right after \"-\", without a space.".to_owned()
            }
            QueryError::SpaceAfterField(field) => {
                format!("Put the text right after \"{field}\", without a space.")
            }
            QueryError::EmptyQuotes => "Put some text inside the quotes.".to_owned(),
            QueryError::UnclosedQuote => "A quote is not closed.".to_owned(),
            QueryError::TextAfterQuote => "Put a space after the closing quote.".to_owned(),
            QueryError::ExcludedInOr => "Neither side of \"OR\" can be excluded. Leave out several with spaces: -site:a -site:b.".to_owned(),
            QueryError::UnknownExclusion(word) => format!(
                "Cannot read \"{word}\". The fields are title, site, content, date and is; to leave out this text, put it in quotes."
            ),
            QueryError::BadDate(value) => {
                format!("Cannot read \"date:{value}\". Write dates like date:<2026-12-01.")
            }
            QueryError::BadState(value) => {
                format!("Cannot read \"is:{value}\". Write is:unread or is:read.")
            }
        }
    }

    fn chinese(&self) -> String {
        match self {
            QueryError::TooLong => "搜尋條件最多 200 個字。".to_owned(),
            QueryError::LoneOperator(word) => format!("「{word}」前後都要有條件。"),
            QueryError::LoneNot => "「NOT」後面要有條件。".to_owned(),
            QueryError::LoneMinus => "「-」後面要直接接條件，不要空格。".to_owned(),
            QueryError::SpaceAfterField(field) => {
                format!("「{field}」後面要直接接內容，不要空格。")
            }
            QueryError::EmptyQuotes => "引號裡要有內容。".to_owned(),
            QueryError::UnclosedQuote => "引號要成對。".to_owned(),
            QueryError::TextAfterQuote => "引號後面要空格。".to_owned(),
            QueryError::ExcludedInOr => {
                "「OR」的兩邊不能排除。要排除多個，請用空格分開：-site:a -site:b。".to_owned()
            }
            QueryError::UnknownExclusion(word) => format!(
                "看不懂「{word}」。可用的欄位是 title、site、content、date、is；要排除這段文字，請加引號。"
            ),
            QueryError::BadDate(value) => {
                format!("看不懂「date:{value}」。日期請寫成 date:<2026-12-01。")
            }
            QueryError::BadState(value) => {
                format!("看不懂「is:{value}」。請寫成 is:unread 或 is:read。")
            }
        }
    }
}
