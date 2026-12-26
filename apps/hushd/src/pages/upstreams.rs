use super::{alert, fill, named, status};
use crate::dns::upstream::address::{Address, Kind};
use crate::dns::upstream::{Health, LATENCY_SAMPLES};
use crate::html;
use crate::store::upstreams::MAX_UPSTREAMS;
use auth::Viewer;
use axum::response::Html;
use std::time::Duration;
use ui::{Lang, Text, escape};

const TITLE: Text = Text {
    en: "Upstream",
    zh: "上游 DNS",
};
const INTRO: Text = Text {
    en: "Upstream DNS servers look up the domains that are not blocked. If one does not respond, the next one is used.",
    zh: "沒有被攔截的網域，由上游 DNS 查詢。前面的沒有回應時，改用下一個。",
};
const LATENCY_NOTE: Text = Text {
    en: "Latency is the median of the last {} replies. Upstreams not used yet show none.",
    zh: "延遲是最近 {} 次回覆的中位數；還沒有用到的上游不顯示。",
};
const LATENCY: Text = Text {
    en: "Latency {} ms",
    zh: "延遲 {} 毫秒",
};
const LATENCY_UNDER_ONE: Text = Text {
    en: "Latency under 1 ms",
    zh: "延遲不到 1 毫秒",
};
const PRIORITY: Text = Text {
    en: "Priority {}",
    zh: "第 {} 順位",
};
const PLAIN: Text = Text {
    en: "Plain DNS",
    zh: "一般 DNS",
};
const UP: Text = Text {
    en: "OK",
    zh: "正常",
};
const DOWN: Text = Text {
    en: r#"<span class="error">No reply</span>"#,
    zh: r#"<span class="error">沒有回應</span>"#,
};
const UNCHECKED: Text = Text {
    en: "Not checked yet",
    zh: "還沒有檢查",
};
const MOVE_UP: Text = Text {
    en: "Move up",
    zh: "上移",
};
const MOVE_DOWN: Text = Text {
    en: "Move down",
    zh: "下移",
};
const DELETE: Text = Text {
    en: "Delete",
    zh: "刪除",
};
const MIXED: Text = Text {
    en: "Queries are not encrypted when plain DNS is used. To use only encrypted servers, delete the plain DNS ones.",
    zh: "輪到一般 DNS 時，查詢內容不加密。只想用加密的上游時，請刪除一般 DNS。",
};
const NONE: Text = Text {
    en: "No upstream DNS servers, so domains that are not blocked cannot be looked up.",
    zh: "沒有上游 DNS，沒有被攔截的網域都查不到。",
};
const INVALID: Text = Text {
    en: r#""{}" is not a valid address. Enter a DoH URL, a DoT host name, or the IP address of a plain DNS server."#,
    zh: "看不懂「{}」。輸入 DoH 網址、DoT 主機名稱，或一般 DNS 的 IP。",
};
const ALREADY_ADDED: Text = Text {
    en: "This upstream is already in the list.",
    zh: "已經有這個上游。",
};
const TOO_MANY: Text = Text {
    en: "You can have at most {} upstreams. Delete one to add another.",
    zh: "上游最多 {} 個。要新增，請先刪除一個。",
};
const ADD_HEADING: Text = Text {
    en: "Add upstream",
    zh: "新增上游",
};
const ADDRESS: Text = Text {
    en: "Address",
    zh: "位址",
};
const ADDRESS_HELP: Text = Text {
    en: "The type is detected: <code>https://</code> is DoH, a host name or <code>tls://</code> is DoT, an IP address is plain DNS.",
    zh: "自動判斷種類：<code>https://</code> 開頭是 DoH，主機名稱或 <code>tls://</code> 開頭是 DoT，IP 是一般 DNS。",
};
const ADD: Text = Text {
    en: "Add",
    zh: "新增",
};
const ADDED: Text = Text {
    en: "{} added as {}.",
    zh: "已新增 {}，種類是 {}。",
};
const MOVED: Text = Text {
    en: "{} now has priority {}.",
    zh: "{} 改為第 {} 順位。",
};
const DELETED: Text = Text {
    en: "Upstream deleted.",
    zh: "已刪除。",
};

pub enum Notice {
    Added(Address),
    Moved { address: Address, priority: usize },
    Deleted,
}

#[derive(Clone, Copy)]
pub enum AddFailure {
    Invalid,
    AlreadyAdded,
    TooMany,
}

impl AddFailure {
    fn text(self, typed: &str, lang: Lang) -> String {
        match self {
            AddFailure::Invalid => fill(INVALID, lang, &[&escape(typed)]),
            AddFailure::AlreadyAdded => ALREADY_ADDED.get(lang).to_owned(),
            AddFailure::TooMany => fill(TOO_MANY, lang, &[&MAX_UPSTREAMS.to_string()]),
        }
    }
}

pub struct Upstream {
    pub id: i64,
    pub address: Address,
    pub health: Health,
    pub latency: Option<Duration>,
}

