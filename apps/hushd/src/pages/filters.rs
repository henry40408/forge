use super::{RuleNotice, alert, fill, grouped, hidden, named, status};
use crate::dns::name::{Name, NameError};
use crate::html;
use crate::lists::common::{COMMON, CommonList};
use crate::lists::fetch::FetchError;
use crate::lists::parse::{Action, ParseError};
use crate::lists::refresh::{AddError, MAX_LISTS};
use crate::store::domains::MAX_DOMAINS;
use crate::store::lists::List;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

const FILTERS: Text = Text {
    en: "Filters",
    zh: "過濾規則",
};
const INTRO: Text = Text {
    en: "These rules apply to all devices. Changes work at once.",
    zh: "這裡的規則套用到所有裝置，變更後立即生效。",
};
const BLOCKLISTS: Text = Text {
    en: "Blocklists",
    zh: "攔截清單",
};
const UPDATED_DAILY: Text = Text {
    en: "Updated every day.",
    zh: "每天自動更新。",
};
const DOMAIN_COUNT: Text = Text {
    en: "Domains: {}",
    zh: "{} 個網域",
};
const SKIPPED: Text = Text {
    en: ", unsupported rules skipped: {}",
    zh: "，略過 {} 條看不懂的規則",
};
const UPDATED_AT: Text = Text {
    en: "Updated {}",
    zh: "{}更新",
};
const UPDATE_FAILED: Text = Text {
    en: r#"<span class="error">Update failed</span>, using the list from {}"#,
    zh: r#"<span class="error">更新失敗</span>，沿用 {}的清單"#,
};
const UPDATE_NOW: Text = Text {
    en: "Update now",
    zh: "立即更新",
};
const DELETE: Text = Text {
    en: "Delete",
    zh: "刪除",
};
const NO_LISTS: Text = Text {
    en: "No blocklists yet. Only the domains you block yourself are blocked.",
    zh: "還沒有攔截清單，目前只會攔截自己封鎖的網域。",
};
const COMMON_LISTS: Text = Text {
    en: "Common blocklists",
    zh: "常見的清單",
};
const COMMON_NOTE: Text = Text {
    en: "Other people maintain these lists. hushd adds none by itself. One is usually enough; with more lists, more sites are blocked by mistake.",
    zh: "由其他人維護，hushd 不預先加入任何一份。通常選一份就夠；選越多，越可能誤擋。",
};
const ABOUT_DOMAINS: Text = Text {
    en: "About {} domains",
    zh: "約 {} 萬個網域",
};
const ADD: Text = Text {
    en: "Add",
    zh: "加入",
};
const ADD_BY_URL: Text = Text {
    en: "Add by URL",
    zh: "用網址加入",
};
const NAME_LABEL: Text = Text {
    en: "Name",
    zh: "名稱",
};
const URL_LABEL: Text = Text {
    en: "URL",
    zh: "網址",
};
const URL_HELP: Text = Text {
    en: "Supports hosts, plain domain, wildcard and AdBlock formats.",
    zh: "支援 hosts、純網域、萬用字元和 AdBlock 格式。",
};
const ADD_LIST: Text = Text {
    en: "Add list",
    zh: "加入清單",
};
const OWN_DOMAINS: Text = Text {
    en: "Your domains",
    zh: "自己的網域",
};
const DOMAIN_LABEL: Text = Text {
    en: "Domain",
    zh: "網域",
};
const DOMAIN_HELP: Text = Text {
    en: "Includes subdomains. Your domains go before blocklists; allowed goes before blocked.",
    zh: "包含子網域。優先於攔截清單；放行優先於封鎖。",
};
const BLOCK: Text = Text {
    en: "Block",
    zh: "封鎖",
};
const ALLOW: Text = Text {
    en: "Allow",
    zh: "放行",
};
const BLOCKED: Text = Text {
    en: "Blocked",
    zh: "封鎖",
};
const ALLOWED: Text = Text {
    en: "Allowed",
    zh: "放行",
};
const NO_DOMAINS: Text = Text {
    en: "No domains of your own yet.",
    zh: "還沒有自己的網域。",
};
const LIST_ADDED: Text = Text {
    en: r#""{}" added. It works on all devices at once."#,
    zh: "已加入「{}」，所有裝置立即生效。",
};
const LIST_UPDATED: Text = Text {
    en: r#""{}" updated."#,
    zh: "「{}」已更新。",
};
const LIST_REMOVED: Text = Text {
    en: r#""{}" deleted."#,
    zh: "已刪除「{}」。",
};
const COULD_NOT_ADD: Text = Text {
    en: r#"Could not add "{}": {}."#,
    zh: "無法加入「{}」：{}。",
};
const COULD_NOT_UPDATE: Text = Text {
    en: r#"Could not update "{}": {}. The old list stays in use."#,
    zh: "無法更新「{}」：{}。目前沿用舊的清單。",
};
const ALREADY_ADDED: Text = Text {
    en: "You already added this list.",
    zh: "已經加入過這份清單。",
};
const BUSY: Text = Text {
    en: "Another list is being updated. Try again later.",
    zh: "另一份清單正在更新，請稍後再試。",
};
const TOO_MANY_LISTS: Text = Text {
    en: "You can have at most {} blocklists. Delete one to add another.",
    zh: "攔截清單最多 {} 份。要加入，請先刪除一份。",
};
const TOO_MANY_DOMAINS: Text = Text {
    en: "You can have at most {} domains. Delete one to add another.",
    zh: "自己的網域最多 {} 個。要新增，請先刪除一個。",
};
const NAME_REQUIRED: Text = Text {
    en: "Enter a name.",
    zh: "請輸入名稱。",
};
const INVALID_URL: Text = Text {
    en: "Invalid URL. Enter an http or https URL.",
    zh: "網址無效，請輸入 http 或 https 網址。",
};
const INVALID_DOMAIN: Text = Text {
    en: "Invalid domain. Example: ads.example.com.",
    zh: "網域格式不對，例如 ads.example.com。",
};
const PUNYCODE_DOMAIN: Text = Text {
    en: "Enter the domain in its xn-- form.",
    zh: "網域要用 xn-- 開頭的形式。",
};

