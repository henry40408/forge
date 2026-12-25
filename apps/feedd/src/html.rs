use crate::{APP_NAME, VERSION};
use auth::Viewer;
use axum::response::Html;
use ui::{Header, Page, Text};

const NAV_LINKS: &[(&str, Text)] = &[
    (
        "/",
        Text {
            en: "Home",
            zh: "首頁",
        },
    ),
    (
        "/search",
        Text {
            en: "Search",
            zh: "搜尋",
        },
    ),
    (
        "/filters",
        Text {
            en: "Filter rules",
            zh: "過濾規則",
        },
    ),
    (
        "/subscriptions",
        Text {
            en: "Subscriptions",
            zh: "管理訂閱",
        },
    ),
];

pub fn page(title: &str, current: &str, viewer: Viewer, body: &str) -> Html<String> {
    let links: Vec<(&str, &str)> = NAV_LINKS
        .iter()
        .map(|(href, label)| (*href, label.get(viewer.lang)))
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

pub fn feed_display_name(title: &str, feed_url: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return feed_url.to_owned();
    }
    title.to_owned()
}

pub fn site_icon(feed_id: i64, icon_version: Option<i64>, site_name: &str) -> String {
    match icon_version {
        Some(version) => ui::image_icon(&format!("/favicons/{feed_id}?v={version}")),
        None => ui::fallback_icon(site_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::Lang;

    fn viewer(can_log_out: bool) -> Viewer {
        Viewer {
            can_log_out,
            is_admin: false,
            lang: Lang::ZhHant,
        }
    }

    fn checked_page(current: &str, can_log_out: bool) -> String {
        let html = page("feedd", current, viewer(can_log_out), "").0;
        ui::assert_contract(&html);
        html
    }

    #[test]
    fn page_without_logout_has_no_logout_form() {
        let html = checked_page("/", false);
        assert!(!html.contains("/logout"));
    }

    #[test]
    fn page_with_logout_has_logout_form() {
        let html = checked_page("/", true);
        assert!(html.contains(r#"<form method="post" action="/logout">"#));
    }

    #[test]
    fn header_names_the_app_and_links_home_search_filters_and_subscriptions() {
        let html = checked_page("", false);
        assert!(html.contains(
            r#"<header><a href="/">feedd</a><button type="button" popovertarget="site-menu">選單</button><nav id="site-menu" aria-label="主要" popover><a href="/">首頁</a><a href="/search">搜尋</a><a href="/filters">過濾規則</a><a href="/subscriptions">管理訂閱</a></nav></header>"#
        ));
    }

    #[test]
    fn page_with_logout_links_the_account_between_the_app_links_and_logout() {
        let html = checked_page("/", true);
        let subscriptions = html.find(r#"<a href="/subscriptions">"#).unwrap();
        let account = html.find(r#"<a href="/account">帳號</a>"#).unwrap();
        let logout = html
            .find(r#"<form method="post" action="/logout">"#)
            .unwrap();
        assert!(subscriptions < account && account < logout);
    }

    #[test]
    fn admin_page_lists_the_links_in_order_ending_with_the_logout_form() {
        let admin = Viewer {
            can_log_out: true,
            is_admin: true,
            lang: Lang::ZhHant,
        };
        let html = page("feedd", "/", admin, "").0;
        ui::assert_contract(&html);
        let positions: Vec<usize> = [
            r#"<a href="/" aria-current="page">首頁</a>"#,
            r#"<a href="/search">搜尋</a>"#,
            r#"<a href="/filters">過濾規則</a>"#,
            r#"<a href="/subscriptions">管理訂閱</a>"#,
            r#"<a href="/account">帳號</a>"#,
            r#"<a href="/account/users">使用者</a>"#,
            r#"<form method="post" action="/logout">"#,
        ]
        .iter()
        .map(|fragment| html.find(fragment).expect(fragment))
        .collect();
        assert!(positions.is_sorted());
    }

    #[test]
    fn forward_auth_admin_page_has_the_users_link_without_the_account_or_logout() {
        let admin = Viewer {
            can_log_out: false,
            is_admin: true,
            lang: Lang::ZhHant,
        };
        let html = page("feedd", "/", admin, "").0;
        ui::assert_contract(&html);
        assert!(html.contains(r#"<a href="/account/users">使用者</a>"#));
        assert!(!html.contains(r#"<a href="/account">"#));
        assert!(!html.contains("/logout"));
    }

    #[test]
    fn page_without_an_admin_viewer_has_no_users_link() {
        for can_log_out in [true, false] {
            let html = checked_page("/", can_log_out);
            assert!(!html.contains("/account/users"));
        }
    }

    #[test]
    fn page_without_logout_has_no_account_link() {
        let html = checked_page("/", false);
        assert!(!html.contains("/account"));
    }

    #[test]
    fn page_marks_the_account_link_as_current() {
        let html = page("帳號", "/account", viewer(true), "").0;
        ui::assert_contract(&html);
        assert!(html.contains(r#"<a href="/account" aria-current="page">帳號</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    #[test]
    fn page_marks_the_current_link() {
        let home = checked_page("/", false);
        assert!(home.contains(r#"<a href="/" aria-current="page">首頁</a>"#));
        let manage = page("管理訂閱", "/subscriptions", viewer(false), "").0;
        ui::assert_contract(&manage);
        assert!(manage.contains(r#"<a href="/subscriptions" aria-current="page">管理訂閱</a>"#));
        assert_eq!(manage.matches("aria-current").count(), 1);
    }

    #[test]
    fn page_links_shared_assets_and_has_no_inline_code() {
        let html = checked_page("/", true);
        let link = format!(r#"<link rel="stylesheet" href="{}">"#, ui::style_href());
        let local_time = format!(r#"<script src="{}" defer></script>"#, ui::local_time_href());
        let reading_position = format!(
            r#"<script src="{}" defer></script>"#,
            ui::reading_position_href()
        );
        assert!(html.contains(&link));
        assert!(html.contains(&local_time));
        assert!(html.contains(&reading_position));
        let refresh_on_return = format!(
            r#"<script src="{}" defer></script>"#,
            ui::refresh_on_return_href()
        );
        assert!(html.contains(&refresh_on_return));
        let pick_rows = format!(r#"<script src="{}" defer></script>"#, ui::pick_rows_href());
        assert!(html.contains(&pick_rows));
        assert_eq!(html.matches("<script").count(), 4);
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn site_icon_points_to_the_stored_favicon_with_its_version() {
        assert_eq!(
            site_icon(3, Some(9), "Feed"),
            r#"<img class="icon" src="/favicons/3?v=9" alt="" width="16" height="16">"#
        );
    }

    #[test]
    fn site_icon_without_a_favicon_falls_back_to_the_first_letter() {
        assert_eq!(
            site_icon(3, None, "Feed"),
            r#"<span class="icon" aria-hidden="true">F</span>"#
        );
    }
}
