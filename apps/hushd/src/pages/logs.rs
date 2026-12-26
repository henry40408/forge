use super::{LIST_SEPARATOR, RuleNotice, alert, fill, hidden, named, status};
use crate::dns::name::Name;
use crate::html;
use crate::logs::Outcome;
use crate::store::logs::{Row, StoredReason};
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};
use url::form_urlencoded::Serializer;

const LOGS: Text = Text {
    en: "Logs",
    zh: "查詢紀錄",
};
const INTRO_ADMIN: Text = Text {
    en: r#"Logs are kept for 7 days, up to 1,000,000 entries. "Allow" and "Block" affect all devices."#,
    zh: "紀錄保留 7 天，最多 100 萬筆。「放行」和「封鎖」會影響所有裝置。",
};
const INTRO: Text = Text {
    en: "Logs are kept for 7 days, up to 1,000,000 entries. If a site is blocked by mistake, ask an admin to allow it.",
    zh: "紀錄保留 7 天，最多 100 萬筆。有網站被誤擋時，請 admin 放行。",
};
const SEARCH_LABEL: Text = Text {
    en: "Domain or device",
    zh: "網域或裝置",
};
const RESULT: Text = Text {
    en: "Result",
    zh: "結果",
};
const ALL: Text = Text {
    en: "All",
    zh: "全部",
};
const ALLOWED: Text = Text {
    en: "Allowed",
    zh: "放行",
};
const ALLOWED_FROM_CACHE: Text = Text {
    en: "Allowed (cache)",
    zh: "放行（快取）",
};
const BLOCKED: Text = Text {
    en: "Blocked",
    zh: "攔截",
};
const FAILED: Text = Text {
    en: "Failed",
    zh: "失敗",
};
const ALLOW: Text = Text {
    en: "Allow",
    zh: "放行",
};
const BLOCK: Text = Text {
    en: "Block",
    zh: "封鎖",
};
const NOW_BLOCKED: Text = Text {
    en: "Now blocked",
    zh: "已改為封鎖",
};
const NOW_ALLOWED: Text = Text {
    en: "Now allowed",
    zh: "已改為放行",
};
const OWN_DOMAIN: Text = Text {
    en: "Your domain: {}",
    zh: "自己的網域：{}",
};
const NO_REPLY: Text = Text {
    en: "No reply from upstream DNS",
    zh: "上游 DNS 沒有回應",
};
const TOO_MANY_QUESTIONS: Text = Text {
    en: "Too many queries at once",
    zh: "同時查詢太多",
};
const PAGES: Text = Text {
    en: "Pages",
    zh: "分頁",
};
const OLDER: Text = Text {
    en: "Older logs",
    zh: "較舊的紀錄",
};
const NO_MATCH: Text = Text {
    en: "No logs match.",
    zh: "沒有符合的紀錄。",
};

#[derive(Clone, Default)]
pub struct LogQuery {
    pub text: String,
    pub outcome: Option<Outcome>,
    pub before: Option<i64>,
}

impl LogQuery {
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut query = LogQuery::default();
        for (name, value) in pairs {
            match name {
                "q" => query.text = value.trim().to_owned(),
                "result" => query.outcome = outcome_of(value),
                "before" => query.before = value.parse().ok(),
                _ => {}
            }
        }
        query
    }

    pub fn search(text: &str) -> Self {
        LogQuery {
            text: text.to_owned(),
            ..LogQuery::default()
        }
    }

    pub fn url(&self) -> String {
        self.url_with(None)
    }

    pub fn url_with(&self, extra: Option<(&str, &str)>) -> String {
        let mut pairs = Serializer::new(String::new());
        if !self.text.is_empty() {
            pairs.append_pair("q", &self.text);
        }
        if let Some(outcome) = self.outcome {
            pairs.append_pair("result", code_of(outcome));
        }
        if let Some(before) = self.before {
            pairs.append_pair("before", &before.to_string());
        }
        if let Some((name, value)) = extra {
            pairs.append_pair(name, value);
        }
        let pairs = pairs.finish();
        if pairs.is_empty() {
            return "/logs".to_owned();
        }
        format!("/logs?{pairs}")
    }
}

fn outcome_of(code: &str) -> Option<Outcome> {
    match code {
        "ok" => Some(Outcome::Allowed),
        "block" => Some(Outcome::Blocked),
        "fail" => Some(Outcome::Failed),
        _ => None,
    }
}

fn code_of(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Allowed => "ok",
        Outcome::Blocked => "block",
        Outcome::Failed => "fail",
    }
}

pub struct LogRow {
    pub row: Row,
    pub blocked_now: bool,
}

pub struct LogsView {
    pub query: LogQuery,
    pub rows: Vec<LogRow>,
    pub has_more: bool,
    pub notice: Option<RuleNotice>,
    pub error: Option<String>,
}

pub fn logs_page(viewer: Viewer, view: &LogsView) -> Html<String> {
    let lang = viewer.lang;
    let title = LOGS.get(lang);
    let intro = if viewer.is_admin { INTRO_ADMIN } else { INTRO };
    let notice = view
        .notice
        .as_ref()
        .map(|notice| status(&notice.text(lang)))
        .unwrap_or_default();
    let error = view.error.as_deref().map(alert).unwrap_or_default();
    let body = format!(
        r#"<h1>{title}</h1>{notice}<p class="meta">{}</p>{}{error}{}"#,
        intro.get(lang),
        search_form(&view.query, lang),
        results(viewer, view),
    );
    html::page(title, "/logs", viewer, &body)
}

