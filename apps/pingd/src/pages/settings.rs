use super::{Field, autofocus, field, hidden, split, status_note};
use crate::html;
use crate::store::settings::{NtfyLogin, Settings};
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
const SIGN_IN: Text = Text {
    en: "Sign-in",
    zh: "登入方式",
};
const NO_SIGN_IN: Text = Text {
    en: "None",
    zh: "不登入",
};
const ACCESS_TOKEN: Text = Text {
    en: "Access token",
    zh: "Access token",
};
const BY_PASSWORD: Text = Text {
    en: "Username and password",
    zh: "帳號密碼",
};
const NO_SIGN_IN_HELP: Text = Text {
    en: "For servers where anyone can publish to a topic, such as an ntfy without accounts.",
    zh: "任何人都能發送到 topic 的 server 用這個，例如沒有設定帳號的 ntfy。",
};
const USERNAME: Text = Text {
    en: "Username",
    zh: "使用者名稱",
};
const PASSWORD: Text = Text {
    en: "Password",
    zh: "密碼",
};
const PLAIN_HTTP: Text = Text {
    en: "The address uses http://, so the sign-in is sent without encryption.",
    zh: "網址是 http://，登入資料會以未加密的方式傳送。",
};
const KEPT: Text = Text {
    en: "Saved; leave empty to keep it",
    zh: "已儲存；留空就不變",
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
pub const ENTER_TOKEN: Text = Text {
    en: "Enter the access token.",
    zh: "請輸入 access token。",
};
pub const ENTER_USERNAME: Text = Text {
    en: "Enter the username.",
    zh: "請輸入使用者名稱。",
};
pub const ENTER_PASSWORD: Text = Text {
    en: "Enter the password.",
    zh: "請輸入密碼。",
};
pub const BAD_USERNAME: Text = Text {
    en: "A username cannot have colons or control characters.",
    zh: "使用者名稱不能有冒號或控制字元。",
};
pub const BAD_PASSWORD: Text = Text {
    en: "A password cannot have control characters.",
    zh: "密碼不能有控制字元。",
};
pub const TOKEN_SERVER_CHANGED: Text = Text {
    en: "The server changed. Enter the access token again.",
    zh: "換了 server，請重新輸入 access token。",
};
pub const PASSWORD_SERVER_CHANGED: Text = Text {
    en: "The server changed. Enter the password again.",
    zh: "換了 server，請重新輸入密碼。",
};
pub const USERNAME_CHANGED: Text = Text {
    en: "The username changed. Enter the password again.",
    zh: "換了使用者名稱，請重新輸入密碼。",
};
const BASE_SAVED: Text = Text {
    en: "External address saved.",
    zh: "已儲存對外網址。",
};
const SAVED_NO_SIGN_IN: Text = Text {
    en: "ntfy settings saved, without signing in.",
    zh: "已儲存 ntfy 的設定，不登入。",
};
const SAVED_TOKEN: Text = Text {
    en: "ntfy settings saved, signing in with an access token.",
    zh: "已儲存 ntfy 的設定，用 access token 登入。",
};
const SAVED_PASSWORD: Text = Text {
    en: "ntfy settings saved, signing in with a username and password.",
    zh: "已儲存 ntfy 的設定，用使用者名稱和密碼登入。",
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    None,
    Token,
    Password,
}

impl SignIn {
    const ALL: [SignIn; 3] = [SignIn::None, SignIn::Token, SignIn::Password];

    pub fn of(login: &NtfyLogin) -> SignIn {
        match login {
            NtfyLogin::None => SignIn::None,
            NtfyLogin::Token(_) => SignIn::Token,
            NtfyLogin::Password { .. } => SignIn::Password,
        }
    }

    pub fn parse(value: &str) -> Option<SignIn> {
        SignIn::ALL.into_iter().find(|kind| kind.value() == value)
    }

    fn value(self) -> &'static str {
        match self {
            SignIn::None => "none",
            SignIn::Token => "token",
            SignIn::Password => "password",
        }
    }

    fn label(self) -> Text {
        match self {
            SignIn::None => NO_SIGN_IN,
            SignIn::Token => ACCESS_TOKEN,
            SignIn::Password => BY_PASSWORD,
        }
    }

    fn saved_text(self) -> Text {
        match self {
            SignIn::None => SAVED_NO_SIGN_IN,
            SignIn::Token => SAVED_TOKEN,
            SignIn::Password => SAVED_PASSWORD,
        }
    }
}

pub struct NtfyForm {
    pub url: String,
    pub sign_in: SignIn,
    pub user: String,
    pub keeps_secret: bool,
    pub is_switched: bool,
}

