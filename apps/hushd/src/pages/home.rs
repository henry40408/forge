use super::logs::LogQuery;
use super::{LIST_SEPARATOR, alert, fill, grouped, status};
use crate::html;
use crate::store::logs::Overview;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const HOME: Text = Text {
    en: "Home",
    zh: "總覽",
};
const NO_UPSTREAM: Text = Text {
    en: r#"No upstream DNS servers, so domains that are not blocked cannot be looked up. Add one in <a href="/upstreams">Upstream</a>."#,
    zh: r#"沒有上游 DNS，沒有被攔截的網域都查不到。到<a href="/upstreams">上游 DNS</a> 新增。"#,
};
const ALL_DOWN: Text = Text {
    en: r#"No upstream DNS server responds, so domains that are not blocked cannot be looked up. Check <a href="/upstreams">Upstream</a>."#,
    zh: r#"上游 DNS 沒有回應，沒有被攔截的網域都查不到。到<a href="/upstreams">上游 DNS</a> 檢查。"#,
};
const SOME_DOWN: Text = Text {
    en: r#"Upstream "{}" does not respond. The others are used for now. Check <a href="/upstreams">Upstream</a>."#,
    zh: r#"上游 DNS「{}」沒有回應，目前改用其他上游。到<a href="/upstreams">上游 DNS</a> 檢查。"#,
};
const LIST_FAILED: Text = Text {
    en: r#"Could not update "{}". The old list stays in use. See <a href="/filters">Filters</a>."#,
    zh: r#"「{}」更新失敗，目前沿用舊的清單。到<a href="/filters">過濾規則</a>查看。"#,
};
const NO_LISTS: Text = Text {
    en: "No blocklists yet, so ads are not blocked.",
    zh: "還沒有攔截清單，目前不會擋廣告。",
};
const CHOOSE_LIST: Text = Text {
    en: r#" Choose one in <a href="/filters">Filters</a>."#,
    zh: r#"到<a href="/filters">過濾規則</a>選一份。"#,
};
const ASK_ADMIN: Text = Text {
    en: " Ask an admin to add one.",
    zh: "請 admin 加入。",
};
const NO_QUERIES_ADMIN: Text = Text {
    en: r#"No queries yet. Set the DNS of your router or device to this server, or <a href="/devices">register a device</a>."#,
    zh: r#"還沒有收到查詢。把路由器或裝置的 DNS 指向這台 server，或<a href="/devices">登記裝置</a>。"#,
};
const NO_QUERIES: Text = Text {
    en: r#"No queries yet. <a href="/devices">Register a device</a> first."#,
    zh: r#"還沒有收到查詢。先<a href="/devices">登記裝置</a>。"#,
};
const PERIOD_ADMIN: Text = Text {
    en: "Last 24 hours, including unregistered devices.",
    zh: "最近 24 小時，包含沒有登記的裝置。",
};
const PERIOD: Text = Text {
    en: "Last 24 hours, your devices only.",
    zh: "最近 24 小時，只計算你的裝置。",
};
const QUERIES: Text = Text {
    en: "Queries",
    zh: "次查詢",
};
const BLOCKED: Text = Text {
    en: "Blocked",
    zh: "次攔截",
};
const SHARE_BLOCKED: Text = Text {
    en: "Share blocked",
    zh: "攔截比例",
};
const CACHE_HIT_RATE: Text = Text {
    en: "Cache hit rate",
    zh: "快取命中率",
};
const TOP_NAMES: Text = Text {
    en: "Most blocked domains",
    zh: "最常被攔截的網域",
};
const TOP_DEVICES: Text = Text {
    en: "Devices with the most queries",
    zh: "查詢最多的裝置",
};
const COUNT: Text = Text {
    en: "Queries: {}",
    zh: "{} 次",
};
const NO_DATA: Text = Text {
    en: "No data yet.",
    zh: "還沒有資料。",
};

pub enum UpstreamAlert {
    NoneConfigured,
    AllDown,
    SomeDown(Vec<String>),
}

pub struct HomeView {
    pub upstream_alert: Option<UpstreamAlert>,
    pub failed_lists: Vec<String>,
    pub has_lists: bool,
    pub overview: Overview,
}

