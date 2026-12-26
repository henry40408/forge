use super::project::{CHANNELS, Tab, tabs};
use super::status::state_mark;
use super::{
    Field, Rejected, SENTENCE_GAP, alert, autofocus, counted, field, fill, hidden,
    refresh_on_return, rejection, service_name, status_note,
};
use crate::html;
use crate::store::channels::{Problem, Row, Service};
use crate::store::projects::Project;
use crate::store::settings::Settings;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

pub const TOO_MANY: Text = Text {
    en: "At most 10 channels in a project.",
    zh: "一個專案最多 10 個通知管道。",
};
pub const BAD_TOPIC: Text = Text {
    en: "A topic can only have letters, digits, - and _, at most 64 characters.",
    zh: "Topic 只能用英文字母、數字、- 和 _，最多 64 個字元。",
};
pub const BAD_USER_KEY: Text = Text {
    en: "A user key is 30 letters and digits.",
    zh: "User key 是 30 個英文字母和數字。",
};
const EMPTY: Text = Text {
    en: "No channels yet, so nobody is notified.",
    zh: "還沒有通知管道，所以不會收到通知。",
};
const USED_BY: (Text, Text) = (
    Text {
        en: "used by {} check",
        zh: "{} 個檢查使用",
    },
    Text {
        en: "used by {} checks",
        zh: "{} 個檢查使用",
    },
);
const TEST: Text = Text {
    en: "Test",
    zh: "測試",
};
const DELETE: Text = Text {
    en: "Delete",
    zh: "刪除",
};
const BEFORE_NAME: Text = Text {
    en: ": ", zh: "："
};
const CANNOT_SEND: Text = Text {
    en: "Cannot send: {}",
    zh: "傳送失敗：{}",
};
const NO_ANSWER: Text = Text {
    en: "no answer from the server",
    zh: "server 沒有回應",
};
const BAD_CERTIFICATE: Text = Text {
    en: "invalid certificate",
    zh: "憑證無效",
};
const BAD_STATUS: Text = Text {
    en: "the server answered HTTP {}",
    zh: "server 回覆 HTTP {}",
};
const REFUSED: Text = Text {
    en: "refused by Pushover (HTTP {})",
    zh: "Pushover 拒絕（HTTP {}）",
};
const GAVE_UP: Text = Text {
    en: "Gave up after 24 hours",
    zh: "重試 24 小時後放棄",
};
const WAITING: (Text, Text) = (
    Text {
        en: "{} notification waits for another try, for up to 24 hours",
        zh: "{} 則通知等待重試，最多 24 小時",
    },
    Text {
        en: "{} notifications wait for another try, for up to 24 hours",
        zh: "{} 則通知等待重試，最多 24 小時",
    },
);
const HELD: (Text, Text) = (
    Text {
        en: r#"{} notification was not delivered. Check the user key, then press "Test" to send again."#,
        zh: "{} 則通知沒有送達。確認 user key，再按「測試」重送。",
    },
    Text {
        en: r#"{} notifications were not delivered. Check the user key, then press "Test" to send again."#,
        zh: "{} 則通知沒有送達。確認 user key，再按「測試」重送。",
    },
);
const ADD_HEADING: Text = Text {
    en: "Add channel",
    zh: "新增通知管道",
};
const KIND: Text = Text {
    en: "Type",
    zh: "種類",
};
const NOT_SET_UP: Text = Text {
    en: "{} is not set up yet, so you cannot add it.",
    zh: "還沒有設定 {}，不能新增。",
};
const SET_IT_UP: Text = Text {
    en: r#"Set it up under <a href="/settings">Notifications</a>."#,
    zh: r#"到<a href="/settings">通知服務</a>設定。"#,
};
const ASK_ADMIN: Text = Text {
    en: "Ask an admin to set it up.",
    zh: "請 admin 設定。",
};
const NAME: Text = Text {
    en: "Name",
    zh: "名稱",
};
const NAME_PLACEHOLDER: Text = Text {
    en: "My phone",
    zh: "我的手機",
};
const TOPIC_HELP: Text = Text {
    en: "Subscribe to the same topic in the ntfy app. The server is {}.",
    zh: "在 ntfy app 訂閱同一個 topic。server 是 {}。",
};
const USER_KEY_HELP: Text = Text {
    en: "At the top right of pushover.net after you sign in. 30 characters.",
    zh: "登入 pushover.net 後，在首頁右上角。30 個字元。",
};
const APPLY: Text = Text {
    en: "Turn on for all existing checks",
    zh: "現有的檢查全部啟用",
};
const ADDED: Text = Text {
    en: r#""{}" added. Press "Test" to see whether it arrives."#,
    zh: "已新增「{}」。按「測試」確認收得到。",
};
const DELETED: Text = Text {
    en: "Channel deleted.",
    zh: "已刪除通知管道。",
};
const TEST_SENT: Text = Text {
    en: r#"Test notification sent to "{}"."#,
    zh: "已送出測試通知到「{}」。",
};
const TEST_FAILED: Text = Text {
    en: r#"The test notification did not reach "{}": {}."#,
    zh: "測試通知送不到「{}」：{}。",
};
const TEST_TOO_SOON: Text = Text {
    en: "Try again soon; tests need at least 10 seconds between them.",
    zh: "請稍後再試，兩次測試至少隔 10 秒。",
};
const TEST_NOT_SET_UP: Text = Text {
    en: "{} is not set up, so it cannot be tested.",
    zh: "{} 還沒有設定，不能測試。",
};

