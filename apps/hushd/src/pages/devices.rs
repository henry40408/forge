use super::logs::LogQuery;
use super::{alert, fill, status};
use crate::html;
use crate::profile::doh_url;
use crate::store::devices::{Device, MAX_PER_USER};
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

pub const MAX_NAME: usize = 40;
const MAX_NAME_INPUT: usize = 2 * MAX_NAME;

const DEVICES: Text = Text {
    en: "Devices",
    zh: "裝置",
};
const INTRO: Text = Text {
    en: "Register a device to see its logs separately and block ads away from home. The device must support DoH, for example iPhone, iPad, Mac and Windows 11.",
    zh: "登記後，可以分開看每個裝置的紀錄，在外面也能擋廣告。裝置要支援 DoH，例如 iPhone、iPad、Mac 和 Windows 11。",
};
const NAME_LABEL: Text = Text {
    en: "Device name",
    zh: "裝置名稱",
};
const NAME_PLACEHOLDER: Text = Text {
    en: "Living room iPad",
    zh: "客廳的 iPad",
};
const REGISTER: Text = Text {
    en: "Register device",
    zh: "登記裝置",
};
const YOUR_DEVICES: Text = Text {
    en: "Your devices",
    zh: "我的裝置",
};
const NO_DEVICES: Text = Text {
    en: "No registered devices yet.",
    zh: "還沒有登記裝置。",
};
const LAST_QUERY: Text = Text {
    en: "Last query: {}",
    zh: "最近查詢：{}",
};
const NO_QUERIES: Text = Text {
    en: "No queries yet",
    zh: "還沒有收到查詢",
};
const DELETED: Text = Text {
    en: r#""{}" deleted."#,
    zh: "已刪除「{}」。",
};
const NAME_TAKEN: Text = Text {
    en: "You already have a device with this name.",
    zh: "這個名稱已經用過了。",
};
const NAME_REQUIRED: Text = Text {
    en: "Enter a name.",
    zh: "請輸入名稱。",
};
const NAME_TOO_LONG: Text = Text {
    en: "A device name can have at most 40 characters.",
    zh: "裝置名稱最多 40 個字元。",
};
const NEEDS_HTTPS: Text = Text {
    en: "Registering a device needs HTTPS. Open hushd with an https:// address and try again.",
    zh: "登記裝置需要 HTTPS。請用 https:// 開頭的網址開啟 hushd，再試一次。",
};
const TOO_MANY: Text = Text {
    en: "You can have at most {} devices. Delete one to register another.",
    zh: "裝置最多 {} 個。要登記新的，請先刪除一個。",
};
const REGISTERED: Text = Text {
    en: "Device registered. Now set it up, so its queries appear in the logs.",
    zh: "已登記。接著設定裝置，它的查詢才會出現在查詢紀錄。",
};
const RENAME: Text = Text {
    en: "Rename device",
    zh: "更改名稱",
};
const RENAME_EFFECT: Text = Text {
    en: "Earlier logs show the new name too. A profile that is already installed keeps the old name and still works; download and install it again to update the name.",
    zh: "以前的紀錄也會改用新名稱。已安裝的描述檔仍顯示舊名稱，不影響使用；重新下載安裝就會更新。",
};
const RENAMED: Text = Text {
    en: r#"Renamed to "{}"."#,
    zh: "名稱已改為「{}」。",
};
const LOGS: Text = Text {
    en: "Logs",
    zh: "查詢紀錄",
};
const ALL_DEVICES: Text = Text {
    en: "All devices",
    zh: "所有裝置",
};
const APPLE: Text = Text {
    en: "iPhone, iPad and Mac",
    zh: "iPhone、iPad 和 Mac",
};
const APPLE_STEPS: Text = Text {
    en: "Open this page on that device, download the profile, then install it in Settings.",
    zh: "用那個裝置開啟這一頁，下載描述檔，再到「設定」安裝。",
};
const DOWNLOAD: Text = Text {
    en: "Download .mobileconfig",
    zh: "下載 .mobileconfig",
};
const NOT_SIGNED: Text = Text {
    en: r#"The device shows "Not Signed" during installation. This is expected."#,
    zh: "安裝時會顯示「尚未簽署」，這是正常的。",
};
const OTHER_DEVICES: Text = Text {
    en: "Other devices",
    zh: "其他裝置",
};
const PASTE_URL: Text = Text {
    en: "Paste this URL into the DoH (secure DNS) setting of the device or browser.",
    zh: "把這個網址貼到裝置或瀏覽器的 DoH（安全 DNS）設定。",
};
const DOH_URL: Text = Text {
    en: "DoH URL",
    zh: "DoH 網址",
};
const KEEP_PRIVATE: Text = Text {
    en: "Anyone with this URL can send queries as this device. Keep it private.",
    zh: "知道這個網址的人，就能用這個裝置的身分查詢。不要公開它。",
};
const DELETE_DEVICE: Text = Text {
    en: "Delete device",
    zh: "刪除裝置",
};
const DELETE_WARNING: Text = Text {
    en: "The DoH URL stops working at once. A device that still has the profile cannot go online, so remove the profile first.",
    zh: "刪除後，DoH 網址立即失效。還裝著描述檔的裝置會無法上網，請先移除描述檔。",
};
const CONFIRM_DELETE: Text = Text {
    en: r#"Delete "<strong>{}</strong>"? Its logs are deleted too."#,
    zh: "刪除「<strong>{}</strong>」？它的紀錄會一起刪除。",
};
const BACK: Text = Text {
    en: "Back",
    zh: "返回",
};

