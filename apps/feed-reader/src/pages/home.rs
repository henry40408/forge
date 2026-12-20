use crate::html::{self, feed_display_name, site_icon};
use crate::level::{Group, GroupedSite, Level};
use crate::pages::articles::{ItemView, article_item};
use crate::store::articles::LatestPost;
use auth::Viewer;
use axum::response::Html;
use ui::icon_label;

const NO_POSTS: &str = r#"<p class="meta">還沒有文章</p>"#;
const HELD_POSTS: &str = r#"<p class="meta">下週一顯示新文章</p>"#;
const WEEKLY_NOTE: &str = r#"<p class="meta">每週一 00:00 顯示上一週抓到的新文章。</p>"#;
const NO_SUBSCRIPTIONS: &str = r#"<p>還沒有任何訂閱。到<a href="/subscriptions">管理訂閱</a>貼上 feed 網址，或匯入 OPML 檔。</p>"#;
const ALL_SAVED: &str =
    r#"<p>所有訂閱都設為只收藏。到<a href="/subscriptions">管理訂閱</a>變更層級。</p>"#;

pub struct HomeView {
    pub groups: Vec<Group>,
    pub has_saved: bool,
}

pub fn home_page(viewer: Viewer, view: &HomeView) -> Html<String> {
    html::page("feed-reader", "/", viewer, &home_body(view))
}

fn home_body(view: &HomeView) -> String {
    if view.groups.is_empty() {
        let empty = if view.has_saved {
            ALL_SAVED
        } else {
            NO_SUBSCRIPTIONS
        };
        return format!("<h1>首頁</h1>{empty}");
    }
    let sections: String = view.groups.iter().map(group_section).collect();
    format!("<h1>首頁</h1>{sections}")
}

