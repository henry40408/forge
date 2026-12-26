use crate::html::{self, feed_display_name, site_icon};
use crate::pages::articles::{ItemView, article_item, no_articles};
use crate::query;
use crate::store::articles::{Cursor, FeedArticle};
use crate::store::filters::Rule;
use crate::store::sites::Site;
use auth::Viewer;
use axum::response::Html;
use std::collections::HashMap;
use ui::{Lang, Text, escape, icon_label};
use url::form_urlencoded::Serializer;

const WEBSITE: Text = Text {
    en: "Website",
    zh: "網站",
};
const MANAGE: Text = Text {
    en: "Subscriptions",
    zh: "管理訂閱",
};
const SEARCH_SITE: Text = Text {
    en: "Search this site",
    zh: "搜尋這個網站",
};
const PAGES: Text = Text {
    en: "Pages",
    zh: "分頁",
};
const OLDER: Text = Text {
    en: "Older articles",
    zh: "較舊的文章",
};
const FILTERED_BY: Text = Text {
    en: "Filtered by: ",
    zh: "已過濾：",
};
const BETWEEN_RULES: Text = Text {
    en: ", ", zh: "、"
};

pub struct SitePage {
    pub site: Site,
    pub articles: Vec<FeedArticle>,
    pub older: Option<Cursor>,
    pub filtered: HashMap<i64, Vec<Rule>>,
}

pub fn site_page(viewer: Viewer, page: &SitePage) -> Html<String> {
    let name = feed_display_name(&page.site.title, &page.site.url);
    let icon = site_icon(page.site.id, page.site.icon_version, &name);
    let site_url = escape(&page.site.site_url);
    let feed_id = page.site.id;
    let lang = viewer.lang;
    let articles = article_list(page, lang);
    let older = page
        .older
        .as_ref()
        .map(|cursor| older_link(page.site.id, cursor, lang))
        .unwrap_or_default();
    let website = WEBSITE.get(lang);
    let manage = MANAGE.get(lang);
    let search = search_link(&name, lang);
    let body = format!(
        r#"<h1>{}</h1><p class="meta"><a href="{site_url}" target="_blank" rel="noopener noreferrer">{website}</a>{search} · <a href="/subscriptions#feed-{feed_id}">{manage}</a></p>{articles}{older}"#,
        icon_label(&icon, &name),
    );
    html::page(&name, "", viewer, &body)
}

fn search_link(site_name: &str, lang: Lang) -> String {
    let Some(condition) = query::site_condition(site_name) else {
        return String::new();
    };
    let query = Serializer::new(String::new())
        .append_pair("q", &condition)
        .finish();
    format!(
        r#" · <a href="/search?{query}">{}</a>"#,
        SEARCH_SITE.get(lang)
    )
}

fn article_list(page: &SitePage, lang: Lang) -> String {
    if page.articles.is_empty() {
        return no_articles(lang);
    }
    let items: String = page
        .articles
        .iter()
        .map(|article| item(article, page.filtered.get(&article.id), lang))
        .collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}

fn item(article: &FeedArticle, rules: Option<&Vec<Rule>>, lang: Lang) -> String {
    let view = ItemView {
        id: article.id,
        title: &article.title,
        published_at: article.published_at,
        is_read: article.is_read,
    };
    let filtered = rules
        .map(|rules| filtered_by(rules, lang))
        .unwrap_or_default();
    article_item(&view, &filtered, lang)
}

fn filtered_by(rules: &[Rule], lang: Lang) -> String {
    let links: Vec<String> = rules
        .iter()
        .map(|rule| {
            format!(
                r#"<a href="/filters#rule-{}"><code>{}</code></a>"#,
                rule.id,
                escape(&rule.query)
            )
        })
        .collect();
    format!(
        r#"<div class="meta">{}{}</div>"#,
        FILTERED_BY.get(lang),
        links.join(BETWEEN_RULES.get(lang))
    )
}

