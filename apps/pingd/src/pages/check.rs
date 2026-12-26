use super::project::CHANNELS;
use super::status::{FAILED, state_mark, status_mark, times};
use super::{SENTENCE_GAP, alert, fill, service_name, split, status_note};
use crate::checks::status::Status;
use crate::html;
use crate::store::channels::Row;
use crate::store::checks::Check;
use crate::store::projects::Project;
use crate::store::reports::{self, LogState, Report};
use crate::time::schedule::Schedule;
use crate::time::span;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

pub const DELETE_CHECK: Text = Text {
    en: "Delete check",
    zh: "刪除檢查",
};
const SILENT: Text = Text {
    en: "No channel is on, so nobody is notified.",
    zh: "沒有啟用通知管道，不會收到通知。",
};
const EVERY: Text = Text {
    en: "Every {}",
    zh: "每 {}",
};
const CRON_ZONE: Text = Text {
    en: "<code>{}</code> ({})",
    zh: "<code>{}</code>（{}）",
};
const GRACE: Text = Text {
    en: "grace time {}",
    zh: "寬限時間 {}",
};
const RUN_LIMIT: Text = Text {
    en: "run limit {}",
    zh: "執行時限 {}",
};
const PAUSE: Text = Text {
    en: "Pause",
    zh: "暫停",
};
const RESUME: Text = Text {
    en: "Resume",
    zh: "恢復",
};
const EDIT: Text = Text {
    en: "Edit",
    zh: "修改",
};
const RECENT: Text = Text {
    en: "Recent reports",
    zh: "最近的回報",
};
const DONE: Text = Text {
    en: "Done",
    zh: "完成",
};
const FAILED_WITH_CODE: Text = Text {
    en: "Failed (exit code {})",
    zh: "失敗（exit code {}）",
};
const STARTED: Text = Text {
    en: "Started",
    zh: "開始",
};
const RAN: Text = Text {
    en: "ran {}",
    zh: "執行 {}",
};
const RAN_BRIEFLY: Text = Text {
    en: "ran less than 1 second",
    zh: "執行不到 1 秒",
};
const LOG_TOO_LARGE: Text = Text {
    en: "The log was larger than 1 MB and was not kept.",
    zh: "log 超過 1 MB，沒有保留。",
};
const LOG_CUT_OFF: Text = Text {
    en: "The log is incomplete: the connection broke.",
    zh: "log 傳到一半中斷，不完整。",
};
const OLDER: Text = Text {
    en: "Older reports",
    zh: "較早的回報",
};
const NEWEST: Text = Text {
    en: "Newest reports",
    zh: "最新的回報",
};
const ONLY_LAST: Text = Text {
    en: "Only the last 100 are kept.",
    zh: "只保留最近 100 次。",
};
const NO_REPORTS: Text = Text {
    en: "No reports yet.",
    zh: "還沒有收到回報。",
};
const NO_CHANNELS: Text = Text {
    en: "This project has no channels yet.",
    zh: "這個專案還沒有通知管道。",
};
const ADD_ONE: Text = Text {
    en: r#"<a href="/projects/{}/channels">Add one</a>."#,
    zh: r#"<a href="/projects/{}/channels">新增一個</a>。"#,
};
const CHANNEL_LABEL: Text = Text {
    en: "{} ({})",
    zh: "{}（{}）",
};
const SAVE: Text = Text {
    en: "Save",
    zh: "儲存",
};
const HOW_TO: Text = Text {
    en: "How to report",
    zh: "怎麼回報",
};
const ADDRESS: Text = Text {
    en: "Report address",
    zh: "回報網址",
};
const ADDRESS_UNSET: Text = Text {
    en: "The admin has not set the external address yet. Make sure your job can reach this one.",
    zh: "admin 還沒設定對外網址。先確認排程工作連得到這個網址。",
};
const SIMPLE: Text = Text {
    en: "Add this after your job to report success and failure:",
    zh: "在工作後面加上這一行，成功和失敗都會回報：",
};
const FULL: Text = Text {
    en: "Also report the start, with a log:",
    zh: "也回報開始，並附上 log：",
};
const ENDING: Text = Text {
    en: "The address ends with the exit code: 0 is done, 1 to 255 is failed.",
    zh: "網址的最後是 exit code：0 是完成，1 到 255 是失敗。",
};
const LEAK: Text = Text {
    en: "Anyone who knows this address can report. If it leaks, renew it; the old one stops working at once.",
    zh: "知道這個網址的人都能回報。外流時換一個，舊的立即失效。",
};
const RENEW: Text = Text {
    en: "Renew address",
    zh: "換新的網址",
};
const DELETE_WARNING: Text = Text {
    en: "Its history is deleted too, and its report address stops working at once.",
    zh: "紀錄會一起刪除，回報網址立即失效。",
};
const ADDED: Text = Text {
    en: "Check added. Add a command from below to your job; timing starts with the first report.",
    zh: "已新增檢查。把下面的指令加到排程工作，第一次回報後開始計時。",
};
const SAVED: Text = Text {
    en: "Saved.",
    zh: "已儲存。",
};
const PAUSED: Text = Text {
    en: "Paused. Reports are still accepted, but nobody is notified.",
    zh: "已暫停，仍然接受回報，但不通知。",
};
const RESUMED: Text = Text {
    en: "Resumed.",
    zh: "已恢復。",
};
const RENEWED: Text = Text {
    en: "The address is new and the old one no longer works. Update the command in your job.",
    zh: "已換成新的網址，舊的已失效。記得更新排程工作裡的指令。",
};
const CHANNELS_SAVED: Text = Text {
    en: "Channels saved.",
    zh: "已儲存通知管道。",
};

