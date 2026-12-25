use super::numbered;
use crate::html::{self, site_icon};
use crate::pages::articles::{display_title, read_marker};
use crate::query::{self, QueryError};
use crate::store::filters::{CountedRule, MAX_RULES};
use crate::store::search::FoundRow;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};
use url::form_urlencoded::Serializer;

const SEARCH_PATH: &str = "/search";
const EXCERPT_BEFORE: usize = 50;
const EXCERPT_AFTER: usize = 110;
const CUT: &str = "…";

const SEARCH: Text = Text {
    en: "Search",
    zh: "搜尋",
};
const SEARCH_FOR: Text = Text {
    en: "Search for",
    zh: "搜尋條件",
};
const SYNTAX_SUMMARY: Text = Text {
    en: "Search syntax, for example <code>site:grafana is:unread</code>",
    zh: "搜尋語法，例如 <code>site:grafana is:unread</code>",
};
const SYNTAX: &[(&str, Text)] = &[
    (
        "grafana",
        Text {
            en: "Title, site name or text contains grafana",
            zh: "標題、網站名稱或內文有 grafana",
        },
    ),
    (
        "title:beta",
        Text {
            en: "Titles only",
            zh: "只搜標題",
        },
    ),
    (
        r#"site:"Apple Developer""#,
        Text {
            en: "Site names only; use quotes around spaces",
            zh: "只搜網站名稱；有空格時加引號",
        },
    ),
    (
        "content:kubernetes",
        Text {
            en: "Text only",
            zh: "只搜內文",
        },
    ),
    (
        "date:<2026-12-01",
        Text {
            en: "Before December 1; &lt;=, &gt; and &gt;= also work",
            zh: "12 月 1 日以前，不含當天；也可以用 &lt;=、&gt;、&gt;=",
        },
    ),
    (
        "date:2026-12-01",
        Text {
            en: "That day only",
            zh: "只有當天",
        },
    ),
    (
        "is:unread",
        Text {
            en: "Unread only; <code>is:read</code> for read only, neither for both",
            zh: "只有未讀；<code>is:read</code> 是只有已讀，不寫就都列出",
        },
    ),
    (
        "title:beta date:<2026-12-01",
        Text {
            en: "Both must match; AND between them is optional",
            zh: "條件都要符合；中間也可以寫 AND",
        },
    ),
    (
        "site:grafana -title:beta",
        Text {
            en: "A leading - leaves out; NOT title:beta also works, in capitals",
            zh: "加上 - 就是排除；也可以寫 NOT title:beta，NOT 要大寫",
        },
    ),
    (
        "site:grafana OR site:forgejo",
        Text {
            en: "Either may match; OR in capitals",
            zh: "符合其中一個就好；OR 要大寫",
        },
    ),
    (
        "site:grafana OR site:forgejo is:unread",
        Text {
            en: "OR goes first: unread articles from both sites",
            zh: "OR 先算：這兩個網站的未讀文章",
        },
    ),
];
const FOUND: Text = Text {
    en: "Articles found: {n}",
    zh: "找到 {n} 篇文章",
};
const FOUND_UNREAD: Text = Text {
    en: ", unread: {n}",
    zh: "，其中 {n} 篇未讀",
};
const FOUND_RANGE: Text = Text {
    en: ", showing {a} to {b}",
    zh: "，這是第 {a} 到 {b} 篇",
};
const FULL_STOP: Text = Text { en: ".", zh: "。" };
const NO_MATCH: Text = Text {
    en: "No articles match.",
    zh: "沒有符合的文章。",
};
const RULE_HELP: Text = Text {
    en: "After you add this rule, articles matching <strong>{q}</strong>, including ones fetched later, stay off the home page.",
    zh: "新增為過濾規則後，符合「<strong>{q}</strong>」的文章，包括之後抓到的，都不出現在首頁。",
};
const ADD_RULE: Text = Text {
    en: "Add as filter rule",
    zh: "新增為過濾規則",
};
const ALREADY_A_RULE: Text = Text {
    en: "This search is already a filter rule. ",
    zh: "這個條件已經是過濾規則。",
};
const RULE_ADDED: Text = Text {
    en: "Filter rule added. Articles filtered: {n}. ",
    zh: "已新增過濾規則，過濾了 {n} 篇文章。",
};
const RULE_ADDED_UNMATCHED: Text = Text {
    en: "Filter rule added. No articles match yet; ones fetched later will be filtered. ",
    zh: "已新增過濾規則。目前沒有符合的文章，之後抓到的會被過濾。",
};
const MANAGE_RULES: Text = Text {
    en: "Manage filter rules",
    zh: "管理過濾規則",
};
const NOT_FOR_RULES: Text = Text {
    en: "A search with <code>date:</code> or <code>is:</code> cannot be a filter rule.",
    zh: "有 <code>date:</code> 或 <code>is:</code> 的條件不能新增為過濾規則。",
};
const TOO_MANY_RULES: Text = Text {
    en: r#"You can have at most {n} filter rules. <a href="/filters">Delete one</a> to add another."#,
    zh: r#"過濾規則最多 {n} 條。要新增，請先<a href="/filters">刪除一條</a>。"#,
};
const SELECT_PAGE: Text = Text {
    en: "Select this page",
    zh: "全選這一頁",
};
const SELECT_ROW: Text = Text {
    en: "Select: ",
    zh: "選取：",
};
const MARK_AS_READ: Text = Text {
    en: "Mark as read",
    zh: "標為已讀",
};
const MARK_AS_UNREAD: Text = Text {
    en: "Mark as unread",
    zh: "標為未讀",
};
const NONE_SELECTED: Text = Text {
    en: "None selected",
    zh: "還沒勾選",
};
const SOME_SELECTED: Text = Text {
    en: "Selected: {n}",
    zh: "已勾選 {n} 篇",
};
const SELECT_ALL: Text = Text {
    en: "Select all {n}",
    zh: "選取全部 {n} 篇",
};
const ALL_SELECTED: Text = Text {
    en: "All {n} selected",
    zh: "已選取全部 {n} 篇",
};
const CLEAR_SELECTION: Text = Text {
    en: "Clear selection",
    zh: "取消選取",
};
const MARKED_READ: Text = Text {
    en: "Marked as read: {n}.",
    zh: "已把 {n} 篇標為已讀。",
};
const MARKED_UNREAD: Text = Text {
    en: "Marked as unread: {n}.",
    zh: "已把 {n} 篇標為未讀。",
};
const ALREADY_READ: Text = Text {
    en: "These articles were already read.",
    zh: "這些文章原本就是已讀。",
};
const ALREADY_UNREAD: Text = Text {
    en: "These articles were already unread.",
    zh: "這些文章原本就是未讀。",
};
const NOTHING_PICKED: Text = Text {
    en: "Select some articles first.",
    zh: "請先勾選文章。",
};
const ALL_AS_READ: Text = Text {
    en: "Mark all as read",
    zh: "全部標為已讀",
};
const ALL_AS_UNREAD: Text = Text {
    en: "Mark all as unread",
    zh: "全部標為未讀",
};
const QUESTION_READ: Text = Text {
    en: r#"Articles matching "<strong>{q}</strong>" to mark as read: {n}."#,
    zh: "把符合「<strong>{q}</strong>」的 {n} 篇未讀文章標為已讀？",
};
const QUESTION_UNREAD: Text = Text {
    en: r#"Articles matching "<strong>{q}</strong>" to mark as unread: {n}."#,
    zh: "把符合「<strong>{q}</strong>」的 {n} 篇已讀文章標為未讀？",
};
const SITES: Text = Text {
    en: "Sites: {n}",
    zh: "來自 {n} 個網站：",
};
const SITE_ARTICLES: Text = Text {
    en: "Articles: {n}",
    zh: "{n} 篇",
};
const MORE_SITES: Text = Text {
    en: "More sites: {n}",
    zh: "還有 {n} 個網站",
};
const LEAVES_HOME: Text = Text {
    en: "They leave the home page at once. Articles fetched later are not affected.",
    zh: "它們會立刻從首頁移出。之後才抓到的文章不受影響。",
};
const MAY_RETURN_HOME: Text = Text {
    en: "Those from the last 14 days that are not filtered may appear on the home page again. Articles fetched later are not affected.",
    zh: "最近 14 天內發布、而且沒有被過濾的，會重新有機會出現在首頁。之後才抓到的文章不受影響。",
};
const BACK: Text = Text {
    en: "Back",
    zh: "返回",
};
const PAGES: Text = Text {
    en: "Pages",
    zh: "分頁",
};
const OLDER: Text = Text {
    en: "Older articles",
    zh: "較舊的文章",
};
const NAMED_SITES: usize = 5;

