use super::status::{NEW, NORMAL, PAUSED, check_state, state_mark};
use super::{
    Field, Rejected, alert, autofocus, channels_alert, counted, field, fill, refresh_on_return,
    rejection, split, status_note,
};
use crate::html;
use crate::store::projects::{BadCheck, Health, Overview, Project, Tally};
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const PROJECTS: Text = Text {
    en: "Projects",
    zh: "專案",
};
pub const TOO_MANY: Text = Text {
    en: "At most 20 projects.",
    zh: "最多 20 個專案。",
};
const EMPTY: Text = Text {
    en: "No projects yet. Add one, then add your scheduled jobs to it.",
    zh: "還沒有專案。先新增一個，再把排程工作加進去。",
};
const ADD: Text = Text {
    en: "Add project",
    zh: "新增專案",
};
pub const PROJECT_NAME: Text = Text {
    en: "Project name",
    zh: "專案名稱",
};
const PLACEHOLDER: Text = Text {
    en: "Home NAS",
    zh: "家裡的 NAS",
};
const FIGURE_WITH_PROBLEMS: Text = Text {
    en: "With problems",
    zh: "有問題",
};
const NEEDS_ATTENTION: Text = Text {
    en: "Needs attention",
    zh: "需要處理",
};
const WITH_PROBLEMS: Text = Text {
    en: "{} with problems",
    zh: "{} 個有問題",
};
const ALL_NORMAL: Text = Text {
    en: "All normal",
    zh: "全部正常",
};
const ALL_PAUSED: Text = Text {
    en: "All paused",
    zh: "全部暫停",
};
const NO_CHECKS: Text = Text {
    en: "No checks yet",
    zh: "還沒有檢查",
};
const CHECKS: (Text, Text) = (
    Text {
        en: "{} check",
        zh: "{} 個檢查",
    },
    Text {
        en: "{} checks",
        zh: "{} 個檢查",
    },
);
const NOT_DELIVERED: (Text, Text) = (
    Text {
        en: "{}: {} notification was not delivered.",
        zh: "「{}」有 {} 則通知沒有送達。",
    },
    Text {
        en: "{}: {} notifications were not delivered.",
        zh: "「{}」有 {} 則通知沒有送達。",
    },
);
const CANNOT_SEND: Text = Text {
    en: "{}: a channel cannot send notifications.",
    zh: "「{}」有通知管道送不出通知。",
};
const CHANNEL_PROBLEMS: Text = Text {
    en: "{} projects have a channel problem: {}",
    zh: "{} 個專案的通知管道有問題：{}",
};
const NAME_SEPARATOR: Text = Text {
    en: ", ", zh: "、"
};
const DELETED: Text = Text {
    en: "Project deleted.",
    zh: "已刪除專案。",
};

pub struct HomeView {
    pub projects: Vec<Overview>,
    pub deleted: bool,
    pub rejected: Option<Rejected>,
}

pub fn home_page(viewer: Viewer, view: &HomeView) -> Html<String> {
    let lang = viewer.lang;
    let title = html::OVERVIEW.get(lang);
    let deleted = status_note(view.deleted.then(|| DELETED.get(lang)));
    let body = format!(
        "<h1>{title}</h1>{deleted}{}<h2>{}</h2>{}{}",
        overview_sections(view, lang),
        ADD.get(lang),
        rejection(view.rejected.as_ref(), lang),
        add_form(view.rejected.as_ref(), lang),
    );
    html::page(title, "/", viewer, &body)
}

fn overview_sections(view: &HomeView, lang: Lang) -> String {
    let refresh = refresh_on_return(view.rejected.is_some());
    if view.projects.is_empty() {
        return format!("<p{refresh}>{}</p>", EMPTY.get(lang));
    }
    format!(
        "{}{}{}{}",
        delivery_alert(&view.projects, lang),
        figures(&view.projects, lang),
        needs_attention(&view.projects, lang),
        project_list(&view.projects, refresh, lang),
    )
}

fn delivery_alert(projects: &[Overview], lang: Lang) -> String {
    let troubled: Vec<&Overview> = projects
        .iter()
        .filter(|overview| overview.has_problem)
        .collect();
    match troubled.as_slice() {
        [] => String::new(),
        [only] => project_alert(only, lang),
        several => projects_alert(several, lang),
    }
}

