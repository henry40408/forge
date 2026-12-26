use crate::pages::{CONFIRM_NEW_PASSWORD, NEW_PASSWORD, error_paragraph, labeled_input};
use crate::sessions::DeviceSession;
use crate::{PageShell, Viewer};
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

pub(crate) const ACCOUNT_PATH: &str = "/account";
const TITLE: Text = Text {
    en: "Account",
    zh: "帳號",
};
const UNKNOWN_DEVICE: Text = Text {
    en: "Unknown browser",
    zh: "未知瀏覽器",
};
const CURRENT_PASSWORD: Text = Text {
    en: "Current password",
    zh: "目前的密碼",
};
const CHANGE_PASSWORD: Text = Text {
    en: "Change password",
    zh: "更改密碼",
};
const PASSWORD_HELP: Text = Text {
    en: "At least 8 characters. It cannot contain your username or be a common password.",
    zh: "至少 8 個字元，不能包含使用者名稱，也不能是常見密碼。",
};
const CHANGING_SIGNS_OUT: Text = Text {
    en: "Changing it signs out all other browsers.",
    zh: "更改後，其他瀏覽器會全部登出。",
};
const SIGNED_IN_DEVICES: Text = Text {
    en: "Signed-in browsers",
    zh: "登入中的瀏覽器",
};
const THIS_DEVICE: Text = Text {
    en: "This browser",
    zh: "這個瀏覽器",
};
const SIGN_OUT: Text = Text {
    en: "Sign out",
    zh: "登出",
};
const NO_OTHER_DEVICES: Text = Text {
    en: "No other browsers are signed in.",
    zh: "沒有其他登入中的瀏覽器。",
};
const SIGN_OUT_OTHERS: Text = Text {
    en: "Sign out all other browsers",
    zh: "登出其他所有瀏覽器",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Done {
    Password,
    Device,
    Others,
}

impl Done {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "password" => Some(Self::Password),
            "device" => Some(Self::Device),
            "others" => Some(Self::Others),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Device => "device",
            Self::Others => "others",
        }
    }

    fn message(self) -> Text {
        match self {
            Self::Password => Text {
                en: "Password changed. All other browsers are signed out.",
                zh: "密碼已更改，其他瀏覽器都已登出。",
            },
            Self::Device => Text {
                en: "1 browser signed out.",
                zh: "已登出 1 個瀏覽器。",
            },
            Self::Others => Text {
                en: "All other browsers are signed out.",
                zh: "其他瀏覽器都已登出。",
            },
        }
    }
}

pub(crate) struct AccountView<'a> {
    pub shell: PageShell,
    pub viewer: Viewer,
    pub alert: Option<&'a str>,
    pub status: Option<Done>,
    pub devices: &'a [DeviceSession],
}

pub(crate) fn account_page(view: &AccountView) -> Html<String> {
    let lang = view.viewer.lang;
    let title = TITLE.get(lang);
    let body = format!(
        "<h1>{title}</h1>{status}{password}{devices}",
        status = status_paragraph(view.status, lang),
        password = password_section(view.alert, lang),
        devices = devices_section(view.devices, lang),
    );
    (view.shell)(title, ACCOUNT_PATH, view.viewer, &body)
}