pub struct SearchInput {
    pub q: String,
    pub utc_offset: String,
}

impl SearchInput {
    pub fn url(&self, extra: &[(&str, &str)]) -> String {
        let mut serializer = Serializer::new(String::new());
        for (name, value) in self.fields().iter().chain(extra) {
            if !value.is_empty() {
                serializer.append_pair(name, value);
            }
        }
        let query = serializer.finish();
        if query.is_empty() {
            return SEARCH_PATH.to_owned();
        }
        format!("{SEARCH_PATH}?{query}")
    }

    fn fields(&self) -> [(&str, &str); 2] {
        [("q", &self.q), ("utc_offset", &self.utc_offset)]
    }

    fn hidden_fields(&self) -> String {
        self.fields()
            .iter()
            .map(|(name, value)| hidden_field(name, value))
            .collect()
    }
}

#[derive(Clone, Copy)]
pub enum Notice {
    Marked { count: usize, read: bool },
    Unchanged { read: bool },
    NothingPicked,
}

pub struct Terms {
    pub title: Vec<String>,
    pub site: Vec<String>,
    pub content: Vec<String>,
}

pub struct Results {
    pub rows: Vec<FoundRow>,
    pub terms: Terms,
    pub total: usize,
    pub unread: usize,
    pub skipped: usize,
    pub through: i64,
    pub before: String,
    pub older: Option<String>,
    pub offers_read: bool,
    pub offers_unread: bool,
}