pub struct UpstreamsView {
    pub upstreams: Vec<Upstream>,
    pub notice: Option<Notice>,
    pub rejected: Option<(AddFailure, String)>,
}

pub fn upstreams_page(viewer: Viewer, view: &UpstreamsView) -> Html<String> {
    let lang = viewer.lang;
    let title = TITLE.get(lang);
    let notice = view
        .notice
        .as_ref()
        .map(|notice| status(&notice_text(notice, lang)))
        .unwrap_or_default();
    let body = format!(
        r#"<h1>{title}</h1>{notice}<p>{}</p><p class="meta">{}</p>{}<ul class="list cells">{}</ul><h2>{}</h2>{}"#,
        INTRO.get(lang),
        fill(LATENCY_NOTE, lang, &[&LATENCY_SAMPLES.to_string()]),
        warning(&view.upstreams, lang),
        rows(&view.upstreams, lang),
        ADD_HEADING.get(lang),
        add_form(view, lang),
    );
    html::page(title, "/upstreams", viewer, &body)
}

fn notice_text(notice: &Notice, lang: Lang) -> String {
    match notice {
        Notice::Added(address) => fill(
            ADDED,
            lang,
            &[
                &escape(&address.to_string()),
                kind_text(address.kind(), lang),
            ],
        ),
        Notice::Moved { address, priority } => fill(
            MOVED,
            lang,
            &[&escape(&address.to_string()), &priority.to_string()],
        ),
        Notice::Deleted => DELETED.get(lang).to_owned(),
    }
}

fn kind_text(kind: Kind, lang: Lang) -> &'static str {
    match kind {
        Kind::Doh => "DoH",
        Kind::Dot => "DoT",
        Kind::Plain => PLAIN.get(lang),
    }
}

fn warning(upstreams: &[Upstream], lang: Lang) -> String {
    if upstreams.is_empty() {
        return alert(NONE.get(lang));
    }
    let plain = |upstream: &Upstream| upstream.address.kind() == Kind::Plain;
    if upstreams.iter().any(plain) && !upstreams.iter().all(plain) {
        return alert(MIXED.get(lang));
    }
    String::new()
}

fn rows(upstreams: &[Upstream], lang: Lang) -> String {
    upstreams
        .iter()
        .enumerate()
        .map(|(index, upstream)| row(upstream, index, upstreams.len(), lang))
        .collect()
}

fn row(upstream: &Upstream, index: usize, count: usize, lang: Lang) -> String {
    let address = upstream.address.to_string();
    let health = match upstream.health {
        Health::Unchecked => UNCHECKED,
        Health::Up => UP,
        Health::Down => DOWN,
    };
    let hidden_address = named(lang, &address);
    format!(
        r#"<li><div>{}</div><div class="meta">{} · {} · {}{}</div><form method="post" action="/upstreams/{id}/move"><div class="group">{}{}<button type="submit" formaction="/upstreams/{id}/delete">{}{hidden_address}</button></div></form></li>"#,
        escape(&address),
        fill(PRIORITY, lang, &[&(index + 1).to_string()]),
        kind_text(upstream.address.kind(), lang),
        health.get(lang),
        latency_part(upstream, lang),
        move_button(
            "up",
            &format!("{}{hidden_address}", MOVE_UP.get(lang)),
            index == 0
        ),
        move_button(
            "down",
            &format!("{}{hidden_address}", MOVE_DOWN.get(lang)),
            index + 1 == count
        ),
        DELETE.get(lang),
        id = upstream.id,
    )
}

fn latency_part(upstream: &Upstream, lang: Lang) -> String {
    match (upstream.health, upstream.latency) {
        (Health::Up, Some(took)) => format!(" · {}", latency_text(took, lang)),
        _ => String::new(),
    }
}

fn latency_text(took: Duration, lang: Lang) -> String {
    if took < Duration::from_millis(1) {
        return LATENCY_UNDER_ONE.get(lang).to_owned();
    }
    let rounded = (took + Duration::from_micros(500)).as_millis();
    fill(LATENCY, lang, &[&rounded.to_string()])
}

fn move_button(direction: &str, label: &str, disabled: bool) -> String {
    let disabled = if disabled { " disabled" } else { "" };
    format!(
        r#"<button type="submit" name="direction" value="{direction}"{disabled}>{label}</button>"#
    )
}

fn add_form(view: &UpstreamsView, lang: Lang) -> String {
    let (error, typed) = view
        .rejected
        .as_ref()
        .map(|(failure, typed)| (alert(&failure.text(typed, lang)), escape(typed)))
        .unwrap_or_default();
    format!(
        r#"{error}<form method="post" action="/upstreams"><label>{}<input type="text" name="address" required value="{typed}" placeholder="https://1.1.1.1/dns-query" autocapitalize="off" autocorrect="off" spellcheck="false" aria-describedby="addr-help"></label><p class="meta" id="addr-help">{}</p><button type="submit">{}</button></form>"#,
        ADDRESS.get(lang),
        ADDRESS_HELP.get(lang),
        ADD.get(lang),
    )
}
