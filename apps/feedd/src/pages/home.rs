use crate::excerpt::excerpt;
use crate::html::{self, feed_display_name, site_icon};
use crate::pages::articles::{display_title, read_marker};
use crate::store::home::Card;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, relative_time_element};

const HOME: Text = Text {
    en: "Home",
    zh: "首頁",
};
const INTRO: Text = Text {
    en: r#"A new batch every 10 minutes. Read articles leave after 10 to 20 minutes. Find the rest in <a href="/subscriptions">Subscriptions</a>."#,
    zh: r#"每 10 分鐘換一批，讀過的 10 到 20 分鐘後移出。其他文章在<a href="/subscriptions">管理訂閱</a>。"#,
};
const NOTHING_DUE: Text = Text {
    en: r#"Nothing to show right now. New subscriptions appear once they are fetched. For other articles, open a site in <a href="/subscriptions">Subscriptions</a>."#,
    zh: r#"目前沒有要顯示的文章。剛訂閱的網站，抓取完成後就會出現。其他文章從<a href="/subscriptions">管理訂閱</a>點進網站看。"#,
};
const HIDDEN_BY_RULES: Text = Text {
    en: r#" Some articles may be hidden by your <a href="/filters">filter rules</a>."#,
    zh: r#"有些文章可能被<a href="/filters">過濾規則</a>過濾了。"#,
};
const NO_SUBSCRIPTIONS: Text = Text {
    en: r#"No subscriptions yet. Paste a feed URL or import an OPML file in <a href="/subscriptions">Subscriptions</a>."#,
    zh: r#"還沒有任何訂閱。到<a href="/subscriptions">管理訂閱</a>貼上 feed 網址，或匯入 OPML 檔。"#,
};
const ALL_SAVED: Text = Text {
    en: r#"All subscriptions are set to Archive. Change their level in <a href="/subscriptions">Subscriptions</a>."#,
    zh: r#"所有訂閱都設為只收藏。到<a href="/subscriptions">管理訂閱</a>變更層級。"#,
};

pub enum HomeView {
    Cards(Vec<Card>),
    NothingDue { has_rules: bool },
    NoSubscriptions,
    AllSaved,
}

pub fn home_page(viewer: Viewer, view: &HomeView, now: i64) -> Html<String> {
    let body = format!(
        "<h1>{}</h1>{}",
        HOME.get(viewer.lang),
        home_body(view, now, viewer.lang)
    );
    html::page("feedd", "/", viewer, &body)
}

fn home_body(view: &HomeView, now: i64, lang: Lang) -> String {
    match view {
        HomeView::Cards(cards) => card_list(cards, now, lang),
        HomeView::NothingDue { has_rules } => nothing_due(*has_rules, lang),
        HomeView::NoSubscriptions => notice(NO_SUBSCRIPTIONS, lang),
        HomeView::AllSaved => notice(ALL_SAVED, lang),
    }
}

fn nothing_due(has_rules: bool, lang: Lang) -> String {
    let rules_hint = if has_rules {
        HIDDEN_BY_RULES.get(lang)
    } else {
        ""
    };
    paragraph(&format!("{}{rules_hint}", NOTHING_DUE.get(lang)))
}

fn notice(text: Text, lang: Lang) -> String {
    paragraph(text.get(lang))
}

