use super::fill;
use crate::checks::Subject;
use crate::checks::status::Status;
use ui::{Lang, Text, time_element};

pub const NEW: Text = Text {
    en: "No report yet",
    zh: "還沒回報",
};
pub const NORMAL: Text = Text {
    en: "Normal",
    zh: "正常",
};
const RUNNING: Text = Text {
    en: "Running",
    zh: "執行中",
};
pub const FAILED: Text = Text {
    en: "Failed",
    zh: "失敗",
};
pub const PAUSED: Text = Text {
    en: "Paused",
    zh: "已暫停",
};
const LATE: Text = Text {
    en: "Overdue: no report in time",
    zh: "逾時：沒有準時回報",
};
const RAN_LONG: Text = Text {
    en: "Overdue: ran too long",
    zh: "逾時：執行太久",
};
const STARTS_WITH_REPORT: Text = Text {
    en: "Timing starts with the first report",
    zh: "第一次回報後開始計時",
};
const SILENT: Text = Text {
    en: "No notifications",
    zh: "不會通知",
};
const SILENT_SINCE: Text = Text {
    en: "Last {}, no notifications",
    zh: "上次 {}，不會通知",
};
const MUST_FINISH: Text = Text {
    en: "Started {}, must finish by {}",
    zh: "{} 開始，最晚 {} 完成",
};
const WAS_DUE_TO_FINISH: Text = Text {
    en: "Started {}, was due to finish by {}",
    zh: "{} 開始，應該在 {} 前完成",
};
const NEXT: Text = Text {
    en: "Last {}, next {}",
    zh: "上次 {}，下次 {}",
};
const WAS_DUE: Text = Text {
    en: "Last {}, was due {}",
    zh: "上次 {}，應該在 {} 回報",
};
const NO_NEXT: Text = Text {
    en: "Last {}, no next time",
    zh: "上次 {}，沒有下次的時間",
};

pub fn state_mark(tag: &str, text: &str, look: &str) -> String {
    format!(r#"<{tag} class="state{look}">{text}</{tag}>"#)
}

pub fn status_mark(tag: &str, status: Status, lang: Lang) -> String {
    let text = match status {
        Status::Paused => PAUSED,
        Status::New => NEW,
        Status::RanLong => RAN_LONG,
        Status::Running => RUNNING,
        Status::Failed => FAILED,
        Status::Late => LATE,
        Status::Normal => NORMAL,
    };
    let look = match status {
        _ if status.is_bad() => " error",
        Status::New | Status::Paused => " muted",
        _ => "",
    };
    state_mark(tag, text.get(lang), look)
}

pub fn check_state(subject: &Subject, status: Status, lang: Lang) -> String {
    format!(
        r#"<div class="meta">{}<div>{}</div></div>"#,
        status_mark("div", status, lang),
        times(subject, status, lang),
    )
}

pub fn times(subject: &Subject, status: Status, lang: Lang) -> String {
    let times = &subject.times;
    let moment = |at: Option<i64>| at.map(time_element).unwrap_or_default();
    let last = moment(times.last_at);
    let started = moment(times.started_at.or(times.open_since));
    let deadline = moment(times.deadline_at);
    match status {
        Status::Paused if times.last_at.is_none() => SILENT.get(lang).to_owned(),
        Status::Paused => fill(SILENT_SINCE, lang, &[&last]),
        Status::New => STARTS_WITH_REPORT.get(lang).to_owned(),
        Status::Running => fill(MUST_FINISH, lang, &[&started, &deadline]),
        Status::RanLong => fill(WAS_DUE_TO_FINISH, lang, &[&started, &deadline]),
        _ => match times.due_at {
            None => fill(NO_NEXT, lang, &[&last]),
            Some(due) if status == Status::Late => {
                fill(WAS_DUE, lang, &[&last, &time_element(due)])
            }
            Some(due) => fill(NEXT, lang, &[&last, &time_element(due)]),
        },
    }
}
