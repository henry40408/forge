use super::numbered;
use crate::html;
use crate::pages::search::SearchInput;
use crate::store::filters::CountedRule;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const FILTERS_PATH: &str = "/filters";

const FILTER_RULES: Text = Text {
    en: "Filter rules",
    zh: "過濾規則",
};
const INTRO: Text = Text {
    en: r#"Articles matching any rule stay off the home page. You can still find them on site pages and in search. To add a rule, <a href="/search">search</a> for the articles first."#,
    zh: r#"符合任何一條規則的文章不出現在首頁，但在網站頁和搜尋仍然找得到。要新增規則，先<a href="/search">搜尋</a>想過濾的文章。"#,
};
const NO_RULES: Text = Text {
    en: "No filter rules yet.",
    zh: "還沒有過濾規則。",
};
const FILTERED_COUNT: Text = Text {
    en: "Articles filtered: {n}",
    zh: "過濾了 {n} 篇",
};
const DELETE: Text = Text {
    en: "Delete",
    zh: "刪除",
};
const BEFORE_QUERY: Text = Text {
    en: ": ", zh: "："
};
const DELETED: Text = Text {
    en: "Filter rule deleted: ",
    zh: "已刪除過濾規則：",
};

pub struct FiltersView {
    pub rules: Vec<CountedRule>,
    pub deleted: Option<String>,
}

pub fn filters_page(viewer: Viewer, view: &FiltersView) -> Html<String> {
    let lang = viewer.lang;
    let title = FILTER_RULES.get(lang);
    let deleted = view
        .deleted
        .as_deref()
        .map(|query| deleted_notice(query, lang))
        .unwrap_or_default();
    let body = format!(
        "<h1>{title}</h1>{deleted}<p>{}</p>{}",
        INTRO.get(lang),
        rule_list(&view.rules, lang),
    );
    html::page(title, FILTERS_PATH, viewer, &body)
}

fn deleted_notice(query: &str, lang: Lang) -> String {
    format!(
        r#"<p role="status">{}{}</p>"#,
        DELETED.get(lang),
        search_link(query)
    )
}

fn search_link(query: &str) -> String {
    let input = SearchInput {
        q: query.to_owned(),
        utc_offset: String::new(),
    };
    format!(
        r#"<a href="{}"><code>{}</code></a>"#,
        escape(&input.url(&[])),
        escape(query)
    )
}

fn rule_list(rules: &[CountedRule], lang: Lang) -> String {
    if rules.is_empty() {
        return format!("<p>{}</p>", NO_RULES.get(lang));
    }
    let rows: String = rules.iter().map(|rule| rule_row(rule, lang)).collect();
    format!(r#"<ul class="list cells">{rows}</ul>"#)
}

fn rule_row(rule: &CountedRule, lang: Lang) -> String {
    format!(
        r#"<li id="rule-{id}"><div>{}</div><div class="meta">{}</div><form method="post" action="{FILTERS_PATH}/{id}/delete"><div class="group"><button type="submit">{}<span class="visually-hidden">{}{}</span></button></div></form></li>"#,
        search_link(&rule.query),
        numbered(FILTERED_COUNT, rule.count, lang),
        DELETE.get(lang),
        BEFORE_QUERY.get(lang),
        escape(&rule.query),
        id = rule.id,
    )
}