pub fn home_page(viewer: Viewer, view: &HomeView) -> Html<String> {
    let title = HOME.get(viewer.lang);
    let body = format!(
        "<h1>{title}</h1>{}{}",
        alerts(viewer, view),
        numbers(viewer, &view.overview)
    );
    html::page(title, "/", viewer, &body)
}

fn alerts(viewer: Viewer, view: &HomeView) -> String {
    let lang = viewer.lang;
    let mut alerts = view
        .upstream_alert
        .as_ref()
        .map(|found| upstream_alert(found, lang))
        .unwrap_or_default();
    for name in &view.failed_lists {
        alerts.push_str(&alert(&fill(LIST_FAILED, lang, &[&escape(name)])));
    }
    if !view.has_lists {
        alerts.push_str(&no_lists(viewer));
    }
    alerts
}

fn upstream_alert(found: &UpstreamAlert, lang: Lang) -> String {
    match found {
        UpstreamAlert::NoneConfigured => alert(NO_UPSTREAM.get(lang)),
        UpstreamAlert::AllDown => alert(ALL_DOWN.get(lang)),
        UpstreamAlert::SomeDown(addresses) => {
            let joined = escape(&addresses.join(LIST_SEPARATOR.get(lang)));
            alert(&fill(SOME_DOWN, lang, &[&joined]))
        }
    }
}

fn no_lists(viewer: Viewer) -> String {
    let next = if viewer.is_admin {
        CHOOSE_LIST
    } else {
        ASK_ADMIN
    };
    status(&format!(
        "{}{}",
        NO_LISTS.get(viewer.lang),
        next.get(viewer.lang)
    ))
}

fn numbers(viewer: Viewer, overview: &Overview) -> String {
    let lang = viewer.lang;
    if overview.queries == 0 {
        let empty = if viewer.is_admin {
            NO_QUERIES_ADMIN
        } else {
            NO_QUERIES
        };
        return format!("<p>{}</p>", empty.get(lang));
    }
    let period = if viewer.is_admin {
        PERIOD_ADMIN
    } else {
        PERIOD
    };
    format!(
        r#"<p class="meta">{}</p>{}{}{}"#,
        period.get(lang),
        key_figures(overview, lang),
        top(TOP_NAMES, &overview.blocked_names, lang),
        top(TOP_DEVICES, &overview.devices, lang),
    )
}

fn key_figures(overview: &Overview, lang: Lang) -> String {
    format!(
        r#"<ul class="numbers">{}{}{}{}</ul>"#,
        figure(
            &linked("/logs", &grouped(overview.queries)),
            QUERIES.get(lang)
        ),
        figure(
            &linked("/logs?result=block", &grouped(overview.blocked)),
            BLOCKED.get(lang)
        ),
        figure(
            &percent(overview.blocked, overview.queries),
            SHARE_BLOCKED.get(lang)
        ),
        cache_hit_rate(overview, lang),
    )
}

fn cache_hit_rate(overview: &Overview, lang: Lang) -> String {
    let answered = overview.from_cache + overview.from_upstream;
    if answered == 0 {
        return String::new();
    }
    figure(
        &percent(overview.from_cache, answered),
        CACHE_HIT_RATE.get(lang),
    )
}

fn percent(part: i64, whole: i64) -> String {
    format!("{}%", (100.0 * part as f64 / whole as f64).round() as i64)
}

fn linked(href: &str, text: &str) -> String {
    format!(r#"<a href="{href}">{text}</a>"#)
}

fn figure(number: &str, label: &str) -> String {
    format!(r#"<li><h2>{number}</h2><p class="meta">{label}</p></li>"#)
}

fn top(heading: Text, rows: &[(String, i64)], lang: Lang) -> String {
    format!(
        r#"<section class="split"><h2>{}</h2>{}</section>"#,
        heading.get(lang),
        ranking(rows, lang)
    )
}

fn ranking(rows: &[(String, i64)], lang: Lang) -> String {
    if rows.is_empty() {
        return format!(r#"<p class="meta">{}</p>"#, NO_DATA.get(lang));
    }
    let items: String = rows
        .iter()
        .map(|(name, count)| {
            format!(
                r#"<li><a href="{}">{}</a><span class="meta">{}</span></li>"#,
                escape(&LogQuery::search(name).url()),
                escape(name),
                fill(COUNT, lang, &[&grouped(*count)])
            )
        })
        .collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}