#[derive(Clone, Copy)]
pub enum Notice {
    Added,
    Saved,
    Paused,
    Resumed,
    Renewed,
    Channels,
}

impl Notice {
    fn text(self) -> Text {
        match self {
            Notice::Added => ADDED,
            Notice::Saved => SAVED,
            Notice::Paused => PAUSED,
            Notice::Resumed => RESUMED,
            Notice::Renewed => RENEWED,
            Notice::Channels => CHANNELS_SAVED,
        }
    }
}

pub struct ChannelChoice {
    pub row: Row,
    pub on: bool,
}

pub struct ReportAddress {
    pub url: String,
    pub is_set: bool,
}

pub struct CheckView {
    pub project: Project,
    pub check: Check,
    pub channels: Vec<ChannelChoice>,
    pub history: reports::Page,
    pub is_older: bool,
    pub address: ReportAddress,
    pub notice: Option<Notice>,
    pub now: i64,
}

pub fn clean_log(bytes: &[u8]) -> String {
    let cut = bytes
        .iter()
        .take(3)
        .take_while(|&&byte| byte & 0b1100_0000 == 0b1000_0000)
        .count();
    String::from_utf8_lossy(&bytes[cut..])
        .chars()
        .map(|character| if character == '\r' { '\n' } else { character })
        .filter(|&character| matches!(character, '\n' | '\t') || !character.is_control())
        .collect()
}

pub fn check_page(viewer: Viewer, view: &CheckView) -> Html<String> {
    let lang = viewer.lang;
    let body = format!(
        "{}{}{}{}{}",
        summary(view, lang),
        split(RECENT.get(lang), &history(view, lang)),
        split(CHANNELS.get(lang), &channel_picks(view, lang)),
        split(HOW_TO.get(lang), &how_to_report(view, lang)),
        split(DELETE_CHECK.get(lang), &delete_form(view.check.id, lang)),
    );
    html::page(&view.check.name, "", viewer, &body)
}