pub enum Notice {
    Added(String),
    Updated(String),
    Removed(String),
    Rule(RuleNotice),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Lists,
    CommonLists,
    AddList,
    Domain,
}

#[derive(Default)]
pub struct Typed {
    pub name: String,
    pub url: String,
    pub domain: String,
}

pub struct Rejection {
    pub spot: Spot,
    pub message: String,
    pub typed: Typed,
}

pub struct FiltersView {
    pub lists: Vec<List>,
    pub own: Vec<(Name, Action)>,
    pub notice: Option<Notice>,
    pub rejection: Option<Rejection>,
}

impl FiltersView {
    fn alert_at(&self, spot: Spot) -> String {
        self.rejection
            .as_ref()
            .filter(|rejection| rejection.spot == spot)
            .map(|rejection| alert(&rejection.message))
            .unwrap_or_default()
    }

    fn focus_after(&self, wrong: impl Fn(&Rejection) -> bool) -> &'static str {
        match &self.rejection {
            Some(rejection) if wrong(rejection) => " autofocus",
            _ => "",
        }
    }

    fn typed(&self, field: fn(&Typed) -> &String) -> String {
        self.rejection
            .as_ref()
            .map(|rejection| escape(field(&rejection.typed)))
            .unwrap_or_default()
    }
}

pub fn too_many_domains(lang: Lang) -> String {
    fill(TOO_MANY_DOMAINS, lang, &[&grouped(MAX_DOMAINS)])
}

pub fn domain_error(error: NameError, lang: Lang) -> String {
    let text = match error {
        NameError::NotAscii => PUNYCODE_DOMAIN,
        _ => INVALID_DOMAIN,
    };
    text.get(lang).to_owned()
}

pub fn name_required(lang: Lang) -> String {
    NAME_REQUIRED.get(lang).to_owned()
}

pub fn invalid_url(lang: Lang) -> String {
    INVALID_URL.get(lang).to_owned()
}

pub fn add_error(error: &AddError, name: &str, lang: Lang) -> String {
    list_error(COULD_NOT_ADD, error, name, lang)
}

pub fn update_error(error: &AddError, name: &str, lang: Lang) -> String {
    list_error(COULD_NOT_UPDATE, error, name, lang)
}

fn list_error(failure: Text, error: &AddError, name: &str, lang: Lang) -> String {
    match error {
        AddError::Busy => BUSY.get(lang).to_owned(),
        AddError::AlreadyAdded => ALREADY_ADDED.get(lang).to_owned(),
        AddError::TooManyLists => fill(TOO_MANY_LISTS, lang, &[&MAX_LISTS.to_string()]),
        AddError::Fetch(cause) => {
            fill(failure, lang, &[&escape(name), &fetch_reason(*cause, lang)])
        }
        AddError::Database => String::new(),
    }
}

