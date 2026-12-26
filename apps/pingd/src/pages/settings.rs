use super::{Field, autofocus, field, split, status_note};
use crate::html;
use crate::store::settings::Settings;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const TITLE: Text = Text {
    en: "Notifications",
    zh: "通知服務",
};
const INTRO: Text = Text {
    en: "Shared by all projects. Users then add channels to their own projects.",
    zh: "所有專案共用。使用者再到自己的專案新增通知管道。",
};
const EXTERNAL: Text = Text {
    en: "External address",
    zh: "對外網址",
};
const EXTERNAL_HELP: Text = Text {
    en: "Used for links in notifications and for report addresses.",
    zh: "用在通知裡的連結和檢查的回報網址。",
};
const NTFY_HELP: Text = Text {
    en: "Notifications go to this ntfy server. It can be on your home network.",
    zh: "通知送到這個 ntfy server。可以是家裡網路的位址。",
};
const SERVER: Text = Text {
    en: "Server address",
    zh: "Server 網址",
};
const ACCESS_TOKEN: Text = Text {
    en: "Access token (optional)",
    zh: "Access token（選填）",
};
const KEPT: Text = Text {
    en: "Saved; leave empty to keep it",
    zh: "已儲存；留空就不變",
};
const FORGET: Text = Text {
    en: "Remove the saved access token",
    zh: "移除已儲存的 access token",
};
const PUSHOVER_HELP: Text = Text {
    en: "Create an application at pushover.net, then paste its API token here.",
    zh: "先在 pushover.net 建立一個 application，再把它的 API token 貼到這裡。",
};
const SAVE: Text = Text {
    en: "Save",
    zh: "儲存",
};
pub const BAD_BASE_URL: Text = Text {
    en: "Cannot read this address. For example https://pingd.example.com, without a path.",
    zh: "看不懂這個網址。例如 https://pingd.example.com，後面不加路徑。",
};
pub const BAD_NTFY_URL: Text = Text {
    en: "Cannot read this address. For example https://ntfy.sh, without a path.",
    zh: "看不懂這個網址。例如 https://ntfy.sh，後面不加路徑。",
};
pub const TOKEN_REQUIRED: Text = Text {
    en: "Enter the API token.",
    zh: "請輸入 API token。",
};
pub const BAD_TOKEN: Text = Text {
    en: "A token can only have letters, digits and symbols, at most 200 characters.",
    zh: "token 只能用英文字母、數字和符號，最多 200 個字元。",
};
const BASE_SAVED: Text = Text {
    en: "External address saved.",
    zh: "已儲存對外網址。",
};
const NTFY_SAVED: Text = Text {
    en: "ntfy settings saved.",
    zh: "已儲存 ntfy 的設定。",
};
const NTFY_TOKEN_REMOVED: Text = Text {
    en: "ntfy settings saved, and the old access token removed.",
    zh: "已儲存 ntfy 的設定，並移除原本的 access token。",
};
const PUSHOVER_SAVED: Text = Text {
    en: "Pushover settings saved.",
    zh: "已儲存 Pushover 的設定。",
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Address,
    Ntfy,
    Pushover,
}

#[derive(Clone, Copy)]
pub enum Notice {
    Address,
    Ntfy,
    NtfyTokenRemoved,
    Pushover,
}

pub struct Invalid {
    pub field: &'static str,
    pub error: Text,
}

pub struct SettingsRejected {
    pub section: Section,
    pub invalid: Invalid,
    pub typed_url: String,
    pub forget: bool,
}

pub struct SettingsView {
    pub settings: Settings,
    pub notice: Option<Notice>,
    pub rejected: Option<SettingsRejected>,
}

impl SettingsView {
    fn rejected_in(&self, section: Section) -> Option<&SettingsRejected> {
        self.rejected
            .as_ref()
            .filter(|rejected| rejected.section == section)
    }

    fn error_on(&self, section: Section, field: &str, lang: Lang) -> Option<&'static str> {
        self.rejected_in(section)
            .filter(|rejected| rejected.invalid.field == field)
            .map(|rejected| rejected.invalid.error.get(lang))
    }

    fn url_in<'a>(&'a self, section: Section, saved: &'a Option<String>) -> &'a str {
        self.rejected_in(section)
            .map(|rejected| rejected.typed_url.as_str())
            .or(saved.as_deref())
            .unwrap_or_default()
    }
}

