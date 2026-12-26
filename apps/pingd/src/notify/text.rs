use super::Message;
use crate::checks::Event;
use crate::store::deliveries::Letter;
use crate::time::span;
use ui::{Lang, Text};

const LATE_AFTER: i64 = 5 * span::MINUTE;

const LATE: Text = Text {
    en: "Overdue: no report in time",
    zh: "逾時：沒有準時回報",
};
const RAN_LONG: Text = Text {
    en: "Overdue: ran too long",
    zh: "逾時：執行太久",
};
const FAILED: Text = Text {
    en: "Failed",
    zh: "失敗",
};
const RECOVERED: Text = Text {
    en: "Back to normal",
    zh: "恢復正常",
};
const TEST_TITLE: Text = Text {
    en: "pingd test notification",
    zh: "pingd 的測試通知",
};
const TEST_TEXT: Text = Text {
    en: "If you can read this, the channel works.",
    zh: "收得到這則通知，就設定好了。",
};

pub fn message(letter: &Letter, now: i64) -> Message {
    let base_url = letter.settings.base_url.as_deref();
    Message {
        title: format!("{} / {}", letter.project, letter.check),
        text: body(letter, now),
        link: base_url.map(|base| format!("{base}/checks/{}", letter.check_id)),
        good: letter.event == Event::Recovered,
    }
}

pub fn test_message(lang: Lang, base_url: Option<&str>) -> Message {
    Message {
        title: TEST_TITLE.get(lang).to_owned(),
        text: TEST_TEXT.get(lang).to_owned(),
        link: base_url.map(str::to_owned),
        good: true,
    }
}

fn body(letter: &Letter, now: i64) -> String {
    let lang = letter.channel.lang;
    let status = status(letter.event).get(lang);
    let age = now - letter.at;
    if age <= LATE_AFTER {
        return status.to_owned();
    }
    format!("{status}\n{}", happened(age, lang))
}

fn status(event: Event) -> Text {
    match event {
        Event::Late => LATE,
        Event::RanLong => RAN_LONG,
        Event::Failed => FAILED,
        Event::Recovered => RECOVERED,
    }
}

fn happened(age: i64, lang: Lang) -> String {
    let age = span::show(age, lang);
    match lang {
        Lang::En => format!("This happened {age} ago."),
        Lang::ZhHant => format!("發生在 {age} 前。"),
    }
}
