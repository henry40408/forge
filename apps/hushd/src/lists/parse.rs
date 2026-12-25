use crate::dns::name::Name;
use std::net::IpAddr;

pub const MAX_RULES: usize = 1_000_000;

const HOSTS_ADDRESSES: [&str; 4] = ["0.0.0.0", "127.0.0.1", "::", "::1"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Allow,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Exact,
    Subtree,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: Name,
    pub reach: Reach,
    pub action: Action,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub rules: Vec<Rule>,
    pub skipped: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    NoRules,
    TooManyRules,
}

pub fn parse(body: &[u8]) -> Result<Parsed, ParseError> {
    let mut parsed = Parsed {
        rules: Vec::new(),
        skipped: 0,
    };
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    for line in body.split(|byte| *byte == b'\n') {
        parsed.add_line(line)?;
    }
    if parsed.rules.is_empty() {
        return Err(ParseError::NoRules);
    }
    Ok(parsed)
}

impl Parsed {
    fn add_line(&mut self, line: &[u8]) -> Result<(), ParseError> {
        let Ok(line) = std::str::from_utf8(line) else {
            self.skipped += 1;
            return Ok(());
        };
        let line = content(line);
        if line.is_empty() {
            return Ok(());
        }
        let mut words = line.split_ascii_whitespace();
        let first = words.next().unwrap_or_default();
        let Some(second) = words.next() else {
            return self.add(pattern_rule(first));
        };
        if !HOSTS_ADDRESSES.contains(&first) {
            return self.add(None);
        }
        for host in std::iter::once(second).chain(words) {
            self.add(exact_rule(host))?;
        }
        Ok(())
    }

    fn add(&mut self, rule: Option<Rule>) -> Result<(), ParseError> {
        let Some(rule) = rule else {
            self.skipped += 1;
            return Ok(());
        };
        if self.rules.len() == MAX_RULES {
            return Err(ParseError::TooManyRules);
        }
        self.rules.push(rule);
        Ok(())
    }
}

fn content(line: &str) -> &str {
    let line = line.trim();
    let is_header = line.starts_with('[') && line.ends_with(']');
    if is_header || line.starts_with(['#', '!']) {
        return "";
    }
    let comment = line
        .match_indices('#')
        .find(|(at, _)| line[..*at].ends_with(char::is_whitespace));
    match comment {
        Some((at, _)) => line[..at].trim_end(),
        None => line,
    }
}

fn exact_rule(domain: &str) -> Option<Rule> {
    if !domain.strip_suffix('.').unwrap_or(domain).contains('.') {
        return None;
    }
    rule(domain, Reach::Exact, Action::Block)
}

fn pattern_rule(word: &str) -> Option<Rule> {
    let (action, filter) = match word.strip_prefix("@@") {
        Some(filter) => (Action::Allow, filter),
        None => (Action::Block, word),
    };
    if let Some(anchored) = filter.strip_prefix("||") {
        let anchored = anchored.strip_suffix('|').unwrap_or(anchored);
        let domain = anchored.strip_suffix('^')?;
        let domain = domain.strip_prefix("*.").unwrap_or(domain);
        return rule(domain, Reach::Subtree, action);
    }
    if action == Action::Allow {
        return None;
    }
    match word.strip_prefix("*.") {
        Some(domain) => rule(domain, Reach::Subtree, action),
        None => exact_rule(word),
    }
}

fn rule(domain: &str, reach: Reach, action: Action) -> Option<Rule> {
    if domain.parse::<IpAddr>().is_ok() {
        return None;
    }
    let name = Name::from_text(domain).ok()?;
    Some(Rule {
        name,
        reach,
        action,
    })
}
