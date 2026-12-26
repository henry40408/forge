use super::status::{status_mark, times};
use super::{SENTENCE_GAP, alert, counted, status_note};
use crate::checks::status::Status;
use crate::html;
use crate::store::channels::Row;
use crate::store::checks::Listed;
use crate::store::projects::Project;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const ALL_PROJECTS: Text = Text {
    en: "All projects",
    zh: "所有專案",
};
const CHECKS_TAB: Text = Text {
    en: "Checks",
    zh: "檢查",
};
pub const CHANNELS: Text = Text {
    en: "Channels",
    zh: "通知管道",
};
const SETTINGS_TAB: Text = Text {
    en: "Settings",
    zh: "設定",
};
const EMPTY: Text = Text {
    en: "No checks yet. A check watches one scheduled job.",
    zh: "還沒有檢查。一個檢查監控一個排程工作。",
};
pub const ADD_CHECK: Text = Text {
    en: "Add check",
    zh: "新增檢查",
};
const SILENT: Text = Text {
    en: "No channel is on, so nobody is notified",
    zh: "沒有啟用通知管道，不會收到通知",
};
const NOT_DELIVERED: (Text, Text) = (
    Text {
        en: "{} notification was not delivered.",
        zh: "有 {} 則通知沒有送達。",
    },
    Text {
        en: "{} notifications were not delivered.",
        zh: "有 {} 則通知沒有送達。",
    },
);
const CANNOT_SEND: Text = Text {
    en: "A channel cannot send notifications.",
    zh: "有通知管道送不出通知。",
};
const SHOW_CHANNELS: Text = Text {
    en: "Show channels",
    zh: "查看通知管道",
};
const ADDED: Text = Text {
    en: "Project added. Now add a channel, then a check.",
    zh: "已新增專案。接著新增通知管道，再新增檢查。",
};
const CHECK_DELETED: Text = Text {
    en: "Check deleted.",
    zh: "已刪除檢查。",
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Checks,
    Channels,
    Settings,
}

#[derive(Clone, Copy)]
pub enum Notice {
    Added,
    CheckDeleted,
}

pub struct ProjectView {
    pub project: Project,
    pub checks: Vec<Listed>,
    pub channels: Vec<Row>,
    pub notice: Option<Notice>,
    pub now: i64,
}

pub fn tabs(project: i64, current: Tab, lang: Lang) -> String {
    let links = [
        (Tab::Checks, "", CHECKS_TAB),
        (Tab::Channels, "/channels", CHANNELS),
        (Tab::Settings, "/settings", SETTINGS_TAB),
    ];
    let shown: Vec<String> = links
        .iter()
        .map(|(tab, path, text)| {
            let label = text.get(lang);
            if *tab == current {
                return label.to_owned();
            }
            format!(r#"<a href="/projects/{project}{path}">{label}</a>"#)
        })
        .collect();
    format!(
        r#"<p class="meta"><a href="/">{}</a> · {}</p>"#,
        ALL_PROJECTS.get(lang),
        shown.join(" · ")
    )
}

pub fn project_page(viewer: Viewer, view: &ProjectView) -> Html<String> {
    let lang = viewer.lang;
    let id = view.project.id;
    let notice = view.notice.map(|notice| match notice {
        Notice::Added => ADDED.get(lang),
        Notice::CheckDeleted => CHECK_DELETED.get(lang),
    });
    let body = format!(
        r#"<h1>{}</h1>{}{}{}{}<form method="get" action="/projects/{id}/new"><button type="submit">{}</button></form>"#,
        escape(&view.project.name),
        status_note(notice),
        tabs(id, Tab::Checks, lang),
        delivery_alert(view, lang),
        check_list(view, lang),
        ADD_CHECK.get(lang),
    );
    html::page(&view.project.name, "", viewer, &body)
}

fn delivery_alert(view: &ProjectView, lang: Lang) -> String {
    let troubled: Vec<&Row> = view
        .channels
        .iter()
        .filter(|row| row.channel.problem.is_some())
        .collect();
    if troubled.is_empty() {
        return String::new();
    }
    let waiting: i64 = troubled.iter().map(|row| row.waiting).sum();
    let message = if waiting > 0 {
        counted(waiting, NOT_DELIVERED, lang)
    } else {
        CANNOT_SEND.get(lang).to_owned()
    };
    alert(&format!(
        r#"{message}{}<a href="/projects/{}/channels">{}</a>"#,
        SENTENCE_GAP.get(lang),
        view.project.id,
        SHOW_CHANNELS.get(lang)
    ))
}

fn check_list(view: &ProjectView, lang: Lang) -> String {
    if view.checks.is_empty() {
        return format!("<p data-refresh-on-return>{}</p>", EMPTY.get(lang));
    }
    let rows: String = view
        .checks
        .iter()
        .map(|listed| check_row(listed, view.now, lang))
        .collect();
    format!(r#"<ul class="list cells" data-refresh-on-return>{rows}</ul>"#)
}

fn check_row(listed: &Listed, now: i64, lang: Lang) -> String {
    let check = &listed.check;
    let subject = &check.subject;
    let status = Status::of(&subject.times, subject.paused, now);
    let silent = if listed.has_channel || subject.paused {
        String::new()
    } else {
        format!(r#"<div class="meta">{}</div>"#, SILENT.get(lang))
    };
    format!(
        r#"<li><div><a href="/checks/{}">{}</a>{silent}</div><div class="meta">{}<div>{}</div></div></li>"#,
        check.id,
        escape(&check.name),
        status_mark("div", status, lang),
        times(subject, status, lang),
    )
}
