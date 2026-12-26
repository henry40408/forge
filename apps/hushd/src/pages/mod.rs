pub mod devices;
pub mod filters;
pub mod home;
pub mod logs;
pub mod upstreams;

use crate::html;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const NOT_FOUND: Text = Text {
    en: "Not found",
    zh: "找不到",
};
const NOT_FOUND_NOTE: Text = Text {
    en: "This page does not exist, or you are not allowed to see it.",
    zh: "找不到這一頁，或你沒有權限。",
};
const RULE_DELETED: Text = Text {
    en: "Rule for {} deleted.",
    zh: "已刪除 {} 的規則。",
};
const RULE_ALLOWED: Text = Text {
    en: "{} and its subdomains are now allowed on all devices.",
    zh: "所有裝置都已放行 {}，包含子網域。",
};
const RULE_BLOCKED: Text = Text {
    en: "{} and its subdomains are now blocked on all devices.",
    zh: "所有裝置都已封鎖 {}，包含子網域。",
};
const RULE_STILL_ALLOWED: Text = Text {
    en: "{} is on the block list, but {} is allowed, so it stays allowed.",
    zh: "已封鎖 {}，但 {} 已放行，所以仍然放行。",
};
const BEFORE_NAME: Text = Text {
    en: ": ", zh: "："
};
const LIST_SEPARATOR: Text = Text {
    en: ", ", zh: "、"
};

pub enum RuleNotice {
    Allowed(String),
    Blocked(String),
    StillAllowed { domain: String, parent: String },
    Deleted(String),
}

impl RuleNotice {
    fn text(&self, lang: Lang) -> String {
        match self {
            RuleNotice::Allowed(domain) => fill(RULE_ALLOWED, lang, &[&escape(domain)]),
            RuleNotice::Blocked(domain) => fill(RULE_BLOCKED, lang, &[&escape(domain)]),
            RuleNotice::Deleted(domain) => fill(RULE_DELETED, lang, &[&escape(domain)]),
            RuleNotice::StillAllowed { domain, parent } => fill(
                RULE_STILL_ALLOWED,
                lang,
                &[&escape(domain), &escape(parent)],
            ),
        }
    }
}

pub fn not_found_page(viewer: Viewer) -> Html<String> {
    let title = NOT_FOUND.get(viewer.lang);
    let body = format!("<h1>{title}</h1><p>{}</p>", NOT_FOUND_NOTE.get(viewer.lang));
    html::page(title, "", viewer, &body)
}

fn fill(text: Text, lang: Lang, values: &[&str]) -> String {
    let mut parts = text.get(lang).split("{}");
    let mut filled = parts.next().unwrap_or_default().to_owned();
    for (value, part) in values.iter().zip(parts) {
        filled.push_str(value);
        filled.push_str(part);
    }
    filled
}

fn grouped(number: i64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn status(message: &str) -> String {
    format!(r#"<p role="status">{message}</p>"#)
}

fn alert(message: &str) -> String {
    format!(r#"<p role="alert">{message}</p>"#)
}

fn hidden(name: &str, value: &str) -> String {
    format!(
        r#"<input type="hidden" name="{name}" value="{}">"#,
        escape(value)
    )
}

fn named(lang: Lang, name: &str) -> String {
    format!(
        r#"<span class="visually-hidden">{}{}</span>"#,
        BEFORE_NAME.get(lang),
        escape(name)
    )
}