fn fetch_reason(error: FetchError, lang: Lang) -> String {
    let text = match error {
        FetchError::Timeout => Text {
            en: "Connection timed out",
            zh: "連線逾時",
        },
        FetchError::Connect => Text {
            en: "Could not connect",
            zh: "無法連線",
        },
        FetchError::HostNotFound => Text {
            en: "Host not found",
            zh: "找不到主機",
        },
        FetchError::Redirects => Text {
            en: "Too many redirects",
            zh: "重新導向次數過多",
        },
        FetchError::Tls => Text {
            en: "TLS error",
            zh: "TLS 錯誤",
        },
        FetchError::Status(code) => return status_reason(code, lang),
        FetchError::TooLarge => Text {
            en: "The content is too large",
            zh: "內容超過大小上限",
        },
        FetchError::Content(ParseError::NoRules) => Text {
            en: "no usable rules in it",
            zh: "裡面沒有可用的規則",
        },
        FetchError::Content(ParseError::TooManyRules) => Text {
            en: "more than 1,000,000 rules",
            zh: "規則超過 100 萬條",
        },
        FetchError::TooManyRulesTogether => Text {
            en: "more than 3,000,000 rules in all lists together",
            zh: "所有清單合計超過 300 萬條規則",
        },
    };
    text.get(lang).to_owned()
}

fn status_reason(code: u16, lang: Lang) -> String {
    match lang {
        Lang::En => format!("The server answered HTTP {code}"),
        Lang::ZhHant => format!("伺服器回應 HTTP {code}"),
    }
}

pub fn filters_page(viewer: Viewer, view: &FiltersView) -> Html<String> {
    let lang = viewer.lang;
    let title = FILTERS.get(lang);
    let notice = view
        .notice
        .as_ref()
        .map(|notice| status(&notice_text(notice, lang)))
        .unwrap_or_default();
    let body = format!(
        r#"<h1>{title}</h1>{notice}{}<p>{}</p><h2>{}</h2><p class="meta">{}</p>{}{}{}{}<h2>{}</h2>{}{}{}"#,
        view.alert_at(Spot::CommonLists),
        INTRO.get(lang),
        BLOCKLISTS.get(lang),
        UPDATED_DAILY.get(lang),
        view.alert_at(Spot::Lists),
        subscribed(&view.lists, lang),
        common_section(view, lang),
        add_by_url(view, lang),
        OWN_DOMAINS.get(lang),
        view.alert_at(Spot::Domain),
        domain_form(view, lang),
        own_list(&view.own, lang),
    );
    html::page(title, "/filters", viewer, &body)
}

fn notice_text(notice: &Notice, lang: Lang) -> String {
    match notice {
        Notice::Added(name) => fill(LIST_ADDED, lang, &[&escape(name)]),
        Notice::Updated(name) => fill(LIST_UPDATED, lang, &[&escape(name)]),
        Notice::Removed(name) => fill(LIST_REMOVED, lang, &[&escape(name)]),
        Notice::Rule(rule) => rule.text(lang),
    }
}