fn older_link(feed_id: i64, cursor: &Cursor, lang: Lang) -> String {
    format!(
        r#"<nav aria-label="{}"><a href="/sites/{feed_id}?before={}">{}</a></nav>"#,
        PAGES.get(lang),
        cursor.to_param(),
        OLDER.get(lang)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::Lang;

    const SIGNED_IN: Viewer = Viewer {
        can_log_out: true,
        is_admin: false,
        lang: Lang::ZhHant,
    };
    const SIGNED_OUT: Viewer = Viewer {
        can_log_out: false,
        is_admin: false,
        lang: Lang::ZhHant,
    };

    fn site(title: &str) -> Site {
        Site {
            id: 3,
            title: title.into(),
            url: "https://example.com/feed.xml".into(),
            site_url: "https://example.com/".into(),
            icon_version: None,
        }
    }

    fn article(id: i64, title: &str, is_read: bool) -> FeedArticle {
        FeedArticle {
            id,
            title: title.into(),
            published_at: 1_700_000_000,
            is_read,
        }
    }

    fn page(title: &str, articles: Vec<FeedArticle>, older: Option<Cursor>) -> SitePage {
        SitePage {
            site: site(title),
            articles,
            older,
            filtered: HashMap::new(),
        }
    }

    fn render(viewer: Viewer, page: &SitePage) -> String {
        let html = site_page(viewer, page).0;
        ui::assert_contract(&html);
        html
    }

    #[test]
    fn site_page_marks_no_link_as_current() {
        let html = render(SIGNED_IN, &page("Feed", Vec::new(), None));
        assert!(!html.contains("aria-current"));
    }

    #[test]
    fn header_shows_icon_and_name_then_site_and_manage_links() {
        let html = render(SIGNED_IN, &page("小明的技術筆記", Vec::new(), None));
        assert!(html.contains(
            r#"<h1><span><span class="icon" aria-hidden="true">小</span><span>小明的技術筆記</span></span></h1>"#
        ));
        assert!(html.contains(r#"<p class="meta"><a href="https://example.com/" target="_blank" rel="noopener noreferrer">網站</a> · <a href="/search?q=site%3A%22%E5%B0%8F%E6%98%8E%E7%9A%84%E6%8A%80%E8%A1%93%E7%AD%86%E8%A8%98%22">搜尋這個網站</a> · <a href="/subscriptions#feed-3">管理訂閱</a></p>"#));
        assert!(html.contains("<title>小明的技術筆記</title>"));
    }

    #[test]
    fn header_uses_the_stored_favicon_when_there_is_one() {
        let mut with_icon = page("Feed", Vec::new(), None);
        with_icon.site.icon_version = Some(7);
        let html = render(SIGNED_OUT, &with_icon);
        assert!(html.contains(r#"<h1><span><img class="icon" src="/favicons/3?v=7""#));
    }

    #[test]
    fn untitled_site_is_named_by_its_feed_url() {
        let html = render(SIGNED_OUT, &page("  ", Vec::new(), None));
        assert!(html.contains("<span>https://example.com/feed.xml</span></span></h1>"));
    }

    #[test]
    fn ampersands_in_a_site_named_by_its_url_are_escaped_exactly_once() {
        let mut ampersand = page("  ", Vec::new(), None);
        ampersand.site.url = "https://example.com/feed?a=1&b=2".into();
        let html = render(SIGNED_OUT, &ampersand);
        assert!(html.contains("<span>https://example.com/feed?a=1&amp;b=2</span></span></h1>"));
        assert!(html.contains("<title>https://example.com/feed?a=1&amp;b=2</title>"));
        assert!(!html.contains("&amp;amp;"));
    }

    #[test]
    fn site_name_and_site_url_are_escaped() {
        let mut hostile = page("<b>x</b>", Vec::new(), None);
        hostile.site.site_url = r#"https://s.example/"><i>"#.into();
        let html = render(SIGNED_OUT, &hostile);
        assert!(html.contains("<span>&lt;b&gt;x&lt;/b&gt;</span></span></h1>"));
        assert!(!html.contains("<b>x</b>"));
        assert!(html.contains(r#"href="https://s.example/&quot;&gt;&lt;i&gt;""#));
    }

    #[test]
    fn articles_render_in_order_with_muted_class_only_on_read_ones() {
        let articles = vec![
            article(9, "unread one", false),
            article(8, "read one", true),
        ];
        let html = render(SIGNED_OUT, &page("Feed", articles, None));
        let unread = html
            .find(r#"<li><a href="/articles/9"><strong>unread one</strong></a>"#)
            .unwrap();
        let read = html
            .find(r#"<li class="muted"><a href="/articles/8">read one<span"#)
            .unwrap();
        assert!(unread < read);
        assert!(html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn site_without_articles_says_so_and_has_no_list() {
        let html = render(SIGNED_OUT, &page("Feed", Vec::new(), None));
        assert!(html.contains("還沒有文章"));
        assert!(!html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn older_link_carries_the_site_and_cursor() {
        let cursor = Cursor {
            published_at: 5,
            id: 9,
        };
        let html = render(
            SIGNED_OUT,
            &page("Feed", vec![article(1, "a", false)], Some(cursor)),
        );
        assert!(html.contains(
            r#"</ul><nav aria-label="分頁"><a href="/sites/3?before=5.9">較舊的文章</a></nav></main>"#
        ));
    }

    #[test]
    fn no_older_link_without_a_cursor() {
        let html = render(
            SIGNED_OUT,
            &page("Feed", vec![article(1, "a", false)], None),
        );
        assert!(!html.contains("較舊的文章"));
    }
}