fn group_section(group: &Group) -> String {
    let sites: String = group.sites.iter().map(site_entry).collect();
    let list = format!(r#"<ul class="stack">{sites}</ul>"#);
    let content = match group.level {
        Level::Weekly => format!("<div>{WEEKLY_NOTE}{list}</div>"),
        Level::Now | Level::Saved => list,
    };
    format!(
        r#"<section class="split"><h2>{}</h2>{content}</section>"#,
        group.level.label(),
    )
}

fn site_entry(entry: &GroupedSite) -> String {
    let site = &entry.site;
    let name = feed_display_name(&site.title, &site.url);
    let icon = site_icon(site.id, site.icon_version, &name);
    format!(
        r#"<li><h3><a href="/sites/{}">{}</a></h3>{}</li>"#,
        site.id,
        icon_label(&icon, &name),
        post_list(entry),
    )
}

fn post_list(entry: &GroupedSite) -> String {
    if entry.posts.is_empty() {
        return empty_note(entry.site.has_held).to_owned();
    }
    let items: String = entry.posts.iter().map(post_item).collect();
    format!(r#"<ul class="list">{items}</ul>"#)
}

fn empty_note(has_held: bool) -> &'static str {
    if has_held { HELD_POSTS } else { NO_POSTS }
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

    const SIGNED_IN: Viewer = Viewer {
        can_log_out: true,
        is_admin: false,
    };
    use crate::level::{self, Level};
    use crate::store::sites::HomeSite;

    fn site(id: i64, title: &str, level: Level) -> HomeSite {
        HomeSite {
            id,
            title: title.into(),
            url: format!("https://example.com/{id}.xml"),
            level,
            icon_version: None,
            has_held: false,
        }
    }

    fn held(mut site: HomeSite) -> HomeSite {
        site.has_held = true;
        site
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

    fn render_view(view: &HomeView) -> String {
        let html = home_page(SIGNED_IN, view).0;
        ui::assert_contract(&html);
        html
    }

    fn render(sites: Vec<HomeSite>, posts: Vec<LatestPost>) -> String {
        render_view(&HomeView {
            groups: level::group(sites, posts),
            has_saved: false,
        })
    }

    fn position(html: &str, needle: &str) -> usize {
        html.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[test]
    fn home_marks_the_home_link_as_current() {
        let html = render(Vec::new(), Vec::new());
        assert!(html.contains(r#"<a href="/" aria-current="page">首頁</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    #[test]
    fn home_without_sites_points_to_subscriptions() {
        let html = render(Vec::new(), Vec::new());
        assert!(html.contains("<h1>首頁</h1>"));
        assert!(html.contains(r#"<a href="/subscriptions">管理訂閱</a>貼上 feed 網址"#));
        assert!(!html.contains(r#"class="split""#));
    }

    #[test]
    fn site_entry_has_linked_icon_and_name_then_its_posts() {
        let html = render(
            vec![site(3, "小明的技術筆記", Level::Now)],
            vec![post(1, 3, "first", false)],
        );
        assert!(html.contains(
            r#"<section class="split"><h2>立刻顯示</h2><ul class="stack"><li><h3><a href="/sites/3"><span><span class="icon" aria-hidden="true">小</span><span>小明的技術筆記</span></span></a></h3><ul class="list"><li><a href="/articles/1">first</a> <span class="meta"><time datetime="2023-11-14T22:13:21Z">2023-11-14 22:13 UTC</time></span></li></ul></li></ul></section>"#
        ));
    }

    #[test]
    fn site_with_a_stored_favicon_shows_it() {
        let mut with_icon = site(3, "Feed", Level::Now);
        with_icon.icon_version = Some(7);
        let html = render(vec![with_icon], Vec::new());
        assert!(
            html.contains(
                r#"<h3><a href="/sites/3"><span><img class="icon" src="/favicons/3?v=7""#
            )
        );
    }

    #[test]
    fn site_without_posts_says_so_and_has_no_list() {
        let html = render(vec![site(3, "Feed", Level::Now)], Vec::new());
        assert!(html.contains(
            r#"<h3><a href="/sites/3"><span><span class="icon" aria-hidden="true">F</span><span>Feed</span></span></a></h3><p class="meta">還沒有文章</p></li>"#
        ));
        assert!(!html.contains(r#"<ul class="list">"#));
    }

    #[test]
    fn group_headings_follow_level_order_and_skip_empty_groups() {
        let sites = vec![site(1, "a", Level::Weekly), site(2, "b", Level::Now)];
        let html = render(sites, Vec::new());
        assert!(position(&html, "立刻顯示") < position(&html, "每週顯示"));
        assert!(!html.contains("只收藏"));
        assert_eq!(html.matches("<section").count(), 2);
        let only_now = render(vec![site(2, "b", Level::Now)], Vec::new());
        assert!(!only_now.contains("每週顯示"));
    }

    #[test]
    fn the_weekly_group_explains_the_release_and_keeps_two_grid_items() {
        let html = render(vec![site(3, "Feed", Level::Weekly)], Vec::new());
        assert!(html.contains(
            r#"<section class="split"><h2>每週顯示</h2><div><p class="meta">每週一 00:00 顯示上一週抓到的新文章。</p><ul class="stack"><li>"#
        ));
        assert!(html.contains("</li></ul></div></section>"));
        let prompt = render(vec![site(3, "Feed", Level::Now)], Vec::new());
        assert!(!prompt.contains("每週一 00:00"));
        assert!(!prompt.contains("<div>"));
    }

    #[test]
    fn a_site_with_only_held_articles_says_when_they_come() {
        let html = render(vec![held(site(3, "Feed", Level::Weekly))], Vec::new());
        assert!(html.contains(r#"</h3><p class="meta">下週一顯示新文章</p></li>"#));
        assert!(!html.contains("還沒有文章"));
    }

    #[test]
    fn a_site_with_shown_articles_does_not_mention_held_ones() {
        let html = render(
            vec![held(site(3, "Feed", Level::Weekly))],
            vec![post(1, 3, "released", false)],
        );
        assert!(html.contains("released"));
        assert!(!html.contains("下週一顯示新文章"));
    }

    #[test]
    fn a_site_without_any_article_is_not_promised_one() {
        let html = render(vec![site(3, "Feed", Level::Weekly)], Vec::new());
        assert!(html.contains(r#"</h3><p class="meta">還沒有文章</p></li>"#));
        assert!(!html.contains("下週一顯示新文章"));
    }

    #[test]
    fn when_every_subscription_is_saved_the_home_says_so() {
        let view = HomeView {
            groups: Vec::new(),
            has_saved: true,
        };
        let html = render_view(&view);
        assert!(html.contains(
            r#"<h1>首頁</h1><p>所有訂閱都設為只收藏。到<a href="/subscriptions">管理訂閱</a>變更層級。</p>"#
        ));
        assert!(!html.contains("還沒有任何訂閱"));
        assert!(!html.contains(r#"class="split""#));
    }

    #[test]
    fn saved_sites_do_not_replace_the_groups_that_are_shown() {
        let view = HomeView {
            groups: level::group(vec![site(2, "b", Level::Now)], Vec::new()),
            has_saved: true,
        };
        let html = render_view(&view);
        assert!(html.contains("<h2>立刻顯示</h2>"));
        assert!(!html.contains("所有訂閱都設為只收藏"));
    }

    #[test]
    fn only_read_posts_are_muted_and_marked_read_for_screen_readers() {
        let html = render(
            vec![site(3, "Feed", Level::Now)],
            vec![post(2, 3, "unread", false), post(1, 3, "seen", true)],
        );
        assert!(html.contains(r#"<li><a href="/articles/2">unread</a>"#));
        assert!(html.contains(
            r#"<li class="muted"><a href="/articles/1">seen<span class="visually-hidden">（已讀）</span></a>"#
        ));
        assert_eq!(html.matches(r#"class="muted""#).count(), 1);
        assert_eq!(html.matches("（已讀）").count(), 1);
    }

    #[test]
    fn site_names_and_post_titles_are_escaped_and_blank_titles_get_a_placeholder() {
        let html = render(
            vec![site(3, "<b>site</b>", Level::Now)],
            vec![post(2, 3, "<i>post</i>", false), post(1, 3, "  ", false)],
        );
        assert!(html.contains("<span>&lt;b&gt;site&lt;/b&gt;</span></span></a></h3>"));
        assert!(html.contains("&lt;i&gt;post&lt;/i&gt;"));
        assert!(html.contains("（無標題）"));
        assert!(!html.contains("<b>site</b>"));
        assert!(!html.contains("<i>post</i>"));
    }

    #[test]
    fn untitled_site_is_named_by_its_feed_url() {
        let html = render(vec![site(3, "  ", Level::Now)], Vec::new());
        assert!(html.contains("<span>https://example.com/3.xml</span></span></a></h3>"));
    }

    #[test]
    fn ampersands_in_a_site_named_by_its_url_are_escaped_exactly_once() {
        let mut ampersand = site(3, "  ", Level::Now);
        ampersand.url = "https://example.com/feed?a=1&b=2".into();
        let html = render(vec![ampersand], Vec::new());
        assert!(html.contains("<span>https://example.com/feed?a=1&amp;b=2</span></span></a></h3>"));
        assert!(!html.contains("&amp;amp;"));
    }

    #[test]
    fn home_shows_no_counts() {
        let html = render(
            vec![site(3, "Feed", Level::Now)],
            vec![post(2, 3, "unread", false), post(1, 3, "seen", true)],
        );
        assert!(!html.contains("未讀"));
        assert!(!html.contains("篇"));
        assert!(!html.contains('('));
    }
}