pub struct SettingsView {
    pub settings: Settings,
    pub notice: Option<Notice>,
    pub rejected: Option<SettingsRejected>,
    pub ntfy: NtfyForm,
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
            Notice::Ntfy => SignIn::of(&view.settings.ntfy_login).saved_text(),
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

struct Secret<'a> {
    label: &'a str,
    name: &'a str,
    is_saved: bool,
    error: Option<&'a str>,
}

fn secret_field(secret: &Secret, lang: Lang) -> String {
    let Secret {
        label,
        name,
        is_saved,
        error,
    } = secret;
    let placeholder = if *is_saved { KEPT.get(lang) } else { "" };
    let (alerted, invalid) = match error {
        Some(message) => (
            format!(r#"<p role="alert" id="{name}-error">{message}</p>"#),
            format!(r#" aria-invalid="true" aria-describedby="{name}-error""#),
        ),
        None => (String::new(), String::new()),
    };
    format!(
        r#"{alerted}<label>{label}<input type="password" name="{name}" autocomplete="new-password" placeholder="{placeholder}"{invalid}{}></label>"#,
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
    let form = &view.ntfy;
    let save = SAVE.get(lang);
    format!(
        r#"<p>{}</p><form method="post" action="/settings/ntfy"><button type="submit" name="do" value="save" class="visually-hidden" tabindex="-1" aria-hidden="true">{save}</button>{}{}{}{}{}<button type="submit" name="do" value="save">{save}</button></form>"#,
        NTFY_HELP.get(lang),
        hidden("login", form.sign_in.value()),
        url_field(
            SERVER.get(lang),
            &form.url,
            ("https://ntfy.sh", view.error_on(Section::Ntfy, "url", lang))
        ),
        sign_in_switch(form, lang),
        sign_in_fields(view, lang),
        plain_http_hint(form, lang),
    )
}

fn sign_in_switch(form: &NtfyForm, lang: Lang) -> String {
    let buttons: String = SignIn::ALL
        .into_iter()
        .map(|kind| {
            let is_pressed = kind == form.sign_in;
            format!(
                r#"<button type="submit" name="switch" value="{}" formnovalidate aria-pressed="{is_pressed}"{}>{}</button>"#,
                kind.value(),
                autofocus(is_pressed && form.is_switched),
                kind.label().get(lang)
            )
        })
        .collect();
    format!(
        r#"<fieldset class="group"><legend class="visually-hidden">{}</legend>{buttons}</fieldset>"#,
        SIGN_IN.get(lang)
    )
}

fn sign_in_fields(view: &SettingsView, lang: Lang) -> String {
    let form = &view.ntfy;
    match form.sign_in {
        SignIn::None => format!(
            r#"{}<p class="muted">{}</p>"#,
            hidden("user", &form.user),
            NO_SIGN_IN_HELP.get(lang)
        ),
        SignIn::Token => format!(
            "{}{}",
            hidden("user", &form.user),
            ntfy_secret(view, (ACCESS_TOKEN, "token"), lang)
        ),
        SignIn::Password => format!(
            "{}{}",
            username_field(view, lang),
            ntfy_secret(view, (PASSWORD, "password"), lang)
        ),
    }
}

fn username_field(view: &SettingsView, lang: Lang) -> String {
    let error = view.error_on(Section::Ntfy, "user", lang);
    field(&Field {
        label: USERNAME.get(lang),
        name: "user",
        value: &view.ntfy.user,
        help: "",
        extra: &format!(
            r#"required autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false"{}"#,
            autofocus(error.is_some())
        ),
        error,
    })
}

fn ntfy_secret(view: &SettingsView, (label, name): (Text, &str), lang: Lang) -> String {
    let secret = Secret {
        label: label.get(lang),
        name,
        is_saved: view.ntfy.keeps_secret,
        error: view.error_on(Section::Ntfy, name, lang),
    };
    secret_field(&secret, lang)
}

fn plain_http_hint(form: &NtfyForm, lang: Lang) -> String {
    let is_plain = form.url.trim().to_ascii_lowercase().starts_with("http://");
    if !is_plain || form.sign_in == SignIn::None {
        return String::new();
    }
    format!(r#"<p class="muted">{}</p>"#, PLAIN_HTTP.get(lang))
}

fn pushover_form(view: &SettingsView, lang: Lang) -> String {
    let secret = Secret {
        label: "API token",
        name: "token",
        is_saved: view.settings.pushover_token.is_some(),
        error: view.error_on(Section::Pushover, "token", lang),
    };
    format!(
        r#"<p>{}</p><form method="post" action="/settings/pushover">{}<button type="submit">{}</button></form>"#,
        PUSHOVER_HELP.get(lang),
        secret_field(&secret, lang),
        SAVE.get(lang)
    )
}
