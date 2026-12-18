use crate::frequency::{Frequency, Group, GroupedSite};
use crate::html::{self, escape, feed_display_name, site_icon};
use crate::pages::articles::{ItemView, article_item};
use crate::store::articles::LatestPost;
use axum::response::Html;

const NO_POSTS: &str = r#"<p class="meta">還沒有文章</p>"#;
const NO_SUBSCRIPTIONS: &str = r#"<p>還沒有任何訂閱。到<a href="/subscriptions">管理訂閱</a>貼上 feed 網址，或匯入 OPML 檔。</p>"#;

pub fn home_page(can_log_out: bool, groups: &[Group]) -> Html<String> {
    html::page("feed-reader", can_log_out, &home_body(groups))
}

fn home_body(groups: &[Group]) -> String {
    if groups.is_empty() {
        return format!("<h1>首頁</h1>{NO_SUBSCRIPTIONS}");
    }
    let sections: String = groups.iter().map(group_section).collect();
    format!("<h1>首頁</h1>{sections}")
}

fn group_section(group: &Group) -> String {
    let sites: String = group.sites.iter().map(site_entry).collect();
    format!(
        r#"<section class="group"><h2>{}</h2><ul class="sites">{sites}</ul></section>"#,
        heading(group.frequency),
    )
}

fn heading(frequency: Frequency) -> &'static str {
    match frequency {
        Frequency::Occasional => "偶爾更新",
        Frequency::Regular => "經常更新",
        Frequency::Frequent => "頻繁更新",
    }
}

fn site_entry(entry: &GroupedSite) -> String {
    let site = &entry.site;
    let name = feed_display_name(&site.title, &site.url);
    let icon = site_icon(site.id, site.icon_version, &name);
    format!(
        r#"<li><h3><a href="/sites/{}">{icon}{}</a></h3>{}</li>"#,
        site.id,
        escape(&name),
        post_list(&entry.posts),
    )
}

fn post_list(posts: &[LatestPost]) -> String {
    if posts.is_empty() {
        return NO_POSTS.to_owned();
    }
    let items: String = posts.iter().map(post_item).collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}

fn post_item(post: &LatestPost) -> String {
    article_item(&ItemView {
        id: post.id,
        title: &post.title,
        published_at: post.published_at,
        is_read: post.is_read,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frequency;
    use crate::store::sites::HomeSite;

    fn site(id: i64, title: &str, frequency: Option<&str>) -> HomeSite {
        HomeSite {
            id,
            title: title.into(),
            url: format!("https://example.com/{id}.xml"),
            frequency: frequency.map(Into::into),
            icon_version: None,
        }
    }

    fn post(id: i64, feed_id: i64, title: &str, is_read: bool) -> LatestPost {
        LatestPost {
            id,
            feed_id,
            title: title.into(),
            published_at: 1_700_000_000 + id,
            is_read,
        }
    }

    fn render(sites: Vec<HomeSite>, posts: Vec<LatestPost>) -> String {
        home_page(true, &frequency::group(sites, posts)).0
    }

    fn position(html: &str, needle: &str) -> usize {
        html.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[test]
    fn home_without_sites_points_to_subscriptions() {
        let html = render(Vec::new(), Vec::new());
        assert!(html.contains("<h1>首頁</h1>"));
        assert!(html.contains(r#"<a href="/subscriptions">管理訂閱</a>貼上 feed 網址"#));
        assert!(!html.contains(r#"class="group""#));
    }

    #[test]
    fn site_entry_has_linked_icon_and_name_then_its_posts() {
        let html = render(
            vec![site(3, "小明的技術筆記", Some("occasional"))],
            vec![post(1, 3, "first", false)],
        );
        assert!(html.contains(
            r#"<section class="group"><h2>偶爾更新</h2><ul class="sites"><li><h3><a href="/sites/3"><span class="icon" aria-hidden="true">小</span>小明的技術筆記</a></h3><ul class="list"><li><a href="/articles/1">first</a> <span class="meta"><time datetime="2023-11-14T22:13:21Z">2023-11-14 22:13 UTC</time></span></li></ul></li></ul></section>"#
        ));
    }

    #[test]
    fn site_with_a_stored_favicon_shows_it() {
        let mut with_icon = site(3, "Feed", None);
        with_icon.icon_version = Some(7);
        let html = render(vec![with_icon], Vec::new());
        assert!(html.contains(r#"<h3><a href="/sites/3"><img class="icon" src="/favicons/3?v=7""#));
    }

    #[test]
    fn site_without_posts_says_so_and_has_no_list() {
        let html = render(vec![site(3, "Feed", None)], Vec::new());
        assert!(html.contains(
            r#"<h3><a href="/sites/3"><span class="icon" aria-hidden="true">F</span>Feed</a></h3><p class="meta">還沒有文章</p></li>"#
        ));
        assert!(!html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn group_headings_follow_frequency_order_and_skip_empty_groups() {
        let sites = vec![
            site(1, "a", Some("frequent")),
            site(2, "b", Some("occasional")),
        ];
        let html = render(sites, Vec::new());
        assert!(position(&html, "偶爾更新") < position(&html, "頻繁更新"));
        assert!(!html.contains("經常更新"));
        assert_eq!(html.matches("<section").count(), 2);
    }

    #[test]
    fn only_read_posts_carry_the_read_class() {
        let html = render(
            vec![site(3, "Feed", None)],
            vec![post(2, 3, "unread", false), post(1, 3, "seen", true)],
        );
        assert!(html.contains(r#"<li><a href="/articles/2">unread</a>"#));
        assert!(html.contains(r#"<li class="read"><a href="/articles/1">seen</a>"#));
        assert_eq!(html.matches(r#"class="read""#).count(), 1);
    }

    #[test]
    fn site_names_and_post_titles_are_escaped_and_blank_titles_get_a_placeholder() {
        let html = render(
            vec![site(3, "<b>site</b>", None)],
            vec![post(2, 3, "<i>post</i>", false), post(1, 3, "  ", false)],
        );
        assert!(html.contains("&lt;b&gt;site&lt;/b&gt;</a></h3>"));
        assert!(html.contains("&lt;i&gt;post&lt;/i&gt;"));
        assert!(html.contains("（無標題）"));
        assert!(!html.contains("<b>site</b>"));
        assert!(!html.contains("<i>post</i>"));
    }

    #[test]
    fn untitled_site_is_named_by_its_feed_url() {
        let html = render(vec![site(3, "  ", None)], Vec::new());
        assert!(html.contains("https://example.com/3.xml</a></h3>"));
    }

    #[test]
    fn home_shows_no_counts() {
        let html = render(
            vec![site(3, "Feed", None)],
            vec![post(2, 3, "unread", false), post(1, 3, "seen", true)],
        );
        assert!(!html.contains("未讀"));
        assert!(!html.contains("篇"));
        assert!(!html.contains('('));
    }
}
