use crate::{APP_NAME, VERSION};
use auth::Viewer;
use axum::response::Html;
use ui::{Header, Page, Text};

struct NavLink {
    href: &'static str,
    label: Text,
    admin_only: bool,
}

const NAV_LINKS: &[NavLink] = &[
    NavLink {
        href: "/",
        label: Text {
            en: "Home",
            zh: "總覽",
        },
        admin_only: false,
    },
    NavLink {
        href: "/logs",
        label: Text {
            en: "Logs",
            zh: "查詢紀錄",
        },
        admin_only: false,
    },
    NavLink {
        href: "/filters",
        label: Text {
            en: "Filters",
            zh: "過濾規則",
        },
        admin_only: true,
    },
    NavLink {
        href: "/devices",
        label: Text {
            en: "Devices",
            zh: "裝置",
        },
        admin_only: false,
    },
    NavLink {
        href: "/upstreams",
        label: Text {
            en: "Upstream",
            zh: "上游 DNS",
        },
        admin_only: true,
    },
];

pub fn page(title: &str, current: &str, viewer: Viewer, body: &str) -> Html<String> {
    let links: Vec<(&str, &str)> = NAV_LINKS
        .iter()
        .filter(|link| viewer.is_admin || !link.admin_only)
        .map(|link| (link.href, link.label.get(viewer.lang)))
        .chain(auth::nav_links(viewer))
        .collect();
    let header = ui::header(&Header {
        lang: viewer.lang,
        app: APP_NAME,
        links: &links,
        current,
        logout: auth::logout_form(viewer.can_log_out, viewer.lang),
    });
    ui::page(&Page {
        lang: viewer.lang,
        title,
        header: &header,
        body,
        footer: &ui::footer(APP_NAME, VERSION),
    })
}