fn summary(view: &CheckView, lang: Lang) -> String {
    let check = &view.check;
    let subject = &check.subject;
    let status = Status::of(&subject.times, subject.paused, view.now);
    let warning = if view.channels.iter().any(|choice| choice.on) || subject.paused {
        String::new()
    } else {
        alert(SILENT.get(lang))
    };
    format!(
        r#"<h1>{}</h1>{}<p class="meta" data-refresh-on-return><a href="/projects/{}">{}</a></p>{warning}{}<p class="meta">{}</p><p class="meta">{}</p>{}"#,
        escape(&check.name),
        status_note(view.notice.map(|notice| notice.text().get(lang))),
        view.project.id,
        escape(&view.project.name),
        status_mark("p", status, lang),
        times(subject, status, lang),
        plan_text(check, lang),
        actions(check, lang),
    )
}

fn plan_text(check: &Check, lang: Lang) -> String {
    let plan = &check.subject.plan;
    let schedule = match &plan.schedule {
        Schedule::Every(every) => fill(EVERY, lang, &[&span::show(*every, lang)]),
        Schedule::Cron { cron, zone } => fill(
            CRON_ZONE,
            lang,
            &[
                &escape(cron.text()),
                &escape(zone.iana_name().unwrap_or("UTC")),
            ],
        ),
    };
    format!(
        "{schedule} · {} · {}",
        fill(GRACE, lang, &[&span::show(plan.grace, lang)]),
        fill(RUN_LIMIT, lang, &[&span::show(plan.run_limit, lang)]),
    )
}

fn actions(check: &Check, lang: Lang) -> String {
    let id = check.id;
    let (path, label) = if check.subject.paused {
        ("resume", RESUME)
    } else {
        ("pause", PAUSE)
    };
    format!(
        r#"<form method="post" action="/checks/{id}/{path}"><div class="group"><button type="submit">{}</button><button type="submit" formmethod="get" formaction="/checks/{id}/edit">{}</button></div></form>"#,
        label.get(lang),
        EDIT.get(lang)
    )
}