pub enum Notice {
    Added(String),
    Deleted,
    TestSent(String),
    TestFailed(String, Problem),
    TestTooSoon,
    TestNotSetUp(Service),
}

pub struct ChannelForm {
    pub service: Service,
    pub name: String,
    pub target: String,
    pub apply: bool,
}

pub struct ChannelsView {
    pub project: Project,
    pub rows: Vec<Row>,
    pub settings: Settings,
    pub has_checks: bool,
    pub form: ChannelForm,
    pub error: Option<Rejected>,
    pub notice: Option<Notice>,
    pub answers_form: bool,
}

pub fn is_set_up(settings: &Settings, service: Service) -> bool {
    match service {
        Service::Ntfy => settings.ntfy_url.is_some(),
        Service::Pushover => settings.pushover_token.is_some(),
    }
}

pub fn channels_page(viewer: Viewer, view: &ChannelsView) -> Html<String> {
    let lang = viewer.lang;
    let project = &view.project;
    let notice = view.notice.as_ref().map(|notice| notice_text(notice, lang));
    let body = format!(
        "<h1>{}</h1>{}{}<h2>{}</h2>{}<h2>{}</h2>{}{}{}",
        escape(&project.name),
        notice_line(view.notice.as_ref(), notice.as_deref()),
        tabs(project.id, Tab::Channels, lang),
        CHANNELS.get(lang),
        channel_list(view, lang),
        ADD_HEADING.get(lang),
        service_picker(view, lang),
        rejection(view.error.as_ref(), lang),
        add_form(view, viewer),
    );
    html::page(&project.name, "", viewer, &body)
}

fn notice_line(notice: Option<&Notice>, text: Option<&str>) -> String {
    match (notice, text) {
        (Some(Notice::TestFailed(..)), Some(text)) => alert(text),
        _ => status_note(text),
    }
}

fn notice_text(notice: &Notice, lang: Lang) -> String {
    match notice {
        Notice::Added(name) => fill(ADDED, lang, &[&escape(name)]),
        Notice::Deleted => DELETED.get(lang).to_owned(),
        Notice::TestSent(name) => fill(TEST_SENT, lang, &[&escape(name)]),
        Notice::TestFailed(name, problem) => {
            fill(TEST_FAILED, lang, &[&escape(name), &reason(*problem, lang)])
        }
        Notice::TestTooSoon => TEST_TOO_SOON.get(lang).to_owned(),
        Notice::TestNotSetUp(service) => fill(TEST_NOT_SET_UP, lang, &[service_name(*service)]),
    }
}