impl Results {
    fn has_more_pages(&self) -> bool {
        self.rows.len() < self.total
    }
}

pub enum Outcome {
    Syntax,
    Invalid(QueryError),
    Found(Box<Results>),
}

pub struct SearchView {
    pub input: SearchInput,
    pub notice: Option<Notice>,
    pub outcome: Outcome,
    pub pick_all: bool,
    pub rule: Option<RuleState>,
}

pub enum RuleState {
    Offered,
    Exists { rule: CountedRule, just_added: bool },
    DateOrState,
    Full,
}

pub struct SiteCount {
    pub name: String,
    pub count: usize,
}

pub struct ConfirmView {
    pub input: SearchInput,
    pub read: bool,
    pub through: i64,
    pub count: usize,
    pub sites: Vec<SiteCount>,
}

pub fn search_page(viewer: Viewer, view: &SearchView) -> Html<String> {
    let lang = viewer.lang;
    let title = SEARCH.get(lang);
    let notice = view
        .notice
        .map(|notice| status(notice, lang))
        .unwrap_or_default();
    let body = format!(
        "<h1>{title}</h1>{notice}{}{}{}{}",
        alert(&view.outcome, lang),
        search_form(&view.input, lang),
        syntax_help(&view.outcome, lang),
        results(view, lang),
    );
    html::page(title, SEARCH_PATH, viewer, &body)
}

