use crate::assets::{
    local_time_href, pick_rows_href, reading_position_href, refresh_on_return_href,
    replace_page_href, style_href,
};
use crate::lang::{Lang, Text};
use axum::response::Html;

const NAV_LABEL: Text = Text {
    en: "Main",
    zh: "主要",
};
const MENU_LABEL: Text = Text {
    en: "Menu",
    zh: "選單",
};

pub struct Header<'a> {
    pub lang: Lang,
    pub app: &'a str,
    pub links: &'a [(&'a str, &'a str)],
    pub current: &'a str,
    pub logout: &'a str,
}

pub struct Page<'a> {
    pub lang: Lang,
    pub title: &'a str,
    pub header: &'a str,
    pub body: &'a str,
    pub footer: &'a str,
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn page(page: &Page) -> Html<String> {
    let Page {
        lang,
        title,
        header,
        body,
        footer,
    } = page;
    let lang = lang.html_value();
    let title = escape(title);
    let style = style_href();
    let local_time = local_time_href();
    let reading_position = reading_position_href();
    let refresh_on_return = refresh_on_return_href();
    let pick_rows = pick_rows_href();
    let replace_page = replace_page_href();
    Html(format!(
        r#"<!doctype html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="color-scheme" content="light dark"><title>{title}</title><link rel="stylesheet" href="{style}"><script src="{local_time}" defer></script><script src="{reading_position}" defer></script><script src="{refresh_on_return}" defer></script><script src="{pick_rows}" defer></script><script src="{replace_page}" defer></script></head><body>{header}<main>{body}</main>{footer}</body></html>"#
    ))
}

pub fn footer(app: &str, version: &str) -> String {
    format!("<footer>{} {}</footer>", escape(app), escape(version))
}

pub fn bare_page(lang: Lang, title: &str, body: &str) -> Html<String> {
    let lang = lang.html_value();
    let title = escape(title);
    let style = style_href();
    Html(format!(
        r#"<!doctype html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="color-scheme" content="light dark"><title>{title}</title><link rel="stylesheet" href="{style}"></head><body><main>{body}</main></body></html>"#
    ))
}

pub fn header(header: &Header) -> String {
    let app = escape(header.app);
    let links: String = header
        .links
        .iter()
        .map(|(href, label)| nav_link(href, label, header.current))
        .collect();
    let logout = header.logout;
    let label = NAV_LABEL.get(header.lang);
    let menu = MENU_LABEL.get(header.lang);
    format!(
        r#"<header><a href="/">{app}</a><button type="button" popovertarget="site-menu">{menu}</button><nav id="site-menu" aria-label="{label}" popover>{links}{logout}</nav></header>"#
    )
}

fn nav_link(href: &str, label: &str, current: &str) -> String {
    let current_mark = if href == current {
        r#" aria-current="page""#
    } else {
        ""
    };
    format!(
        r#"<a href="{}"{current_mark}>{}</a>"#,
        escape(href),
        escape(label)
    )
}