fn history(view: &CheckView, lang: Lang) -> String {
    let running = running_line(view, lang);
    let lines: String = view
        .history
        .reports
        .iter()
        .map(|report| report_line(report, lang))
        .collect();
    if running.is_empty() && lines.is_empty() && !view.is_older {
        return format!(r#"<p class="meta">{}</p>"#, NO_REPORTS.get(lang));
    }
    format!(
        r#"<ul class="list">{running}{lines}</ul>{}<p class="meta">{}</p>"#,
        history_links(view, lang),
        ONLY_LAST.get(lang)
    )
}

fn running_line(view: &CheckView, lang: Lang) -> String {
    let times = &view.check.subject.times;
    if view.is_older || times.open_since.is_none() {
        return String::new();
    }
    let Some(started) = times.started_at.or(times.open_since) else {
        return String::new();
    };
    format!(
        r#"<li>{}<span class="meta">{}</span></li>"#,
        state_mark("span", STARTED.get(lang), " muted"),
        time_element(started)
    )
}

fn report_line(report: &Report, lang: Lang) -> String {
    let label = result_mark(report, lang);
    let took = report
        .took
        .map(|took| {
            let text = if took > 0 {
                fill(RAN, lang, &[&span::show(took, lang)])
            } else {
                RAN_BRIEFLY.get(lang).to_owned()
            };
            format!(r#"<span class="meta">{text}</span>"#)
        })
        .unwrap_or_default();
    format!(
        r#"<li>{label}<span class="meta">{}</span>{took}{}</li>"#,
        time_element(report.at),
        log_part(report, lang)
    )
}

fn result_mark(report: &Report, lang: Lang) -> String {
    if !report.failed {
        return state_mark("span", DONE.get(lang), "");
    }
    let label = match report.exit_code {
        Some(code) => fill(FAILED_WITH_CODE, lang, &[&code.to_string()]),
        None => FAILED.get(lang).to_owned(),
    };
    state_mark("span", &label, " error")
}

fn log_part(report: &Report, lang: Lang) -> String {
    let note = match report.log_state {
        LogState::Complete => None,
        LogState::TooLarge => Some(LOG_TOO_LARGE),
        LogState::CutOff => Some(LOG_CUT_OFF),
    };
    let note = note
        .map(|note| format!(r#"<div class="meta">{}</div>"#, note.get(lang)))
        .unwrap_or_default();
    let log = clean_log(&report.log);
    if log.is_empty() {
        return note;
    }
    format!(
        r#"{note}<div><details><summary>log</summary><pre tabindex="0">{}</pre></details></div>"#,
        escape(&log)
    )
}

fn history_links(view: &CheckView, lang: Lang) -> String {
    let id = view.check.id;
    let older = view
        .history
        .older
        .map(|before| {
            format!(
                r#"<p><a href="/checks/{id}?before={before}">{}</a></p>"#,
                OLDER.get(lang)
            )
        })
        .unwrap_or_default();
    if !view.is_older {
        return older;
    }
    format!(
        r#"{older}<p><a href="/checks/{id}">{}</a></p>"#,
        NEWEST.get(lang)
    )
}

fn channel_picks(view: &CheckView, lang: Lang) -> String {
    if view.channels.is_empty() {
        return format!(
            "<p>{}{}{}</p>",
            NO_CHANNELS.get(lang),
            SENTENCE_GAP.get(lang),
            fill(ADD_ONE, lang, &[&view.project.id.to_string()])
        );
    }
    let picks: String = view
        .channels
        .iter()
        .map(|choice| channel_pick(choice, lang))
        .collect();
    format!(
        r#"<form method="post" action="/checks/{}/channels"><ul class="picks">{picks}</ul><button type="submit">{}</button></form>"#,
        view.check.id,
        SAVE.get(lang)
    )
}

fn channel_pick(choice: &ChannelChoice, lang: Lang) -> String {
    let channel = &choice.row.channel;
    let id = channel.id;
    let checked = if choice.on { " checked" } else { "" };
    let label = fill(
        CHANNEL_LABEL,
        lang,
        &[&escape(&channel.name), service_name(channel.service)],
    );
    format!(
        r#"<li><input type="checkbox" name="on" id="ch{id}" value="{id}"{checked}><label for="ch{id}">{label}</label></li>"#
    )
}

fn how_to_report(view: &CheckView, lang: Lang) -> String {
    let link = escape(&view.address.url);
    let unset = if view.address.is_set {
        String::new()
    } else {
        format!(r#"<p class="meta">{}</p>"#, ADDRESS_UNSET.get(lang))
    };
    format!(
        r#"<form><label>{}<input type="text" readonly value="{link}"></label></form>{unset}{}<p class="meta">{}</p><form method="post" action="/checks/{}/renew"><button type="submit">{}</button></form>"#,
        ADDRESS.get(lang),
        commands(&link, lang),
        LEAK.get(lang),
        view.check.id,
        RENEW.get(lang)
    )
}

fn commands(link: &str, lang: Lang) -> String {
    let simple = format!("./backup.sh; curl -fsS -m 10 --retry 5 {link}/$?");
    let full = [
        format!("curl -fsS -m 10 --retry 5 {link}/start"),
        "./backup.sh &gt; /tmp/backup.log 2&gt;&amp;1".to_owned(),
        "code=$?".to_owned(),
        format!(
            "tail -c 10240 /tmp/backup.log | curl -fsS -m 10 --retry 5 --data-binary @- {link}/$code"
        ),
    ]
    .join("\n");
    format!(
        r#"<p>{}</p><pre tabindex="0">{simple}</pre><p>{}</p><pre tabindex="0">{full}</pre><p class="meta">{}</p>"#,
        SIMPLE.get(lang),
        FULL.get(lang),
        ENDING.get(lang)
    )
}

fn delete_form(check: i64, lang: Lang) -> String {
    format!(
        r#"<p>{}</p><form method="get" action="/checks/{check}/delete"><button type="submit">{}</button></form>"#,
        DELETE_WARNING.get(lang),
        DELETE_CHECK.get(lang)
    )
}
