use super::check::DELETE_CHECK;
use super::project_settings::DELETE_PROJECT;
use super::{SENTENCE_GAP, back_link, counted, fill};
use crate::html;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape};

const QUESTION: Text = Text {
    en: r#"Delete "<strong>{}</strong>"?"#,
    zh: "刪除「<strong>{}</strong>」？",
};
const PROJECT_LOSS: Text = Text {
    en: "Its {}, all history, and {} are deleted too.",
    zh: "裡面的 {}、所有紀錄和 {}會一起刪除。",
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
const CHANNELS: (Text, Text) = (
    Text {
        en: "{} channel",
        zh: "{} 個通知管道",
    },
    Text {
        en: "{} channels",
        zh: "{} 個通知管道",
    },
);
const CHECK_LOSS: Text = Text {
    en: "Its history is deleted too, and its report address stops working at once.",
    zh: "紀錄會一起刪除，回報網址立即失效。",
};

pub enum Doomed {
    Project {
        id: i64,
        name: String,
        checks: i64,
        channels: i64,
    },
    Check {
        id: i64,
        name: String,
    },
}

struct Confirmation<'a> {
    title: Text,
    name: &'a str,
    loss: String,
    path: String,
    back: String,
}

pub fn confirm_page(viewer: Viewer, doomed: &Doomed) -> Html<String> {
    let lang = viewer.lang;
    let confirmation = confirmation(doomed, lang);
    let title = confirmation.title.get(lang);
    let body = format!(
        r#"<h1>{title}</h1><p>{}{}{}</p><form method="post" action="{}/delete"><button type="submit">{title}</button></form>{}"#,
        fill(QUESTION, lang, &[&escape(confirmation.name)]),
        SENTENCE_GAP.get(lang),
        confirmation.loss,
        confirmation.path,
        back_link(&confirmation.back, lang),
    );
    html::page(title, "", viewer, &body)
}

fn confirmation(doomed: &Doomed, lang: Lang) -> Confirmation<'_> {
    match doomed {
        Doomed::Project {
            id,
            name,
            checks,
            channels,
        } => Confirmation {
            title: DELETE_PROJECT,
            name,
            loss: fill(
                PROJECT_LOSS,
                lang,
                &[
                    &counted(*checks, CHECKS, lang),
                    &counted(*channels, CHANNELS, lang),
                ],
            ),
            path: format!("/projects/{id}"),
            back: format!("/projects/{id}/settings"),
        },
        Doomed::Check { id, name } => Confirmation {
            title: DELETE_CHECK,
            name,
            loss: CHECK_LOSS.get(lang).to_owned(),
            path: format!("/checks/{id}"),
            back: format!("/checks/{id}"),
        },
    }
}