fn search_form(query: &LogQuery, lang: Lang) -> String {
    let choices: String = [
        (None, ALL),
        (Some(Outcome::Blocked), BLOCKED),
        (Some(Outcome::Allowed), ALLOWED),
        (Some(Outcome::Failed), FAILED),
    ]
    .into_iter()
    .map(|(outcome, label)| {
        format!(
            r#"<button type="submit" name="result" value="{}" aria-pressed="{}">{}</button>"#,
            outcome.map(code_of).unwrap_or_default(),
            outcome == query.outcome,
            label.get(lang)
        )
    })
    .collect();
    format!(
        r#"<form method="get" action="/logs"><label>{}<input type="search" name="q" value="{}"></label><fieldset class="group"><legend class="visually-hidden">{}</legend>{choices}</fieldset></form>"#,
        SEARCH_LABEL.get(lang),
        escape(&query.text),
        RESULT.get(lang),
    )
}

fn results(viewer: Viewer, view: &LogsView) -> String {
    if view.rows.is_empty() {
        return format!(r#"<p class="meta">{}</p>"#, NO_MATCH.get(viewer.lang));
    }
    let back = view.query.url();
    let rows: String = view
        .rows
        .iter()
        .map(|row| log_row(viewer, row, &back))
        .collect();
    format!(
        r#"<ul class="list cells">{rows}</ul>{}"#,
        older_link(view, viewer.lang)
    )
}

fn older_link(view: &LogsView, lang: Lang) -> String {
    let Some(last) = view.rows.last().filter(|_| view.has_more) else {
        return String::new();
    };
    let older = LogQuery {
        before: Some(last.row.id),
        ..view.query.clone()
    };
    format!(
        r#"<nav aria-label="{}"><a href="{}">{}</a></nav>"#,
        PAGES.get(lang),
        escape(&older.url()),
        OLDER.get(lang)
    )
}

fn log_row(viewer: Viewer, row: &LogRow, back: &str) -> String {
    let lang = viewer.lang;
    let action = if viewer.is_admin {
        rule_form(row, back, lang)
    } else {
        String::new()
    };
    let why = row
        .row
        .reason
        .as_ref()
        .and_then(|reason| reason_text(reason, lang))
        .map(|text| format!(r#"<div class="meta">{text}</div>"#))
        .unwrap_or_default();
    format!(
        r#"<li><div>{}{why}</div><div class="meta">{} · {} · {}{}</div>{action}</li>"#,
        escape(&row.row.name),
        result_text(&row.row, lang),
        escape(&row.row.device),
        time_element(row.row.at),
        changed(row, lang),
    )
}

fn result_text(row: &Row, lang: Lang) -> String {
    if row.reason == Some(StoredReason::Cache) {
        return ALLOWED_FROM_CACHE.get(lang).to_owned();
    }
    outcome_text(row.outcome, lang)
}

fn outcome_text(outcome: Outcome, lang: Lang) -> String {
    match outcome {
        Outcome::Allowed => ALLOWED.get(lang).to_owned(),
        Outcome::Blocked => format!("<strong>{}</strong>", BLOCKED.get(lang)),
        Outcome::Failed => format!("<strong>{}</strong>", FAILED.get(lang)),
    }
}

fn changed(row: &LogRow, lang: Lang) -> String {
    let was_blocked = row.row.outcome == Outcome::Blocked;
    if row.row.outcome == Outcome::Failed || was_blocked == row.blocked_now {
        return String::new();
    }
    let text = if row.blocked_now {
        NOW_BLOCKED
    } else {
        NOW_ALLOWED
    };
    format!(" · {}", text.get(lang))
}

fn reason_text(reason: &StoredReason, lang: Lang) -> Option<String> {
    let text = match reason {
        StoredReason::OwnDomain(domain) => fill(OWN_DOMAIN, lang, &[&escape(domain)]),
        StoredReason::Lists(names) => escape(&names.join(LIST_SEPARATOR.get(lang))),
        StoredReason::NoReply => NO_REPLY.get(lang).to_owned(),
        StoredReason::TooManyQuestions => TOO_MANY_QUESTIONS.get(lang).to_owned(),
        StoredReason::Cache | StoredReason::Upstream => return None,
    };
    Some(text)
}

fn rule_form(row: &LogRow, back: &str, lang: Lang) -> String {
    let name = &row.row.name;
    let (kind, label) = if row.blocked_now {
        ("allow", ALLOW)
    } else {
        ("block", BLOCK)
    };
    let disabled = if Name::own_domain(name).is_ok() {
        ""
    } else {
        " disabled"
    };
    format!(
        r#"<form method="post" action="/rules">{}{}<div class="group"><button type="submit" name="kind" value="{kind}"{disabled}>{}{}</button></div></form>"#,
        hidden("domain", name),
        hidden("back", back),
        label.get(lang),
        named(lang, name),
    )
}
