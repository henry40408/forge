use crate::{APP_NAME, VERSION};
use auth::Viewer;
use axum::response::Html;
use ui::{Header, Page, Text};

struct NavLink {
    href: &'static str,
    label: Text,
    admin_only: bool,
}

pub const OVERVIEW: Text = Text {
    en: "Overview",
    zh: "總覽",
};

const NAV_LINKS: &[NavLink] = &[
    NavLink {
        href: "/",
        label: OVERVIEW,
        admin_only: false,
    },
    NavLink {
        href: "/settings",
        label: Text {
            en: "Notifications",
            zh: "通知服務",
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
