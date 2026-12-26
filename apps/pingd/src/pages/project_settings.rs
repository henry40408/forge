use super::home::PROJECT_NAME;
use super::project::{Tab, tabs};
use super::{Field, Rejected, autofocus, field, fill, split, status_note};
use crate::html;
use crate::store::projects::Project;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const RENAME: Text = Text {
    en: "Rename",
    zh: "更改名稱",
};
pub const DELETE_PROJECT: Text = Text {
    en: "Delete project",
    zh: "刪除專案",
};
const DELETE_WARNING: Text = Text {
    en: "Its checks, history and channels are deleted too, and its report addresses stop working at once.",
    zh: "檢查、紀錄和通知管道會一起刪除，回報網址立即失效。",
};
const RENAMED: Text = Text {
    en: r#"Renamed to "{}"."#,
    zh: "名稱已改為「{}」。",
};

pub struct ProjectSettingsView {
    pub project: Project,
    pub renamed: bool,
    pub rejected: Option<Rejected>,
}

pub fn project_settings_page(viewer: Viewer, view: &ProjectSettingsView) -> Html<String> {
    let lang = viewer.lang;
    let project = &view.project;
    let renamed = view
        .renamed
        .then(|| fill(RENAMED, lang, &[&escape(&project.name)]));
    let body = format!(
        "<h1>{}</h1>{}{}{}{}",
        escape(&project.name),
        status_note(renamed.as_deref()),
        tabs(project.id, Tab::Settings, lang),
        split(RENAME.get(lang), &rename_form(view, lang)),
        split(DELETE_PROJECT.get(lang), &delete_form(project.id, lang)),
    );
    html::page(&project.name, "", viewer, &body)
}

fn rename_form(view: &ProjectSettingsView, lang: Lang) -> String {
    let name = field(&Field {
        label: PROJECT_NAME.get(lang),
        name: "name",
        value: view
            .rejected
            .as_ref()
            .map_or(&view.project.name, |rejected| &rejected.typed),
        help: "",
        extra: &format!(
            r#"required maxlength="80"{}"#,
            autofocus(view.rejected.is_some())
        ),
        error: view
            .rejected
            .as_ref()
            .and_then(|rejected| rejected.error_on("name", lang)),
    });
    format!(
        r#"<form method="post" action="/projects/{}/rename">{name}<button type="submit">{}</button></form>"#,
        view.project.id,
        RENAME.get(lang)
    )
}

fn delete_form(project: i64, lang: Lang) -> String {
    format!(
        r#"<p>{}</p><form method="get" action="/projects/{project}/delete"><button type="submit">{}</button></form>"#,
        DELETE_WARNING.get(lang),
        DELETE_PROJECT.get(lang)
    )
}