fn status_paragraph(status: Option<Done>, lang: Lang) -> String {
    match status {
        Some(done) => format!(r#"<p role="status">{}</p>"#, done.message().get(lang)),
        None => String::new(),
    }
}

fn password_section(alert: Option<&str>, lang: Lang) -> String {
    let fields = [
        labeled_input(
            CURRENT_PASSWORD.get(lang),
            r#"type="password" name="current_password" autocomplete="current-password" required"#,
        ),
        labeled_input(
            NEW_PASSWORD.get(lang),
            r#"type="password" name="new_password" autocomplete="new-password" required minlength="8" aria-describedby="password-help""#,
        ),
        format!(
            r#"<p class="meta" id="password-help">{}</p>"#,
            PASSWORD_HELP.get(lang)
        ),
        labeled_input(
            CONFIRM_NEW_PASSWORD.get(lang),
            r#"type="password" name="new_password_confirmation" autocomplete="new-password" required minlength="8""#,
        ),
        format!(
            r#"<p class="meta">{}</p>"#,
            CHANGING_SIGNS_OUT.get(lang)
        ),
    ]
    .concat();
    format!(
        r#"<section class="split"><h2>{change}</h2><div>{alert}<form method="post" action="/account/password">{fields}<button type="submit">{change}</button></form></div></section>"#,
        change = CHANGE_PASSWORD.get(lang),
        alert = error_paragraph(alert),
    )
}

fn devices_section(devices: &[DeviceSession], lang: Lang) -> String {
    let rows: String = devices
        .iter()
        .map(|device| device_row(device, lang))
        .collect();
    format!(
        r#"<section class="split"><h2>{heading}</h2><div><ul class="list">{rows}</ul>{others}</div></section>"#,
        heading = SIGNED_IN_DEVICES.get(lang),
        others = others_control(devices, lang),
    )
}

fn device_row(device: &DeviceSession, lang: Lang) -> String {
    let label = device_label(&device.device, lang);
    format!(
        r#"<li><strong>{label}</strong>{current}<div class="meta">{signed_in}</div><div><form method="post" action="{action}"><button type="submit">{sign_out}<span class="visually-hidden">{hidden}</span></button></form></div></li>"#,
        current = current_marker(device, lang),
        signed_in = signed_in_line(device, lang),
        action = escape(&logout_action(device)),
        sign_out = SIGN_OUT.get(lang),
        hidden = hidden_name(&label, lang),
    )
}

fn current_marker(device: &DeviceSession, lang: Lang) -> String {
    if !device.current {
        return String::new();
    }
    format!(r#"<span class="meta">{}</span>"#, THIS_DEVICE.get(lang))
}

fn signed_in_line(device: &DeviceSession, lang: Lang) -> String {
    let created = time_element(device.created_at);
    let last_seen = time_element(device.last_seen_at);
    match lang {
        Lang::En => format!("Signed in {created}, last used {last_seen}"),
        Lang::ZhHant => format!("登入於 {created}，最近使用 {last_seen}"),
    }
}

fn hidden_name(label: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!(": {label}"),
        Lang::ZhHant => format!("：{label}"),
    }
}

fn device_label(device: &str, lang: Lang) -> String {
    if device.is_empty() {
        return UNKNOWN_DEVICE.get(lang).to_owned();
    }
    escape(device)
}

fn logout_action(device: &DeviceSession) -> String {
    if device.current {
        return "/logout".to_owned();
    }
    format!("/account/sessions/{}/logout", device.public_id)
}

fn others_control(devices: &[DeviceSession], lang: Lang) -> String {
    if devices.iter().all(|device| device.current) {
        return format!(r#"<p class="meta">{}</p>"#, NO_OTHER_DEVICES.get(lang));
    }
    format!(
        r#"<form method="post" action="/account/sessions/logout-others"><button type="submit">{}</button></form>"#,
        SIGN_OUT_OTHERS.get(lang)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::DeviceSession;
    use axum::response::Html;
    use ui::Lang;

    const NOW: i64 = 1_766_200_000;
    const ERROR_TEXTS: [&str; 7] = [
        "目前的密碼錯誤",
        "兩次輸入的新密碼不一致",
        "密碼至少需要 8 個字元",
        "密碼不能包含使用者名稱",
        "這個密碼太常見，請換一個",
        "嘗試次數過多，請在 5 秒後再試",
        "嘗試次數過多，請在 2 分鐘後再試",
    ];
    const ALLOWED_CLASSES: [&str; 4] = ["split", "list", "meta", "visually-hidden"];

    fn test_shell(title: &str, current: &str, viewer: Viewer, body: &str) -> Html<String> {
        let links = [("/account", "帳號")];
        let header = ui::header(&ui::Header {
            lang: viewer.lang,
            app: "test-app",
            links: &links,
            current,
            logout: crate::logout_form(viewer.can_log_out, viewer.lang),
        });
        ui::page(&ui::Page {
            lang: viewer.lang,
            title,
            header: &header,
            body,
            footer: "",
        })
    }

    fn device(public_id: &str, label: &str, created_at: i64, last_seen_at: i64) -> DeviceSession {
        DeviceSession {
            public_id: public_id.to_owned(),
            device: label.to_owned(),
            created_at,
            last_seen_at,
            current: false,
        }
    }

    fn mockup_devices() -> Vec<DeviceSession> {
        vec![
            DeviceSession {
                current: true,
                ..device("a1", "Firefox · macOS", NOW - 172_800, NOW - 3_600)
            },
            device("b2", "Safari · iOS", NOW - 432_000, NOW - 7_200),
            device("c3", "Chrome · Windows", NOW - 1_728_000, NOW - 345_600),
            device("d4", "", NOW - 2_000_000, NOW - 500_000),
        ]
    }

    fn lone_device() -> Vec<DeviceSession> {
        vec![DeviceSession {
            current: true,
            ..device("a1", "Firefox · macOS", NOW - 172_800, NOW - 3_600)
        }]
    }

    fn view(devices: &[DeviceSession]) -> AccountView<'_> {
        AccountView {
            shell: test_shell,
            viewer: Viewer {
                can_log_out: true,
                is_admin: false,
                lang: Lang::ZhHant,
            },
            alert: None,
            status: None,
            devices,
        }
    }

    fn rendered(view: &AccountView) -> String {
        let html = account_page(view).0;
        ui::assert_contract(&html);
        html
    }

    fn input_tag<'a>(html: &'a str, name: &str) -> &'a str {
        let marker = format!(r#"name="{name}""#);
        let name_at = html.find(&marker).expect("input is missing");
        let start = html[..name_at].rfind("<input ").unwrap();
        let end = name_at + html[name_at..].find('>').unwrap();
        &html[start..=end]
    }

    fn device_list(html: &str) -> &str {
        let start = html.find(r#"<ul class="list">"#).expect("no device list");
        let end = start + html[start..].find("</ul>").expect("device list is open");
        &html[start..end]
    }

    fn rows(html: &str) -> Vec<&str> {
        device_list(html)
            .split("<li>")
            .skip(1)
            .map(|row| row.split("</li>").next().unwrap())
            .collect()
    }

    fn expected_row(device: &DeviceSession) -> String {
        let label = if device.device.is_empty() {
            "未知瀏覽器".to_owned()
        } else {
            ui::escape(&device.device)
        };
        let marker = if device.current {
            r#"<span class="meta">這個瀏覽器</span>"#
        } else {
            ""
        };
        let action = if device.current {
            "/logout".to_owned()
        } else {
            format!("/account/sessions/{}/logout", device.public_id)
        };
        let created = ui::time_element(device.created_at);
        let seen = ui::time_element(device.last_seen_at);
        format!(
            r#"<li><strong>{label}</strong>{marker}<div class="meta">登入於 {created}，最近使用 {seen}</div><div><form method="post" action="{action}"><button type="submit">登出<span class="visually-hidden">：{label}</span></button></form></div></li>"#
        )
    }

    fn hidden_names(html: &str) -> Vec<&str> {
        let marker = r#"<span class="visually-hidden">"#;
        html.split(marker)
            .skip(1)
            .map(|rest| rest.split("</span>").next().unwrap())
            .collect()
    }

    fn classes_used(html: &str) -> Vec<&str> {
        html.split(r#"class=""#)
            .skip(1)
            .flat_map(|rest| rest.split('"').next().unwrap().split_whitespace())
            .collect()
    }

    #[test]
    fn the_shell_receives_the_account_title_the_account_path_and_a_logout_form() {
        let html = rendered(&view(&lone_device()));
        assert!(html.contains("<title>帳號</title>"));
        assert!(html.contains("<h1>帳號</h1>"));
        assert!(html.contains(r#"<a href="/account" aria-current="page">帳號</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
        assert!(html.contains(crate::logout_form(true, Lang::ZhHant)));
    }

    #[test]
    fn the_page_has_a_password_section_and_a_devices_section() {
        let html = rendered(&view(&mockup_devices()));
        assert_eq!(html.matches(r#"<section class="split">"#).count(), 2);
        let password = html.find("<h2>更改密碼</h2>").unwrap();
        let devices = html.find("<h2>登入中的瀏覽器</h2>").unwrap();
        assert!(password < devices);
    }

    #[test]
    fn the_password_form_posts_three_labelled_fields_to_the_password_route() {
        let html = rendered(&view(&lone_device()));
        assert!(html.contains(r#"<form method="post" action="/account/password">"#));
        for (name, label) in [
            ("current_password", "目前的密碼"),
            ("new_password", "新密碼"),
            ("new_password_confirmation", "確認新密碼"),
        ] {
            let input = input_tag(&html, name);
            assert!(input.contains(r#"type="password""#), "{name}");
            assert!(input.contains("required"), "{name}");
            let labelled = format!("<label>{label}<input ");
            assert!(html.contains(&labelled), "{label}");
        }
        assert!(html.contains(r#"<button type="submit">更改密碼</button>"#));
        assert!(html.contains("更改後，其他瀏覽器會全部登出。"));
    }

    #[test]
    fn password_fields_carry_the_autocomplete_and_length_hints() {
        let html = rendered(&view(&lone_device()));
        let current = input_tag(&html, "current_password");
        assert!(current.contains(r#"autocomplete="current-password""#));
        assert!(!current.contains("minlength"));
        for name in ["new_password", "new_password_confirmation"] {
            let input = input_tag(&html, name);
            assert!(input.contains(r#"autocomplete="new-password""#), "{name}");
            assert!(input.contains(r#"minlength="8""#), "{name}");
            assert!(!input.contains("maxlength"), "{name}");
        }
    }

    #[test]
    fn no_input_is_ever_filled() {
        let devices = mockup_devices();
        let with_everything = AccountView {
            alert: Some("目前的密碼錯誤"),
            status: Some(Done::Password),
            ..view(&devices)
        };
        let html = rendered(&with_everything);
        assert!(!html.contains("value="));
    }

    #[test]
    fn the_help_text_is_linked_to_the_new_password_field_once() {
        let html = rendered(&view(&lone_device()));
        let help = r#"<p class="meta" id="password-help">至少 8 個字元，不能包含使用者名稱，也不能是常見密碼。</p>"#;
        assert!(html.contains(help));
        assert_eq!(html.matches(r#"id="password-help""#).count(), 1);
        let new_password = input_tag(&html, "new_password");
        assert!(new_password.contains(r#"aria-describedby="password-help""#));
        assert_eq!(html.matches("aria-describedby").count(), 1);
    }

    #[test]
    fn no_alert_is_shown_without_an_error() {
        let html = rendered(&view(&lone_device()));
        assert!(!html.contains("role=\"alert\""));
    }

    #[test]
    fn every_error_text_is_one_alert_above_the_password_form() {
        let devices = lone_device();
        for text in ERROR_TEXTS {
            let html = rendered(&AccountView {
                alert: Some(text),
                ..view(&devices)
            });
            let alert = format!(r#"<p role="alert">{text}</p>"#);
            assert_eq!(html.matches("role=\"alert\"").count(), 1, "{text}");
            let alert_at = html.find(&alert).expect(text);
            let form_at = html.find(r#"<form method="post" action="/account/password">"#);
            assert!(alert_at < form_at.unwrap(), "{text}");
        }
    }

    #[test]
    fn an_alert_is_escaped() {
        let devices = lone_device();
        let html = rendered(&AccountView {
            alert: Some("<b>bad</b>"),
            ..view(&devices)
        });
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
        assert!(!html.contains("<b>bad"));
    }

    #[test]
    fn no_status_line_is_shown_without_a_status() {
        let html = rendered(&view(&lone_device()));
        assert!(!html.contains("role=\"status\""));
    }

    #[test]
    fn each_status_is_one_fixed_line_under_the_heading() {
        let devices = lone_device();
        let cases = [
            (Done::Password, "密碼已更改，其他瀏覽器都已登出。"),
            (Done::Device, "已登出 1 個瀏覽器。"),
            (Done::Others, "其他瀏覽器都已登出。"),
        ];
        for (done, text) in cases {
            let html = rendered(&AccountView {
                status: Some(done),
                ..view(&devices)
            });
            let status = format!(r#"<p role="status">{text}</p>"#);
            assert_eq!(html.matches("role=\"status\"").count(), 1, "{text}");
            let heading_at = html.find("<h1>帳號</h1>").unwrap();
            let status_at = html.find(&status).expect(text);
            let section_at = html.find("<section").unwrap();
            assert!(heading_at < status_at && status_at < section_at, "{text}");
        }
    }

    #[test]
    fn every_device_renders_as_the_designed_row() {
        let devices = mockup_devices();
        let html = rendered(&view(&devices));
        assert_eq!(rows(&html).len(), devices.len());
        for device in &devices {
            let row = expected_row(device);
            assert!(html.contains(&row), "{row}");
        }
    }

    #[test]
    fn rows_keep_the_order_they_were_given() {
        let devices = mockup_devices();
        let html = rendered(&view(&devices));
        let found = rows(&html);
        for (row, device) in found.iter().zip(&devices) {
            let label = if device.device.is_empty() {
                "未知瀏覽器"
            } else {
                device.device.as_str()
            };
            assert!(
                row.starts_with(&format!("<strong>{label}</strong>")),
                "{row}"
            );
        }
    }

    #[test]
    fn only_the_current_row_is_marked_and_posts_to_logout() {
        let html = rendered(&view(&mockup_devices()));
        assert_eq!(html.matches("這個瀏覽器").count(), 1);
        let found = rows(&html);
        assert!(found[0].contains(r#"<span class="meta">這個瀏覽器</span>"#));
        assert!(found[0].contains(r#"action="/logout""#));
        for row in &found[1..] {
            assert!(!row.contains("這個瀏覽器"));
            assert!(!row.contains(r#"action="/logout""#));
        }
    }

    #[test]
    fn other_rows_post_to_their_own_public_id() {
        let html = rendered(&view(&mockup_devices()));
        let found = rows(&html);
        for (row, public_id) in found[1..].iter().zip(["b2", "c3", "d4"]) {
            let action =
                format!(r#"<form method="post" action="/account/sessions/{public_id}/logout">"#);
            assert!(row.contains(&action), "{public_id}");
        }
        assert!(!html.contains("/account/sessions/a1/logout"));
    }

    #[test]
    fn each_logout_button_has_its_own_hidden_name() {
        let html = rendered(&view(&mockup_devices()));
        let names = hidden_names(&html);
        assert_eq!(
            names,
            vec![
                "：Firefox · macOS",
                "：Safari · iOS",
                "：Chrome · Windows",
                "：未知瀏覽器",
            ]
        );
    }

    #[test]
    fn an_empty_label_is_shown_as_an_unknown_device() {
        let devices = vec![
            DeviceSession {
                current: true,
                ..device("a1", "", NOW - 100, NOW - 50)
            },
            device("b2", "", NOW - 100, NOW - 50),
        ];
        let html = rendered(&view(&devices));
        assert_eq!(html.matches("<strong>未知瀏覽器</strong>").count(), 2);
        assert!(!html.contains("<strong></strong>"));
    }

    #[test]
    fn a_label_is_escaped_in_the_row_and_in_the_hidden_name() {
        let hostile = r#"<script>alert("x")</script> & 'y'"#;
        let devices = vec![
            DeviceSession {
                current: true,
                ..device("a1", "Chrome · macOS", NOW - 100, NOW - 50)
            },
            device("b2", hostile, NOW - 100, NOW - 50),
        ];
        let html = rendered(&view(&devices));
        let escaped = "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;y&#39;";
        assert_eq!(html.matches(escaped).count(), 2);
        assert!(!html.contains("<script>alert"));
    }

    #[test]
    fn a_lone_current_device_shows_the_notice_after_the_list_and_no_other_button() {
        let html = rendered(&view(&lone_device()));
        let notice_at = html.find("沒有其他登入中的瀏覽器。").unwrap();
        assert!(notice_at > html.find("</ul>").unwrap());
        assert!(!html.contains("登出其他所有瀏覽器"));
        assert!(!html.contains("logout-others"));
    }

    #[test]
    fn other_devices_bring_the_logout_others_button_after_the_list_and_no_notice() {
        let html = rendered(&view(&mockup_devices()));
        let form = r#"<form method="post" action="/account/sessions/logout-others"><button type="submit">登出其他所有瀏覽器</button></form>"#;
        let form_at = html.find(form).expect("logout-others form is missing");
        assert!(form_at > html.find("</ul>").unwrap());
        assert_eq!(html.matches("logout-others").count(), 1);
        assert!(!html.contains("沒有其他登入中的瀏覽器。"));
    }

    #[test]
    fn the_page_uses_only_the_classes_the_design_names() {
        let devices = mockup_devices();
        let with_everything = AccountView {
            alert: Some("目前的密碼錯誤"),
            status: Some(Done::Device),
            ..view(&devices)
        };
        for html in [rendered(&with_everything), rendered(&view(&lone_device()))] {
            for class in classes_used(&html) {
                assert!(ALLOWED_CLASSES.contains(&class), "{class}");
            }
        }
    }
}
