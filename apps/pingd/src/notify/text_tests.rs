use super::Message;
use super::text::{message, test_message};
use crate::checks::Event;
use crate::store::channels::{Channel, Service};
use crate::store::deliveries::Letter;
use crate::store::settings::Settings;
use crate::time::span;
use ui::Lang;

const AT: i64 = 1_800_000_000;
const BASE: &str = "https://pingd.example.com";

fn letter(event: Event, lang: Lang) -> Letter {
    Letter {
        id: 1,
        check_id: 42,
        event,
        at: AT,
        project: "Home NAS".to_string(),
        check: "每晚備份".to_string(),
        channel: Channel {
            id: 7,
            project_id: 3,
            name: "phone".to_string(),
            service: Service::Ntfy,
            target: "topic".to_string(),
            lang,
            problem: None,
        },
        settings: Settings {
            base_url: Some(BASE.to_string()),
            ..Settings::default()
        },
    }
}

#[test]
fn a_notification_names_the_check_and_its_status_in_the_language_of_the_channel() {
    let cases = [
        (
            Event::Late,
            "逾時：沒有準時回報",
            "Overdue: no report in time",
        ),
        (Event::RanLong, "逾時：執行太久", "Overdue: ran too long"),
        (Event::Failed, "失敗", "Failed"),
        (Event::Recovered, "恢復正常", "Back to normal"),
    ];
    for (event, chinese, english) in cases {
        for (lang, text) in [(Lang::ZhHant, chinese), (Lang::En, english)] {
            let expected = Message {
                title: "Home NAS / 每晚備份".to_string(),
                text: text.to_string(),
                link: Some(format!("{BASE}/checks/42")),
                good: event == Event::Recovered,
            };
            assert_eq!(message(&letter(event, lang), AT), expected);
        }
    }
}

#[test]
fn a_notification_has_no_link_without_the_external_address() {
    let mut letter = letter(Event::Failed, Lang::En);
    letter.settings.base_url = None;
    assert_eq!(message(&letter, AT).link, None);
}

#[test]
fn a_message_more_than_5_minutes_late_says_how_long_ago_it_happened() {
    let chinese = letter(Event::Failed, Lang::ZhHant);
    let english = letter(Event::Failed, Lang::En);
    assert_eq!(message(&chinese, AT + 300).text, "失敗");
    let ago = span::show(600, Lang::ZhHant);
    assert_eq!(
        message(&chinese, AT + 600).text,
        format!("失敗\n發生在 {ago} 前。")
    );
    let ago = span::show(600, Lang::En);
    assert_eq!(
        message(&english, AT + 600).text,
        format!("Failed\nThis happened {ago} ago.")
    );
    assert!(message(&english, AT + 301).text.contains('\n'));
}

#[test]
fn the_test_notification_is_in_the_language_asked_for() {
    let cases = [
        (
            Lang::ZhHant,
            "pingd 的測試通知",
            "收得到這則通知，就設定好了。",
        ),
        (
            Lang::En,
            "pingd test notification",
            "If you can read this, the channel works.",
        ),
    ];
    for (lang, title, text) in cases {
        let message = test_message(lang, None);
        assert_eq!(message.title, title);
        assert_eq!(message.text, text);
        assert_eq!(message.link, None);
        let linked = test_message(lang, Some(BASE));
        assert!(linked.link.is_none_or(|link| link.starts_with(BASE)));
    }
}
