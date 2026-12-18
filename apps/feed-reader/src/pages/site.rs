use crate::html::{self, escape, feed_display_name, site_icon};
use crate::pages::articles::{ItemView, NO_ARTICLES, article_item};
use crate::store::articles::{Cursor, FeedArticle};
use crate::store::sites::Site;
use axum::response::Html;

pub struct SitePage {
    pub site: Site,
    pub articles: Vec<FeedArticle>,
    pub older: Option<Cursor>,
}

pub fn site_page(can_log_out: bool, page: &SitePage) -> Html<String> {
    let name = feed_display_name(&page.site.title, &page.site.url);
    let icon = site_icon(page.site.id, page.site.icon_version, &name);
    let site_url = escape(&page.site.site_url);
    let articles = article_list(&page.articles);
    let older = page
        .older
        .as_ref()
        .map(|cursor| older_link(page.site.id, cursor))
        .unwrap_or_default();
    let body = format!(
        r#"<h1>{icon}{}</h1><p class="meta"><a href="{site_url}" rel="noopener noreferrer">網站</a> · <a href="/subscriptions">管理訂閱</a></p>{articles}{older}"#,
        escape(&name),
    );
    html::page(&name, can_log_out, &body)
}

fn article_list(articles: &[FeedArticle]) -> String {
    if articles.is_empty() {
        return NO_ARTICLES.to_owned();
    }
    let items: String = articles.iter().map(item).collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}

fn item(article: &FeedArticle) -> String {
    article_item(&ItemView {
        id: article.id,
        title: &article.title,
        published_at: article.published_at,
        is_read: article.is_read,
    })
}

fn older_link(feed_id: i64, cursor: &Cursor) -> String {
    format!(
        r#"<p><a href="/sites/{feed_id}?before={}.{}">較舊的文章</a></p>"#,
        cursor.published_at, cursor.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
    }

    #[test]
    fn header_shows_icon_and_name_then_site_and_manage_links() {
        let html = site_page(true, &page("小明的技術筆記", Vec::new(), None)).0;
        assert!(
            html.contains(
                r#"<h1><span class="icon" aria-hidden="true">小</span>小明的技術筆記</h1>"#
            )
        );
        assert!(html.contains(r#"<p class="meta"><a href="https://example.com/" rel="noopener noreferrer">網站</a> · <a href="/subscriptions">管理訂閱</a></p>"#));
        assert!(html.contains("<title>小明的技術筆記</title>"));
    }

    #[test]
    fn header_uses_the_stored_favicon_when_there_is_one() {
        let mut with_icon = page("Feed", Vec::new(), None);
        with_icon.site.icon_version = Some(7);
        let html = site_page(false, &with_icon).0;
        assert!(html.contains(r#"<h1><img class="icon" src="/favicons/3?v=7""#));
    }

    #[test]
    fn untitled_site_is_named_by_its_feed_url() {
        let html = site_page(false, &page("  ", Vec::new(), None)).0;
        assert!(html.contains("https://example.com/feed.xml</h1>"));
    }

    #[test]
    fn site_name_and_site_url_are_escaped() {
        let mut hostile = page("<b>x</b>", Vec::new(), None);
        hostile.site.site_url = r#"https://s.example/"><i>"#.into();
        let html = site_page(false, &hostile).0;
        assert!(html.contains("&lt;b&gt;x&lt;/b&gt;</h1>"));
        assert!(!html.contains("<b>x</b>"));
        assert!(html.contains(r#"href="https://s.example/&quot;&gt;&lt;i&gt;""#));
    }

    #[test]
    fn articles_render_in_order_with_read_class_only_on_read_ones() {
        let articles = vec![
            article(9, "unread one", false),
            article(8, "read one", true),
        ];
        let html = site_page(false, &page("Feed", articles, None)).0;
        let unread = html
            .find(r#"<li><a href="/articles/9">unread one</a>"#)
            .unwrap();
        let read = html
            .find(r#"<li class="read"><a href="/articles/8">read one</a>"#)
            .unwrap();
        assert!(unread < read);
        assert!(html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn site_without_articles_says_so_and_has_no_list() {
        let html = site_page(false, &page("Feed", Vec::new(), None)).0;
        assert!(html.contains("還沒有文章"));
        assert!(!html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn older_link_carries_the_site_and_cursor() {
        let cursor = Cursor {
            published_at: 5,
            id: 9,
        };
        let html = site_page(
            false,
            &page("Feed", vec![article(1, "a", false)], Some(cursor)),
        )
        .0;
        assert!(html.contains(r#"<p><a href="/sites/3?before=5.9">較舊的文章</a></p>"#));
    }

    #[test]
    fn no_older_link_without_a_cursor() {
        let html = site_page(false, &page("Feed", vec![article(1, "a", false)], None)).0;
        assert!(!html.contains("較舊的文章"));
    }
}