pub fn icon_label(icon: &str, name: &str) -> String {
    format!("<span>{icon}<span>{}</span></span>", escape(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_replaces_all_five_characters() {
        assert_eq!(escape("&<>\"'"), "&amp;&lt;&gt;&quot;&#39;");
    }

    const LINKS: &[(&str, &str)] = &[("/", "首頁"), ("/subscriptions", "管理訂閱")];

    fn rendered(title: &str, header: &str, body: &str) -> String {
        page(&Page {
            lang: Lang::ZhHant,
            title,
            header,
            body,
            footer: "",
        })
        .0
    }

    fn header_with(current: &str, logout: &str) -> String {
        header(&Header {
            lang: Lang::ZhHant,
            app: "feedd",
            links: LINKS,
            current,
            logout,
        })
    }

    #[test]
    fn page_links_the_versioned_stylesheet_and_scripts() {
        let html = rendered("首頁", "", "<p>x</p>");
        let link = format!(r#"<link rel="stylesheet" href="{}">"#, style_href());
        let local_time = format!(r#"<script src="{}" defer></script>"#, local_time_href());
        let reading_position = format!(
            r#"<script src="{}" defer></script>"#,
            reading_position_href()
        );
        let refresh_on_return = format!(
            r#"<script src="{}" defer></script>"#,
            refresh_on_return_href()
        );
        let pick_rows = format!(r#"<script src="{}" defer></script>"#, pick_rows_href());
        let replace_page = format!(r#"<script src="{}" defer></script>"#, replace_page_href());
        assert!(html.contains(&link));
        assert!(html.contains(&local_time));
        assert!(html.contains(&reading_position));
        assert!(html.contains(&refresh_on_return));
        assert!(html.contains(&pick_rows));
        assert!(html.contains(&replace_page));
        assert_eq!(html.matches("<script").count(), 5);
        assert!(html.contains(&format!(
            "{link}{local_time}{reading_position}{refresh_on_return}{pick_rows}{replace_page}</head>"
        )));
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
    }

    #[test]
    fn page_declares_color_scheme_and_places_header_before_main() {
        let html = rendered("首頁", "<header></header>", "<p>x</p>");
        assert!(html.contains(r#"<meta name="color-scheme" content="light dark">"#));
        assert!(html.contains("<body><header></header><main><p>x</p></main></body>"));
    }

    #[test]
    fn page_escapes_the_title() {
        let html = rendered("<b>&", "", "");
        assert!(html.contains("<title>&lt;b&gt;&amp;</title>"));
    }

    #[test]
    fn page_places_the_footer_after_main() {
        let html = page(&Page {
            lang: Lang::ZhHant,
            title: "首頁",
            header: "<header></header>",
            body: "<p>x</p>",
            footer: &footer("feedd", "dev"),
        })
        .0;
        assert!(html.contains(
            "<body><header></header><main><p>x</p></main><footer>feedd dev</footer></body>"
        ));
    }

    #[test]
    fn footer_names_the_app_and_version() {
        assert_eq!(
            footer("feedd", "main (95dbf9d)"),
            "<footer>feedd main (95dbf9d)</footer>"
        );
    }

    #[test]
    fn footer_escapes_the_app_and_version() {
        assert_eq!(
            footer("<b>", "\"&\""),
            "<footer>&lt;b&gt; &quot;&amp;&quot;</footer>"
        );
    }

    #[test]
    fn header_names_the_app_in_a_link_home_and_links_in_a_labelled_nav() {
        let html = header_with("/", "");
        assert!(html.starts_with(r#"<header><a href="/">feedd</a>"#));
        assert!(html.contains(r#"<nav id="site-menu" aria-label="主要" popover>"#));
        assert!(html.contains(r#"<a href="/subscriptions">管理訂閱</a>"#));
        assert!(html.ends_with("</nav></header>"));
    }

    #[test]
    fn app_name_link_comes_before_the_home_link_and_is_never_marked_current() {
        let html = header_with("/", "");
        let app_name = html.find(r#"<a href="/">feedd</a>"#).unwrap();
        let home = html
            .find(r#"<a href="/" aria-current="page">首頁</a>"#)
            .unwrap();
        assert!(app_name < home);
    }

    #[test]
    fn header_marks_only_the_current_link() {
        let html = header_with("/subscriptions", "");
        assert!(html.contains(r#"<a href="/">首頁</a>"#));
        assert!(html.contains(r#"<a href="/subscriptions" aria-current="page">管理訂閱</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    #[test]
    fn header_marks_no_link_when_no_link_is_current() {
        assert!(!header_with("", "").contains("aria-current"));
    }

    #[test]
    fn header_places_the_logout_fragment_inside_the_nav() {
        let logout = r#"<form method="post" action="/logout"></form>"#;
        let html = header_with("/", logout);
        assert!(html.ends_with(&format!("{logout}</nav></header>")));
    }

    #[test]
    fn header_without_logout_renders_no_form() {
        assert!(!header_with("/", "").contains("<form"));
    }

    #[test]
    fn header_escapes_app_hrefs_and_labels() {
        let html = header(&Header {
            lang: Lang::ZhHant,
            app: "<app>",
            links: &[("/a?x=1&y=\"2\"", "<b>")],
            current: "",
            logout: "",
        });
        assert!(html.contains(r#"<a href="/">&lt;app&gt;</a>"#));
        assert!(html.contains(r#"<a href="/a?x=1&amp;y=&quot;2&quot;">&lt;b&gt;</a>"#));
    }

    #[test]
    fn icon_label_puts_the_icon_beside_the_whole_name_in_one_text_node() {
        assert_eq!(
            icon_label("<i></i>", "小明的技術筆記"),
            "<span><i></i><span>小明的技術筆記</span></span>"
        );
    }

    #[test]
    fn icon_label_escapes_the_name() {
        assert_eq!(
            icon_label("<i></i>", "<b>&"),
            "<span><i></i><span>&lt;b&gt;&amp;</span></span>"
        );
    }

    #[test]
    fn icon_label_with_an_empty_name_keeps_an_empty_name_span() {
        assert_eq!(
            icon_label("<i></i>", ""),
            "<span><i></i><span></span></span>"
        );
    }

    #[test]
    fn bare_page_links_the_versioned_stylesheet_and_no_script() {
        let html = bare_page(Lang::ZhHant, "登入", "<p>x</p>").0;
        let link = format!(r#"<link rel="stylesheet" href="{}">"#, style_href());
        assert!(html.contains(&link));
        assert!(!html.contains("<script"));
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
    }

    #[test]
    fn bare_page_declares_color_scheme_and_wraps_body_in_main() {
        let html = bare_page(Lang::ZhHant, "登入", "<p>x</p>").0;
        assert!(html.contains(r#"<meta name="color-scheme" content="light dark">"#));
        assert!(html.contains("<body><main><p>x</p></main></body>"));
    }

    #[test]
    fn bare_page_has_no_footer() {
        assert!(
            !bare_page(Lang::ZhHant, "登入", "<p>x</p>")
                .0
                .contains("<footer")
        );
    }

    #[test]
    fn bare_page_escapes_the_title() {
        let html = bare_page(Lang::ZhHant, "<b>&", "").0;
        assert!(html.contains("<title>&lt;b&gt;&amp;</title>"));
    }

    #[test]
    fn pages_declare_their_language() {
        for (lang, value) in [(Lang::En, "en"), (Lang::ZhHant, "zh-Hant")] {
            let start = format!(r#"<!doctype html><html lang="{value}">"#);
            assert!(bare_page(lang, "x", "").0.starts_with(&start));
            let full = page(&Page {
                lang,
                title: "x",
                header: "",
                body: "",
                footer: "",
            });
            assert!(full.0.starts_with(&start));
        }
    }

    #[test]
    fn header_names_the_nav_in_the_language_of_the_page() {
        let html = header(&Header {
            lang: Lang::En,
            app: "feedd",
            links: &[],
            current: "",
            logout: "",
        });
        assert!(html.contains(r#"<nav id="site-menu" aria-label="Main" popover>"#));
    }

    #[test]
    fn header_puts_the_menu_button_between_the_app_name_and_the_popover_nav() {
        for (lang, button, label) in [(Lang::En, "Menu", "Main"), (Lang::ZhHant, "選單", "主要")]
        {
            let html = header(&Header {
                lang,
                app: "feedd",
                links: LINKS,
                current: "/subscriptions",
                logout: r#"<form method="post" action="/logout"></form>"#,
            });
            assert_eq!(
                html,
                format!(
                    r#"<header><a href="/">feedd</a><button type="button" popovertarget="site-menu">{button}</button><nav id="site-menu" aria-label="{label}" popover><a href="/">首頁</a><a href="/subscriptions" aria-current="page">管理訂閱</a><form method="post" action="/logout"></form></nav></header>"#
                )
            );
        }
    }
}