pub fn settings_page(viewer: Viewer, view: &SettingsView) -> Html<String> {
    let lang = viewer.lang;
    let title = TITLE.get(lang);
    let notice = view.notice.map(|notice| {
        let text = match notice {
            Notice::Address => BASE_SAVED,
            Notice::Ntfy => NTFY_SAVED,
            Notice::NtfyTokenRemoved => NTFY_TOKEN_REMOVED,
            Notice::Pushover => PUSHOVER_SAVED,
        };
        text.get(lang)
    });
    let body = format!(
        "<h1>{title}</h1>{}<p>{}</p>{}{}{}",
        status_note(notice),
        INTRO.get(lang),
        split(EXTERNAL.get(lang), &address_form(view, lang)),
        split("ntfy", &ntfy_form(view, lang)),
        split("Pushover", &pushover_form(view, lang)),
    );
    html::page(title, "/settings", viewer, &body)
}

fn url_field(label: &str, value: &str, (example, error): (&str, Option<&str>)) -> String {
    field(&Field {
        label,
        name: "url",
        value,
        help: "",
        extra: &format!(
            r#"required placeholder="{}" autocapitalize="off" autocorrect="off" spellcheck="false"{}"#,
            escape(example),
            autofocus(error.is_some())
        ),
        error,
    })
}

fn secret_field(label: &str, is_saved: bool, error: Option<&str>, lang: Lang) -> String {
    let placeholder = if is_saved { KEPT.get(lang) } else { "" };
    let (alerted, invalid) = match error {
        Some(message) => (
            format!(r#"<p role="alert" id="token-error">{message}</p>"#),
            r#" aria-invalid="true" aria-describedby="token-error""#,
        ),
        None => (String::new(), ""),
    };
    format!(
        r#"{alerted}<label>{label}<input type="password" name="token" autocomplete="new-password" placeholder="{placeholder}"{invalid}{}></label>"#,
        autofocus(error.is_some())
    )
}

fn address_form(view: &SettingsView, lang: Lang) -> String {
    let url = view.url_in(Section::Address, &view.settings.base_url);
    format!(
        r#"<p>{}</p><form method="post" action="/settings/address">{}<button type="submit">{}</button></form>"#,
        EXTERNAL_HELP.get(lang),
        url_field(
            EXTERNAL.get(lang),
            url,
            (
                "https://pingd.example.com",
                view.error_on(Section::Address, "url", lang)
            )
        ),
        SAVE.get(lang)
    )
}

fn ntfy_form(view: &SettingsView, lang: Lang) -> String {
    let url = view.url_in(Section::Ntfy, &view.settings.ntfy_url);
    let has_token = view.settings.ntfy_token.is_some();
    let rejected = view.rejected_in(Section::Ntfy);
    let forget = if has_token {
        let checked = if rejected.is_some_and(|rejected| rejected.forget) {
            " checked"
        } else {
            ""
        };
        format!(
            r#"<ul class="picks"><li><input type="checkbox" name="forget" id="forget" value="1"{checked}><label for="forget">{}</label></li></ul>"#,
            FORGET.get(lang)
        )
    } else {
        String::new()
    };
    format!(
        r#"<p>{}</p><form method="post" action="/settings/ntfy">{}{}{forget}<button type="submit">{}</button></form>"#,
        NTFY_HELP.get(lang),
        url_field(
            SERVER.get(lang),
            url,
            ("https://ntfy.sh", view.error_on(Section::Ntfy, "url", lang))
        ),
        secret_field(
            ACCESS_TOKEN.get(lang),
            has_token,
            view.error_on(Section::Ntfy, "token", lang),
            lang
        ),
        SAVE.get(lang)
    )
}

fn pushover_form(view: &SettingsView, lang: Lang) -> String {
    format!(
        r#"<p>{}</p><form method="post" action="/settings/pushover">{}<button type="submit">{}</button></form>"#,
        PUSHOVER_HELP.get(lang),
        secret_field(
            "API token",
            view.settings.pushover_token.is_some(),
            view.error_on(Section::Pushover, "token", lang),
            lang
        ),
        SAVE.get(lang)
    )
}