#[derive(Clone, Copy)]
pub enum DeviceError {
    NameRequired,
    NameTooLong,
    NameTaken,
    NeedsHttps,
    TooMany,
}

impl DeviceError {
    fn text(self, lang: Lang) -> String {
        let text = match self {
            DeviceError::NameRequired => NAME_REQUIRED,
            DeviceError::NameTooLong => NAME_TOO_LONG,
            DeviceError::NameTaken => NAME_TAKEN,
            DeviceError::NeedsHttps => NEEDS_HTTPS,
            DeviceError::TooMany => {
                return fill(TOO_MANY, lang, &[&MAX_PER_USER.to_string()]);
            }
        };
        text.get(lang).to_owned()
    }
}

pub struct Listed {
    pub device: Device,
    pub last_query: Option<i64>,
}

pub struct DevicesView {
    pub devices: Vec<Listed>,
    pub deleted: Option<String>,
    pub rejected: Option<(DeviceError, String)>,
}

pub fn devices_page(viewer: Viewer, view: &DevicesView) -> Html<String> {
    let lang = viewer.lang;
    let title = DEVICES.get(lang);
    let deleted = view
        .deleted
        .as_deref()
        .map(|name| status(&fill(DELETED, lang, &[&escape(name)])))
        .unwrap_or_default();
    let body = format!(
        "<h1>{title}</h1>{deleted}<p>{}</p>{}<h2>{}</h2>{}",
        INTRO.get(lang),
        register_form(view, lang),
        YOUR_DEVICES.get(lang),
        device_list(&view.devices, lang),
    );
    html::page(title, "/devices", viewer, &body)
}

fn register_form(view: &DevicesView, lang: Lang) -> String {
    let (error, name) = view
        .rejected
        .as_ref()
        .map(|(error, name)| (alert(&error.text(lang)), escape(name)))
        .unwrap_or_default();
    format!(
        r#"{error}<form method="post" action="/devices"><label>{}<input type="text" name="name" required maxlength="{MAX_NAME_INPUT}" value="{name}" placeholder="{}"></label><button type="submit">{}</button></form>"#,
        NAME_LABEL.get(lang),
        NAME_PLACEHOLDER.get(lang),
        REGISTER.get(lang),
    )
}

