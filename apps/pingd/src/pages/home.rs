use super::status::{NEW, state_mark};
use super::{
    Field, Rejected, autofocus, counted, field, fill, refresh_on_return, rejection, status_note,
};
use crate::html;
use crate::store::projects::{Health, Overview};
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
const UNDELIVERED: (Text, Text) = (
    Text {
        en: ", {} notification not delivered",
        zh: "，{} 則通知沒有送達",
    },
    Text {
        en: ", {} notifications not delivered",
        zh: "，{} 則通知沒有送達",
    },
);
const CHANNEL_PROBLEM: Text = Text {
    en: ", a channel has a problem",
    zh: "，通知管道有問題",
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
    let title = PROJECTS.get(lang);
    let deleted = status_note(view.deleted.then(|| DELETED.get(lang)));
    let body = format!(
        "<h1>{title}</h1>{deleted}{}<h2>{}</h2>{}{}",
        project_list(view, lang),
        ADD.get(lang),
        rejection(view.rejected.as_ref(), lang),
        add_form(view.rejected.as_ref(), lang),
    );
    html::page(title, "/", viewer, &body)
}

fn project_list(view: &HomeView, lang: Lang) -> String {
    let refresh = refresh_on_return(view.rejected.is_some());
    if view.projects.is_empty() {
        return format!("<p{refresh}>{}</p>", EMPTY.get(lang));
    }
    let rows: String = view
        .projects
        .iter()
        .map(|overview| project_row(overview, lang))
        .collect();
    format!(r#"<ul class="list cells"{refresh}>{rows}</ul>"#)
}

fn project_row(overview: &Overview, lang: Lang) -> String {
    format!(
        r#"<li><div><a href="/projects/{}">{}</a></div><div class="meta">{}{}{}</div></li>"#,
        overview.project.id,
        escape(&overview.project.name),
        summary(overview.health, lang),
        counted(overview.checks, CHECKS, lang),
        delivery_trouble(overview, lang),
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

fn delivery_trouble(overview: &Overview, lang: Lang) -> String {
    if !overview.has_problem {
        return String::new();
    }
    if overview.undelivered > 0 {
        return counted(overview.undelivered, UNDELIVERED, lang);
    }
    CHANNEL_PROBLEM.get(lang).to_owned()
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
