pub mod channels;
pub mod check;
pub mod check_form;
pub mod confirm;
pub mod home;
pub mod project;
pub mod project_settings;
pub mod settings;
mod status;

use crate::html;
use crate::store::channels::Service;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

pub const NAME_REQUIRED: Text = Text {
    en: "Enter a name.",
    zh: "請輸入名稱。",
};
pub const NAME_HAS_CONTROL: Text = Text {
    en: "A name cannot have control characters.",
    zh: "名稱不能有控制字元。",
};
pub const NAME_TOO_LONG: Text = Text {
    en: "A name can have at most 80 characters.",
    zh: "名稱最多 80 個字元。",
};
pub const NAME_TAKEN: Text = Text {
    en: "This name is already used.",
    zh: "這個名稱已經用過了。",
};
const NOT_FOUND: Text = Text {
    en: "Not found",
    zh: "找不到",
};
const NOT_FOUND_NOTE: Text = Text {
    en: "This page does not exist, or you are not allowed to see it.",
    zh: "找不到這一頁，或你沒有權限。",
};
const BACK: Text = Text {
    en: "Back",
    zh: "返回",
};
const SENTENCE_GAP: Text = Text { en: " ", zh: "" };
const SHOW_CHANNELS: Text = Text {
    en: "Show channels",
    zh: "查看通知管道",
};

pub struct Rejected {
    pub error: Text,
    pub field: Option<&'static str>,
    pub typed: String,
}

impl Rejected {
    fn error_on(&self, field: &str, lang: Lang) -> Option<&'static str> {
        (self.field == Some(field)).then(|| self.error.get(lang))
    }
}

struct Field<'a> {
    label: &'a str,
    name: &'a str,
    value: &'a str,
    help: &'a str,
    extra: &'a str,
    error: Option<&'a str>,
}

pub fn not_found_page(viewer: Viewer) -> Html<String> {
    let title = NOT_FOUND.get(viewer.lang);
    let body = format!("<h1>{title}</h1><p>{}</p>", NOT_FOUND_NOTE.get(viewer.lang));
    html::page(title, "", viewer, &body)
}

fn service_name(service: Service) -> &'static str {
    match service {
        Service::Ntfy => "ntfy",
        Service::Pushover => "Pushover",
    }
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

fn counted(count: i64, (one, many): (Text, Text), lang: Lang) -> String {
    let text = if count == 1 { one } else { many };
    fill(text, lang, &[&count.to_string()])
}

fn status_note(message: Option<&str>) -> String {
    message
        .map(|message| format!(r#"<p role="status">{message}</p>"#))
        .unwrap_or_default()
}

fn alert(message: &str) -> String {
    format!(r#"<p role="alert">{message}</p>"#)
}

fn channels_alert(message: &str, project: i64, lang: Lang) -> String {
    alert(&format!(
        r#"{message}{}<a href="/projects/{project}/channels">{}</a>"#,
        SENTENCE_GAP.get(lang),
        SHOW_CHANNELS.get(lang)
    ))
}

fn autofocus(is_rejected: bool) -> &'static str {
    if is_rejected { " autofocus" } else { "" }
}

fn refresh_on_return(answers_form: bool) -> &'static str {
    if answers_form {
        ""
    } else {
        " data-refresh-on-return"
    }
}

fn rejection(rejected: Option<&Rejected>, lang: Lang) -> String {
    rejected
        .filter(|rejected| rejected.field.is_none())
        .map(|rejected| alert(rejected.error.get(lang)))
        .unwrap_or_default()
}

fn hidden(name: &str, value: &str) -> String {
    format!(
        r#"<input type="hidden" name="{name}" value="{}">"#,
        escape(value)
    )
}

fn field(field: &Field) -> String {
    let Field {
        label,
        name,
        value,
        help,
        extra,
        error,
    } = field;
    let (alerted, invalid, mut described) = match error {
        Some(message) => (
            format!(r#"<p role="alert" id="{name}-error">{message}</p>"#),
            r#" aria-invalid="true""#,
            vec![format!("{name}-error")],
        ),
        None => (String::new(), "", Vec::new()),
    };
    let note = if help.is_empty() {
        String::new()
    } else {
        described.push(format!("{name}-help"));
        format!(r#"<p class="meta" id="{name}-help">{help}</p>"#)
    };
    let described = if described.is_empty() {
        String::new()
    } else {
        format!(r#" aria-describedby="{}""#, described.join(" "))
    };
    format!(
        r#"{alerted}<label>{label}<input type="text" name="{name}" value="{}"{described}{invalid} {extra}></label>{note}"#,
        escape(value)
    )
}

fn split(heading: &str, body: &str) -> String {
    format!(r#"<section class="split"><h2>{heading}</h2><div>{body}</div></section>"#)
}

fn back_link(href: &str, lang: Lang) -> String {
    format!(r#"<p><a href="{href}">{}</a></p>"#, BACK.get(lang))
}