fn project_alert(overview: &Overview, lang: Lang) -> String {
    let name = escape(&overview.project.name);
    let waiting = overview.undelivered;
    let (one, many) = NOT_DELIVERED;
    let text = match waiting {
        0 => CANNOT_SEND,
        1 => one,
        _ => many,
    };
    let message = fill(text, lang, &[&name, &waiting.to_string()]);
    channels_alert(&message, overview.project.id, lang)
}

fn projects_alert(troubled: &[&Overview], lang: Lang) -> String {
    let links: Vec<String> = troubled
        .iter()
        .map(|overview| project_link(&overview.project, "/channels"))
        .collect();
    let count = troubled.len().to_string();
    let names = links.join(NAME_SEPARATOR.get(lang));
    alert(&fill(CHANNEL_PROBLEMS, lang, &[&count, &names]))
}

fn project_link(project: &Project, page: &str) -> String {
    format!(
        r#"<a href="/projects/{}{page}">{}</a>"#,
        project.id,
        escape(&project.name)
    )
}

fn figures(projects: &[Overview], lang: Lang) -> String {
    let tally = total_tally(projects);
    let items: String = [
        (tally.bad, FIGURE_WITH_PROBLEMS),
        (tally.normal, NORMAL),
        (tally.not_reported, NEW),
        (tally.paused, PAUSED),
    ]
    .iter()
    .map(|(count, label)| figure(*count, label.get(lang)))
    .collect();
    format!(r#"<ul class="numbers">{items}</ul>"#)
}

fn figure(count: i64, label: &str) -> String {
    format!(r#"<li><h2>{count}</h2><p class="meta">{label}</p></li>"#)
}

fn total_tally(projects: &[Overview]) -> Tally {
    projects
        .iter()
        .fold(Tally::default(), |total, overview| Tally {
            bad: total.bad + overview.tally.bad,
            normal: total.normal + overview.tally.normal,
            not_reported: total.not_reported + overview.tally.not_reported,
            paused: total.paused + overview.tally.paused,
        })
}

fn needs_attention(projects: &[Overview], lang: Lang) -> String {
    let rows: String = projects
        .iter()
        .flat_map(|overview| {
            overview
                .bad
                .iter()
                .map(|bad| bad_row(&overview.project, bad, lang))
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let list = format!(r#"<ul class="list cells">{rows}</ul>"#);
    split(NEEDS_ATTENTION.get(lang), &list)
}

fn bad_row(project: &Project, bad: &BadCheck, lang: Lang) -> String {
    format!(
        r#"<li><div><a href="/checks/{}">{}</a><div class="meta">{}</div></div>{}</li>"#,
        bad.check.id,
        escape(&bad.check.name),
        project_link(project, ""),
        check_state(&bad.check.subject, bad.status, lang),
    )
}

fn project_list(projects: &[Overview], refresh: &str, lang: Lang) -> String {
    let rows: String = projects
        .iter()
        .map(|overview| project_row(overview, lang))
        .collect();
    let list = format!(r#"<ul class="list cells"{refresh}>{rows}</ul>"#);
    split(PROJECTS.get(lang), &list)
}

fn project_row(overview: &Overview, lang: Lang) -> String {
    format!(
        r#"<li><div>{}</div><div class="meta">{}{}</div></li>"#,
        project_link(&overview.project, ""),
        summary(overview.health(), lang),
        counted(overview.tally.total(), CHECKS, lang),
    )
}

fn summary(health: Health, lang: Lang) -> String {
    let (text, look) = match health {
        Health::Problems(bad) => (fill(WITH_PROBLEMS, lang, &[&bad.to_string()]), " error"),
        Health::AllPaused => (ALL_PAUSED.get(lang).to_owned(), " muted"),
        Health::Normal => (ALL_NORMAL.get(lang).to_owned(), ""),
        Health::NotReported => (NEW.get(lang).to_owned(), " muted"),
        Health::NoChecks => (NO_CHECKS.get(lang).to_owned(), " muted"),
    };
    state_mark("div", &text, look)
}

fn add_form(rejected: Option<&Rejected>, lang: Lang) -> String {
    let name = field(&Field {
        label: PROJECT_NAME.get(lang),
        name: "name",
        value: rejected.map_or("", |rejected| &rejected.typed),
        help: "",
        extra: &format!(
            r#"required maxlength="80" placeholder="{}"{}"#,
            PLACEHOLDER.get(lang),
            autofocus(rejected.is_some())
        ),
        error: rejected.and_then(|rejected| rejected.error_on("name", lang)),
    });
    format!(
        r#"<form method="post" action="/projects">{name}<button type="submit">{}</button></form>"#,
        ADD.get(lang)
    )
}