fn paragraph(content: &str) -> String {
    format!(r#"<p data-refresh-on-return>{content}</p>"#)
}

fn card_list(cards: &[Card], now: i64, lang: Lang) -> String {
    let items: String = cards
        .iter()
        .map(|card| card_item(card, now, lang))
        .collect();
    let intro = format!(r#"<p class="meta">{}</p>"#, INTRO.get(lang));
    format!(r#"{intro}<ul class="cards" data-refresh-on-return>{items}</ul>"#)
}

fn card_item(card: &Card, now: i64, lang: Lang) -> String {
    let (class, marker) = if card.is_read {
        (r#" class="muted""#, read_marker(lang))
    } else {
        ("", String::new())
    };
    format!(
        r#"<li{class}><h2><a href="/articles/{}">{}{marker}</a></h2>{}{}</li>"#,
        card.article_id,
        escape(display_title(&card.title, lang)),
        card_meta(card, now, lang),
        card_excerpt(card),
    )
}

fn card_meta(card: &Card, now: i64, lang: Lang) -> String {
    let name = feed_display_name(&card.feed_title, &card.feed_url);
    format!(
        r#"<p class="meta">{}<a href="/sites/{}">{}</a>{}</p>"#,
        site_icon(card.feed_id, card.icon_version, &name),
        card.feed_id,
        escape(&name),
        relative_time_element(card.published_at, now, lang),
    )
}

fn card_excerpt(card: &Card) -> String {
    excerpt(&card.content, &card.title)
        .map(|text| format!("<p>{}</p>", escape(&text)))
        .unwrap_or_default()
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
    const NOW: i64 = 1_700_000_000;

    fn card(article_id: i64, title: &str, is_read: bool) -> Card {
        Card {
            article_id,
            feed_id: 3,
            feed_title: "Feed".into(),
            feed_url: "https://example.com/3.xml".into(),
            icon_version: None,
            title: title.into(),
            published_at: NOW - 3 * 3600,
            content: String::new(),
            is_read,
        }
    }

    fn render(view: &HomeView) -> String {
        let html = home_page(SIGNED_IN, view, NOW).0;
        ui::assert_contract(&html);
        html
    }

    fn render_cards(cards: Vec<Card>) -> String {
        render(&HomeView::Cards(cards))
    }

    #[test]
    fn home_marks_the_home_link_as_current() {
        let html = render(&HomeView::NoSubscriptions);
        assert!(html.contains(r#"<a href="/" aria-current="page">首頁</a>"#));
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    #[test]
    fn home_without_sites_points_to_subscriptions() {
        let html = render(&HomeView::NoSubscriptions);
        assert!(html.contains("<h1>首頁</h1>"));
        assert!(html.contains(r#"<a href="/subscriptions">管理訂閱</a>貼上 feed 網址"#));
        assert!(!html.contains(r#"class="split""#));
    }

    #[test]
    fn a_card_has_a_linked_title_then_icon_linked_name_and_time() {
        let html = render_cards(vec![card(1, "first", false)]);
        assert!(html.contains(
            r#"<ul class="cards" data-refresh-on-return><li><h2><a href="/articles/1">first</a></h2><p class="meta"><span class="icon" aria-hidden="true">F</span><a href="/sites/3">Feed</a><time datetime="2023-11-14T19:13:20Z" title="2023-11-14 19:13 UTC" data-relative>3 小時前</time></p></li></ul>"#
        ));
    }

    #[test]
    fn a_card_with_a_stored_favicon_shows_it() {
        let mut with_icon = card(1, "first", false);
        with_icon.icon_version = Some(7);
        let html = render_cards(vec![with_icon]);
        assert!(html.contains(r#"<p class="meta"><img class="icon" src="/favicons/3?v=7""#));
    }

    #[test]
    fn when_every_subscription_is_saved_the_home_says_so() {
        let html = render(&HomeView::AllSaved);
        assert!(html.contains(
            r#"<h1>首頁</h1><p data-refresh-on-return>所有訂閱都設為只收藏。到<a href="/subscriptions">管理訂閱</a>變更層級。</p>"#
        ));
        assert!(!html.contains("還沒有任何訂閱"));
        assert!(!html.contains(r#"class="split""#));
    }

    #[test]
    fn only_read_cards_are_muted_and_marked_read_for_screen_readers() {
        let html = render_cards(vec![card(2, "unread", false), card(1, "seen", true)]);
        assert!(html.contains(r#"<li><h2><a href="/articles/2">unread</a>"#));
        assert!(html.contains(
            r#"<li class="muted"><h2><a href="/articles/1">seen<span class="visually-hidden">（已讀）</span></a>"#
        ));
        assert_eq!(html.matches(r#"class="muted""#).count(), 1);
        assert_eq!(html.matches("（已讀）").count(), 1);
    }

    #[test]
    fn site_names_and_titles_are_escaped_and_blank_titles_get_a_placeholder() {
        let mut hostile = card(2, "<i>post</i>", false);
        hostile.feed_title = "<b>site</b>".into();
        let html = render_cards(vec![hostile, card(1, "  ", false)]);
        assert!(html.contains(r#"<a href="/sites/3">&lt;b&gt;site&lt;/b&gt;</a>"#));
        assert!(html.contains("&lt;i&gt;post&lt;/i&gt;"));
        assert!(html.contains("（無標題）"));
        assert!(!html.contains("<b>site</b>"));
        assert!(!html.contains("<i>post</i>"));
    }

    #[test]
    fn untitled_site_is_named_by_its_feed_url() {
        let mut untitled = card(1, "first", false);
        untitled.feed_title = "  ".into();
        let html = render_cards(vec![untitled]);
        assert!(html.contains(r#"<a href="/sites/3">https://example.com/3.xml</a>"#));
    }

    #[test]
    fn ampersands_in_a_site_named_by_its_url_are_escaped_exactly_once() {
        let mut ampersand = card(1, "first", false);
        ampersand.feed_title = "  ".into();
        ampersand.feed_url = "https://example.com/feed?a=1&b=2".into();
        let html = render_cards(vec![ampersand]);
        assert!(html.contains(r#"<a href="/sites/3">https://example.com/feed?a=1&amp;b=2</a>"#));
        assert!(!html.contains("&amp;amp;"));
    }

    #[test]
    fn home_shows_no_unread_counts() {
        let html = render_cards(vec![card(2, "unread", false), card(1, "seen", true)]);
        assert!(!html.contains("未讀"));
        assert!(!html.contains('篇'));
        let (content, _) = html.split_once("<footer>").unwrap();
        assert!(!content.contains('('));
    }

    const LONG_TEXT: &str =
        "This sentence is long enough to be shown as the excerpt of a card on home.";

    fn card_with_content(article_id: i64, content: &str) -> Card {
        let mut filled = card(article_id, "title", false);
        filled.content = content.into();
        filled
    }

    #[test]
    fn the_excerpt_is_an_escaped_paragraph_after_the_meta_line() {
        let content = format!("<p>&lt;script&gt;alert(1)&lt;/script&gt; &amp; {LONG_TEXT}</p>");
        let html = render_cards(vec![card_with_content(1, &content)]);
        assert!(html.contains(&format!(
            "</time></p><p>&lt;script&gt;alert(1)&lt;/script&gt; &amp; {LONG_TEXT}</p></li>"
        )));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn a_card_with_too_little_text_has_no_excerpt_paragraph() {
        let html = render_cards(vec![card_with_content(1, "<p>Too short.</p>")]);
        assert!(html.contains("</time></p></li>"));
        assert!(!html.contains("Too short."));
    }

    #[test]
    fn a_card_links_only_its_title_and_site_name() {
        let content = format!(
            r#"<p><a href="https://elsewhere.example/">{LONG_TEXT}</a> https://bare.example/</p>"#
        );
        let mut read = card_with_content(2, &content);
        read.is_read = true;
        let html = render_cards(vec![read, card_with_content(1, &content)]);
        let list = &html[html.find(r#"<ul class="cards""#).unwrap()..];
        let list = &list[..list.find("</ul>").unwrap()];
        assert_eq!(list.matches("<a ").count(), 4);
        for href in ["/articles/1", "/articles/2"] {
            assert_eq!(
                list.matches(&format!(r#"<h2><a href="{href}">"#)).count(),
                1
            );
        }
        assert_eq!(list.matches(r#"<a href="/sites/3">"#).count(), 2);
        assert!(!list.contains("elsewhere.example"));
    }

    #[test]
    fn each_empty_home_says_why_and_reloads_on_back() {
        for (view, text) in [
            (
                HomeView::NothingDue { has_rules: false },
                "目前沒有要顯示的文章。",
            ),
            (
                HomeView::NothingDue { has_rules: true },
                "目前沒有要顯示的文章。",
            ),
            (HomeView::NoSubscriptions, "還沒有任何訂閱。"),
            (HomeView::AllSaved, "所有訂閱都設為只收藏。"),
        ] {
            let html = render(&view);
            let paragraph = format!("<p data-refresh-on-return>{text}");
            assert!(html.contains(&paragraph), "{text}");
            assert!(!html.contains(r#"class="cards""#), "{text}");
        }
    }

    #[test]
    fn nothing_due_names_the_filter_rules_only_when_there_are_some() {
        let link = r#"<a href="/filters">過濾規則</a>過濾了。"#;
        let with_rules = render(&HomeView::NothingDue { has_rules: true });
        assert!(with_rules.contains(link), "{with_rules}");
        let without = render(&HomeView::NothingDue { has_rules: false });
        assert!(!without.contains(link), "{without}");
    }
}