fn status(notice: Notice, lang: Lang) -> String {
    let sentence = match notice {
        Notice::Marked { count, read } => {
            let text = if read { MARKED_READ } else { MARKED_UNREAD };
            numbered(text, count, lang)
        }
        Notice::Unchanged { read: true } => ALREADY_READ.get(lang).to_owned(),
        Notice::Unchanged { read: false } => ALREADY_UNREAD.get(lang).to_owned(),
        Notice::NothingPicked => NOTHING_PICKED.get(lang).to_owned(),
    };
    format!(r#"<p role="status">{sentence}</p>"#)
}

fn alert(outcome: &Outcome, lang: Lang) -> String {
    let Outcome::Invalid(error) = outcome else {
        return String::new();
    };
    format!(r#"<p role="alert">{}</p>"#, escape(&error.message(lang)))
}

fn search_form(input: &SearchInput, lang: Lang) -> String {
    format!(
        r#"<form method="get" action="/search"><label>{}<input type="search" name="q" value="{}"></label><input type="hidden" name="utc_offset" value="{}" data-utc-offset><button type="submit">{}</button></form>"#,
        SEARCH_FOR.get(lang),
        escape(&input.q),
        escape(&input.utc_offset),
        SEARCH.get(lang),
    )
}

fn syntax_help(outcome: &Outcome, lang: Lang) -> String {
    let open = match outcome {
        Outcome::Found(_) => "",
        Outcome::Syntax | Outcome::Invalid(_) => " open",
    };
    let items: String = SYNTAX
        .iter()
        .map(|(example, meaning)| {
            format!(
                r#"<li><code>{}</code><span class="meta">{}</span></li>"#,
                escape(example),
                meaning.get(lang)
            )
        })
        .collect();
    format!(
        r#"<details{open}><summary>{}</summary><ul class="list">{items}</ul></details>"#,
        SYNTAX_SUMMARY.get(lang)
    )
}

fn results(view: &SearchView, lang: Lang) -> String {
    let Outcome::Found(results) = &view.outcome else {
        return String::new();
    };
    let rule = view
        .rule
        .as_ref()
        .map(|state| rule_block(state, &view.input.q, lang))
        .unwrap_or_default();
    if results.total == 0 {
        return format!(r#"<p class="meta">{}</p>{rule}"#, NO_MATCH.get(lang));
    }
    let page = ResultsPage {
        input: &view.input,
        results,
        pick_all: view.pick_all,
        lang,
    };
    format!(
        "{}{rule}{}{}",
        page.count_line(),
        page.pick_form(),
        page.older()
    )
}

fn rule_block(state: &RuleState, raw_query: &str, lang: Lang) -> String {
    match state {
        RuleState::Offered => rule_offer(raw_query, lang),
        RuleState::Exists { rule, just_added } => existing_rule(rule, *just_added, lang),
        RuleState::DateOrState => format!("<p>{}</p>", NOT_FOR_RULES.get(lang)),
        RuleState::Full => format!("<p>{}</p>", numbered(TOO_MANY_RULES, MAX_RULES, lang)),
    }
}

fn rule_offer(raw_query: &str, lang: Lang) -> String {
    let q = escape(&query::collapse(raw_query));
    let help = RULE_HELP.get(lang).replace("{q}", &q);
    let add = ADD_RULE.get(lang);
    format!(
        r#"<form method="post" action="/filters"><input type="hidden" name="q" value="{q}"><p id="filter-help">{help}</p><button type="submit" aria-describedby="filter-help">{add}</button></form>"#
    )
}

fn existing_rule(rule: &CountedRule, just_added: bool, lang: Lang) -> String {
    let (role, sentence) = match (just_added, rule.count) {
        (false, _) => ("", ALREADY_A_RULE.get(lang).to_owned()),
        (true, 0) => (
            r#" role="status""#,
            RULE_ADDED_UNMATCHED.get(lang).to_owned(),
        ),
        (true, count) => (r#" role="status""#, numbered(RULE_ADDED, count, lang)),
    };
    format!(
        r#"<p{role}>{sentence}<a href="/filters#rule-{}">{}</a></p>"#,
        rule.id,
        MANAGE_RULES.get(lang)
    )
}

struct ResultsPage<'a> {
    input: &'a SearchInput,
    results: &'a Results,
    pick_all: bool,
    lang: Lang,
}

impl ResultsPage<'_> {
    fn count_line(&self) -> String {
        let results = self.results;
        let mut line = numbered(FOUND, results.total, self.lang);
        if results.unread > 0 && results.unread < results.total {
            line.push_str(&numbered(FOUND_UNREAD, results.unread, self.lang));
        }
        if results.has_more_pages() {
            let range = FOUND_RANGE
                .get(self.lang)
                .replace("{a}", &(results.skipped + 1).to_string())
                .replace("{b}", &(results.skipped + results.rows.len()).to_string());
            line.push_str(&range);
        }
        format!(r#"<p class="meta">{line}{}</p>"#, FULL_STOP.get(self.lang))
    }

    fn pick_form(&self) -> String {
        let rows: String = self.results.rows.iter().map(|row| self.row(row)).collect();
        format!(
            r#"{}{}{}<ul class="picks">{rows}</ul></form>"#,
            self.form_start(),
            self.input.hidden_fields(),
            self.bar(),
        )
    }

    fn form_start(&self) -> String {
        if self.pick_all {
            let through = hidden_field("through", &self.results.through.to_string());
            return format!(r#"<form method="get" action="/search/confirm">{through}"#);
        }
        let before = hidden_field("before", &self.results.before);
        format!(r#"<form method="post" action="/search/mark">{before}"#)
    }

    fn bar(&self) -> String {
        let state = if self.pick_all {
            " checked disabled"
        } else {
            " hidden"
        };
        format!(
            r#"<div class="bar"><input type="checkbox" data-pick-page aria-label="{}"{state}><div class="group">{}</div>{}{}</div>"#,
            SELECT_PAGE.get(self.lang),
            self.buttons(),
            self.tick_count(),
            self.selection_link(),
        )
    }

    fn buttons(&self) -> String {
        let read = self
            .results
            .offers_read
            .then(|| state_button(true, self.lang));
        let unread = self
            .results
            .offers_unread
            .then(|| state_button(false, self.lang));
        read.into_iter().chain(unread).collect()
    }

    fn tick_count(&self) -> String {
        if self.pick_all {
            let all = numbered(ALL_SELECTED, self.results.total, self.lang);
            return format!(r#"<span class="meta">{all}</span>"#);
        }
        format!(
            r#"<span class="meta" data-pick-count data-none="{}" data-some="{}" aria-live="polite" hidden></span>"#,
            NONE_SELECTED.get(self.lang),
            SOME_SELECTED.get(self.lang),
        )
    }

    fn selection_link(&self) -> String {
        let before = ("before", self.results.before.as_str());
        if self.pick_all {
            let href = self.input.url(&[before]);
            return meta_link(&href, CLEAR_SELECTION.get(self.lang));
        }
        if !self.results.has_more_pages() {
            return String::new();
        }
        let href = self.input.url(&[before, ("pick", "all")]);
        meta_link(&href, &numbered(SELECT_ALL, self.results.total, self.lang))
    }

    fn row(&self, row: &FoundRow) -> String {
        let (class, marker) = if row.is_read {
            (r#" class="muted""#, read_marker(self.lang))
        } else {
            ("", String::new())
        };
        let state = if self.pick_all {
            " checked disabled"
        } else {
            ""
        };
        let title = display_title(&row.title, self.lang);
        format!(
            r#"<li{class}><input type="checkbox" name="id-{id}"{state} aria-label="{}{}"><a href="/articles/{id}">{}{marker}</a><span class="meta"><span>{}<span>{}</span></span> · {}</span>{}</li>"#,
            SELECT_ROW.get(self.lang),
            escape(title),
            self.marked_title(row),
            site_icon(row.feed_id, row.icon_version, &row.site),
            ui::mark(&row.site, &self.results.terms.site),
            time_element(row.published_at),
            excerpt(&row.text, &self.results.terms.content),
            id = row.id,
        )
    }

    fn marked_title(&self, row: &FoundRow) -> String {
        if row.title.is_empty() {
            return escape(display_title(&row.title, self.lang));
        }
        ui::mark(&row.title, &self.results.terms.title)
    }

    fn older(&self) -> String {
        let Some(cursor) = &self.results.older else {
            return String::new();
        };
        let href = self.input.url(&[("before", cursor)]);
        format!(
            r#"<nav aria-label="{}"><a href="{}">{}</a></nav>"#,
            PAGES.get(self.lang),
            escape(&href),
            OLDER.get(self.lang)
        )
    }
}

fn hidden_field(name: &str, value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    format!(
        r#"<input type="hidden" name="{name}" value="{}">"#,
        escape(value)
    )
}

fn state_button(read: bool, lang: Lang) -> String {
    let (value, label) = if read {
        ("read", MARK_AS_READ)
    } else {
        ("unread", MARK_AS_UNREAD)
    };
    format!(
        r#"<button type="submit" name="as" value="{value}">{}</button>"#,
        label.get(lang)
    )
}

fn meta_link(href: &str, label: &str) -> String {
    format!(r#"<a class="meta" href="{}">{label}</a>"#, escape(href))
}

fn excerpt(text: &str, terms: &[String]) -> String {
    let Some((start, end)) = first_match(text, terms) else {
        return String::new();
    };
    let from = text[..start]
        .char_indices()
        .rev()
        .nth(EXCERPT_BEFORE - 1)
        .map_or(0, |(index, _)| index);
    let to = text[end..]
        .char_indices()
        .nth(EXCERPT_AFTER)
        .map_or(text.len(), |(index, _)| end + index);
    let leading = if from > 0 { CUT } else { "" };
    let trailing = if to < text.len() { CUT } else { "" };
    format!(
        "<p>{leading}{}{trailing}</p>",
        ui::mark(&text[from..to], terms)
    )
}

fn first_match(text: &str, terms: &[String]) -> Option<(usize, usize)> {
    let folded = text.to_ascii_lowercase();
    terms
        .iter()
        .filter_map(|term| folded.find(term).map(|start| (start, start + term.len())))
        .min_by_key(|&(start, end)| (start, usize::MAX - end))
}

pub fn confirm_page(viewer: Viewer, view: &ConfirmView) -> Html<String> {
    let lang = viewer.lang;
    let (heading, question, note) = if view.read {
        (ALL_AS_READ, QUESTION_READ, LEAVES_HOME)
    } else {
        (ALL_AS_UNREAD, QUESTION_UNREAD, MAY_RETURN_HOME)
    };
    let heading = heading.get(lang);
    let question = numbered(question, view.count, lang).replace("{q}", &escape(&view.input.q));
    let back = view.input.url(&[("pick", "all")]);
    let body = format!(
        r#"<h1>{heading}</h1><p>{question}</p>{}<p>{}</p><form method="post" action="/search/mark">{}{}{}</form><p><a href="{}">{}</a></p>"#,
        sources(&view.sites, lang),
        note.get(lang),
        view.input.hidden_fields(),
        hidden_field("through", &view.through.to_string()),
        state_button(view.read, lang),
        escape(&back),
        BACK.get(lang),
    );
    html::page(heading, SEARCH_PATH, viewer, &body)
}

fn sources(sites: &[SiteCount], lang: Lang) -> String {
    if sites.len() < 2 {
        return String::new();
    }
    let named: String = sites
        .iter()
        .take(NAMED_SITES)
        .map(|site| {
            format!(
                r#"<li><span>{}</span><span class="meta">{}</span></li>"#,
                escape(&site.name),
                numbered(SITE_ARTICLES, site.count, lang)
            )
        })
        .collect();
    let rest = sites.len().saturating_sub(NAMED_SITES);
    let more = if rest > 0 {
        format!(
            r#"<li class="muted">{}</li>"#,
            numbered(MORE_SITES, rest, lang)
        )
    } else {
        String::new()
    };
    format!(
        r#"<p>{}</p><ul class="list">{named}{more}</ul>"#,
        numbered(SITES, sites.len(), lang)
    )
}