fn channel_list(view: &ChannelsView, lang: Lang) -> String {
    let refresh = refresh_on_return(view.answers_form);
    if view.rows.is_empty() {
        return format!("<p{refresh}>{}</p>", EMPTY.get(lang));
    }
    let rows: String = view.rows.iter().map(|row| channel_row(row, lang)).collect();
    format!(r#"<ul class="list cells"{refresh}>{rows}</ul>"#)
}

fn channel_row(row: &Row, lang: Lang) -> String {
    let channel = &row.channel;
    let name = format!(
        r#"<span class="visually-hidden">{}{}</span>"#,
        BEFORE_NAME.get(lang),
        escape(&channel.name)
    );
    format!(
        r#"<li><div>{}</div><div class="meta">{} · {} · {}{}</div><form method="post" action="/channels/{id}/test"><div class="group"><button type="submit">{}{name}</button><button type="submit" formaction="/channels/{id}/delete">{}{name}</button></div></form></li>"#,
        escape(&channel.name),
        service_name(channel.service),
        escape(&masked(channel.service, &channel.target)),
        counted(row.checks, USED_BY, lang),
        failing(row, lang),
        TEST.get(lang),
        DELETE.get(lang),
        id = channel.id,
    )
}

fn masked(service: Service, target: &str) -> String {
    if service == Service::Ntfy {
        return target.to_owned();
    }
    let head: String = target.chars().take(4).collect();
    let skipped = target.chars().count().saturating_sub(4);
    let tail: String = target.chars().skip(skipped).collect();
    format!("{head}…{tail}")
}

fn failing(row: &Row, lang: Lang) -> String {
    let Some(problem) = row.channel.problem else {
        return String::new();
    };
    let text = match problem {
        Problem::GaveUp => reason(problem, lang),
        _ => fill(CANNOT_SEND, lang, &[&reason(problem, lang)]),
    };
    let mark = state_mark("div", &text, " error");
    if row.waiting == 0 {
        return mark;
    }
    let texts = match problem {
        Problem::Refused(_) => HELD,
        _ => WAITING,
    };
    format!("{mark}{}", counted(row.waiting, texts, lang))
}

fn reason(problem: Problem, lang: Lang) -> String {
    match problem {
        Problem::NoAnswer => NO_ANSWER.get(lang).to_owned(),
        Problem::Certificate => BAD_CERTIFICATE.get(lang).to_owned(),
        Problem::Status(code) => fill(BAD_STATUS, lang, &[&code.to_string()]),
        Problem::Refused(code) => fill(REFUSED, lang, &[&code.to_string()]),
        Problem::GaveUp => GAVE_UP.get(lang).to_owned(),
    }
}

fn service_picker(view: &ChannelsView, lang: Lang) -> String {
    let buttons: String = [(Service::Ntfy, "ntfy"), (Service::Pushover, "pushover")]
        .into_iter()
        .map(|(service, value)| {
            format!(
                r#"<button type="submit" name="kind" value="{value}" aria-pressed="{}">{}</button>"#,
                service == view.form.service,
                service_name(service)
            )
        })
        .collect();
    format!(
        r#"<form method="get" action="/projects/{}/channels"><fieldset class="group"><legend class="visually-hidden">{}</legend>{buttons}</fieldset></form>"#,
        view.project.id,
        KIND.get(lang)
    )
}

fn add_form(view: &ChannelsView, viewer: Viewer) -> String {
    let lang = viewer.lang;
    let service = view.form.service;
    if !is_set_up(&view.settings, service) {
        return not_set_up(service, viewer);
    }
    let kind = match service {
        Service::Ntfy => "ntfy",
        Service::Pushover => "pushover",
    };
    let error_on = |name| view.error.as_ref()?.error_on(name, lang);
    let is_on_target = error_on("target").is_some();
    let name = field(&Field {
        label: NAME.get(lang),
        name: "name",
        value: &view.form.name,
        help: "",
        extra: &format!(
            r#"required maxlength="80" placeholder="{}"{}"#,
            NAME_PLACEHOLDER.get(lang),
            autofocus(view.error.is_some() && !is_on_target)
        ),
        error: error_on("name"),
    });
    format!(
        r#"<form method="post" action="/projects/{}/channels">{}{name}{}{}<button type="submit">{}</button></form>"#,
        view.project.id,
        hidden("kind", kind),
        target_field(view, error_on("target"), lang),
        apply_choice(view, lang),
        ADD_HEADING.get(lang)
    )
}

fn not_set_up(service: Service, viewer: Viewer) -> String {
    let lang = viewer.lang;
    let way = if viewer.is_admin {
        SET_IT_UP
    } else {
        ASK_ADMIN
    };
    format!(
        "<p>{}{}{}</p>",
        fill(NOT_SET_UP, lang, &[service_name(service)]),
        SENTENCE_GAP.get(lang),
        way.get(lang)
    )
}

fn target_field(view: &ChannelsView, error: Option<&str>, lang: Lang) -> String {
    let (label, help, length) = match view.form.service {
        Service::Ntfy => {
            let server = view.settings.ntfy_url.as_deref().unwrap_or_default();
            ("Topic", fill(TOPIC_HELP, lang, &[&escape(server)]), 64)
        }
        Service::Pushover => ("User key", USER_KEY_HELP.get(lang).to_owned(), 30),
    };
    field(&Field {
        label,
        name: "target",
        value: &view.form.target,
        help: &help,
        extra: &format!(
            r#"required maxlength="{length}" autocapitalize="off" autocorrect="off" spellcheck="false"{}"#,
            autofocus(error.is_some())
        ),
        error,
    })
}

fn apply_choice(view: &ChannelsView, lang: Lang) -> String {
    if !view.has_checks {
        return String::new();
    }
    let checked = if view.form.apply { " checked" } else { "" };
    format!(
        r#"<ul class="picks"><li><input type="checkbox" name="apply" id="apply" value="1"{checked}><label for="apply">{}</label></li></ul>"#,
        APPLY.get(lang)
    )
}