fn subscribed(lists: &[List], lang: Lang) -> String {
    if lists.is_empty() {
        return format!("<p>{}</p>", NO_LISTS.get(lang));
    }
    let rows: String = lists.iter().map(|list| list_row(list, lang)).collect();
    format!(r#"<ul class="list cells">{rows}</ul>"#)
}

fn list_row(list: &List, lang: Lang) -> String {
    let fetched = time_element(list.fetched_at);
    let state = if list.failed {
        UPDATE_FAILED
    } else {
        UPDATED_AT
    };
    let skipped = if list.skipped > 0 {
        fill(SKIPPED, lang, &[&grouped(list.skipped)])
    } else {
        String::new()
    };
    let hidden_name = named(lang, &list.name);
    format!(
        r#"<li><div>{}<div class="meta">{}</div></div><div class="meta">{}{skipped}<div>{}</div></div><form method="post" action="/lists/{id}/update"><div class="group"><button type="submit">{}{hidden_name}</button><button type="submit" formaction="/lists/{id}/delete">{}{hidden_name}</button></div></form></li>"#,
        escape(&list.name),
        escape(&list.url),
        fill(DOMAIN_COUNT, lang, &[&grouped(list.rules)]),
        fill(state, lang, &[&fetched]),
        UPDATE_NOW.get(lang),
        DELETE.get(lang),
        id = list.id,
    )
}

fn common_section(view: &FiltersView, lang: Lang) -> String {
    let rows: String = COMMON
        .iter()
        .filter(|common| view.lists.iter().all(|list| list.url != common.url))
        .map(|common| common_row(common, lang))
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    format!(
        r#"<h3>{}</h3><p>{}</p><ul class="list cells">{rows}</ul>"#,
        COMMON_LISTS.get(lang),
        COMMON_NOTE.get(lang),
    )
}

fn common_row(common: &CommonList, lang: Lang) -> String {
    format!(
        r#"<li><div>{}<div class="meta">{}</div></div><div class="meta">{}</div><form method="post" action="/lists">{}<div class="group"><button type="submit">{}{}</button></div></form></li>"#,
        escape(common.name),
        common.about.get(lang),
        fill(ABOUT_DOMAINS, lang, &[&about_count(common.domains, lang)]),
        hidden("common", common.url),
        ADD.get(lang),
        named(lang, common.name),
    )
}

fn about_count(domains: u32, lang: Lang) -> String {
    let ten_thousands = i64::from((domains + 5_000) / 10_000);
    match lang {
        Lang::En => grouped(ten_thousands * 10_000),
        Lang::ZhHant => ten_thousands.to_string(),
    }
}

fn add_by_url(view: &FiltersView, lang: Lang) -> String {
    let name_focus = view.focus_after(|rejection| {
        rejection.spot == Spot::AddList && rejection.typed.name.is_empty()
    });
    let url_focus = view.focus_after(|rejection| {
        rejection.spot == Spot::AddList && !rejection.typed.name.is_empty()
    });
    format!(
        r#"<h3>{}</h3>{}<form method="post" action="/lists"><label>{}<input type="text" name="name" required value="{}"{name_focus}></label><label>{}<input type="url" name="url" required value="{}" placeholder="https://example.com/list.txt" aria-describedby="list-help"{url_focus}></label><p class="meta" id="list-help">{}</p><button type="submit">{}</button></form>"#,
        ADD_BY_URL.get(lang),
        view.alert_at(Spot::AddList),
        NAME_LABEL.get(lang),
        view.typed(|typed| &typed.name),
        URL_LABEL.get(lang),
        view.typed(|typed| &typed.url),
        URL_HELP.get(lang),
        ADD_LIST.get(lang),
    )
}

fn domain_form(view: &FiltersView, lang: Lang) -> String {
    let focus = view.focus_after(|rejection| rejection.spot == Spot::Domain);
    format!(
        r#"<form method="post" action="/rules">{}<label>{}<input type="text" name="domain" required value="{}" placeholder="ads.example.com" autocapitalize="off" autocorrect="off" spellcheck="false" aria-describedby="domain-help"{focus}></label><p class="meta" id="domain-help">{}</p><div class="group"><button type="submit" name="kind" value="block">{}</button><button type="submit" name="kind" value="allow">{}</button></div></form>"#,
        hidden("back", "/filters"),
        DOMAIN_LABEL.get(lang),
        view.typed(|typed| &typed.domain),
        DOMAIN_HELP.get(lang),
        BLOCK.get(lang),
        ALLOW.get(lang),
    )
}

fn own_list(own: &[(Name, Action)], lang: Lang) -> String {
    if own.is_empty() {
        return format!(r#"<p class="meta">{}</p>"#, NO_DOMAINS.get(lang));
    }
    let rows: String = own
        .iter()
        .map(|(name, action)| own_row(&name.to_string(), *action, lang))
        .collect();
    format!(r#"<ul class="list cells">{rows}</ul>"#)
}

fn own_row(domain: &str, action: Action, lang: Lang) -> String {
    let state = match action {
        Action::Allow => ALLOWED,
        Action::Block => BLOCKED,
    };
    format!(
        r#"<li><div>{}</div><div class="meta">{}</div><form method="post" action="/rules">{}{}<div class="group"><button type="submit" name="kind" value="delete">{}{}</button></div></form></li>"#,
        escape(domain),
        state.get(lang),
        hidden("domain", domain),
        hidden("back", "/filters"),
        DELETE.get(lang),
        named(lang, domain),
    )
}