fn device_list(devices: &[Listed], lang: Lang) -> String {
    if devices.is_empty() {
        return format!(r#"<p class="meta">{}</p>"#, NO_DEVICES.get(lang));
    }
    let rows: String = devices
        .iter()
        .map(|listed| device_row(listed, lang))
        .collect();
    format!(r#"<ul class="list cells">{rows}</ul>"#)
}

fn device_row(listed: &Listed, lang: Lang) -> String {
    let last = match listed.last_query {
        Some(at) => fill(LAST_QUERY, lang, &[&time_element(at)]),
        None => NO_QUERIES.get(lang).to_owned(),
    };
    format!(
        r#"<li><div><a href="/devices/{}">{}</a></div><div class="meta">{last}</div></li>"#,
        listed.device.id,
        escape(&listed.device.name),
    )
}

#[derive(Clone, Copy)]
pub enum DeviceNotice {
    Registered,
    Renamed,
}

pub struct DeviceView {
    pub device: Device,
    pub notice: Option<DeviceNotice>,
    pub rejected: Option<(DeviceError, String)>,
}

pub fn device_page(viewer: Viewer, view: &DeviceView) -> Html<String> {
    let lang = viewer.lang;
    let device = &view.device;
    let notice = match view.notice {
        Some(DeviceNotice::Registered) => status(REGISTERED.get(lang)),
        Some(DeviceNotice::Renamed) => status(&fill(RENAMED, lang, &[&escape(&device.name)])),
        None => String::new(),
    };
    let body = format!(
        r#"<h1>{}</h1>{notice}<p class="meta"><a href="{}">{}</a> · <a href="/devices">{}</a></p>{}{}{}{}"#,
        escape(&device.name),
        escape(&LogQuery::search(&device.name).url()),
        LOGS.get(lang),
        ALL_DEVICES.get(lang),
        apple_setup(device.id, lang),
        other_setup(device, lang),
        rename_section(view, lang),
        delete_section(device.id, lang),
    );
    html::page(&device.name, "/devices", viewer, &body)
}

fn apple_setup(id: i64, lang: Lang) -> String {
    format!(
        r#"<h2>{}</h2><p>{}</p><p><a href="/devices/{id}/profile">{}</a></p><p class="meta">{}</p>"#,
        APPLE.get(lang),
        APPLE_STEPS.get(lang),
        DOWNLOAD.get(lang),
        NOT_SIGNED.get(lang),
    )
}

fn other_setup(device: &Device, lang: Lang) -> String {
    format!(
        r#"<h2>{}</h2><p>{}</p><form><label>{}<input type="text" readonly value="{}"></label></form><p class="meta">{}</p>"#,
        OTHER_DEVICES.get(lang),
        PASTE_URL.get(lang),
        DOH_URL.get(lang),
        escape(&doh_url(device)),
        KEEP_PRIVATE.get(lang),
    )
}

fn rename_section(view: &DeviceView, lang: Lang) -> String {
    let (error, name, focus) = match &view.rejected {
        Some((error, typed)) => (alert(&error.text(lang)), typed, " autofocus"),
        None => (String::new(), &view.device.name, ""),
    };
    format!(
        r#"<h2>{rename}</h2>{error}<form method="post" action="/devices/{}/rename"><label>{}<input type="text" name="name" required maxlength="{MAX_NAME_INPUT}" value="{}"{focus}></label><p class="meta">{}</p><button type="submit">{rename}</button></form>"#,
        view.device.id,
        NAME_LABEL.get(lang),
        escape(name),
        RENAME_EFFECT.get(lang),
        rename = RENAME.get(lang),
    )
}

fn delete_section(id: i64, lang: Lang) -> String {
    format!(
        r#"<h2>{delete}</h2><p>{}</p><form method="get" action="/devices/{id}/delete"><button type="submit">{delete}</button></form>"#,
        DELETE_WARNING.get(lang),
        delete = DELETE_DEVICE.get(lang),
    )
}

pub fn delete_page(viewer: Viewer, device: &Device) -> Html<String> {
    let lang = viewer.lang;
    let title = DELETE_DEVICE.get(lang);
    let body = format!(
        r#"<h1>{title}</h1><p>{}</p><form method="post" action="/devices/{id}/delete"><button type="submit">{title}</button></form><p><a href="/devices/{id}">{}</a></p>"#,
        fill(CONFIRM_DELETE, lang, &[&escape(&device.name)]),
        BACK.get(lang),
        id = device.id,
    );
    html::page(title, "/devices", viewer, &body)
}
