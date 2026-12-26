use super::project::ADD_CHECK;
use super::{Field, alert, autofocus, back_link, field, fill, hidden};
use crate::html;
use auth::Viewer;
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

pub const TOO_MANY: Text = Text {
    en: "At most 100 checks in a project.",
    zh: "一個專案最多 100 個檢查。",
};
const EDIT_TITLE: Text = Text {
    en: r#"Edit "{}""#,
    zh: "修改「{}」",
};
const NAME: Text = Text {
    en: "Name",
    zh: "名稱",
};
const NAME_PLACEHOLDER: Text = Text {
    en: "Nightly backup",
    zh: "每晚備份",
};
const SCHEDULE: Text = Text {
    en: "Schedule",
    zh: "時間表",
};
const FIXED: Text = Text {
    en: "Fixed interval",
    zh: "固定間隔",
};
const EVERY: Text = Text {
    en: "How often",
    zh: "多久一次",
};
const EVERY_HELP: Text = Text {
    en: "Counted from the last time it finished. For example 1 day, 6 hours or 30 minutes.",
    zh: "從上一次完成開始算。例如 1 天、6 小時或 30 分鐘。",
};
const CRON_HELP: Text = Text {
    en: "Minute, hour, day, month, weekday. For example <code>0 3 * * *</code> is every day at 3:00, <code>0 3 * * 1-5</code> is weekdays at 3:00.",
    zh: "分、時、日、月、星期。例如 <code>0 3 * * *</code> 是每天 3:00，<code>0 3 * * 1-5</code> 是平日 3:00。",
};
const ZONE: Text = Text {
    en: "Time zone",
    zh: "時區",
};
const OVERDUE: Text = Text {
    en: "When it is overdue",
    zh: "多久算逾時",
};
const GRACE: Text = Text {
    en: "Grace time",
    zh: "寬限時間",
};
const GRACE_HELP: Text = Text {
    en: "How long to wait after the expected time.",
    zh: "到了預計時間，最多再等多久。",
};
const LIMIT: Text = Text {
    en: "Run limit",
    zh: "執行時限",
};
const LIMIT_HELP: Text = Text {
    en: "How long the job may run after it reports its start. Not used without a start; the grace time must then cover the run.",
    zh: "工作回報開始後，最多可以執行多久。沒有回報開始就不使用，這時寬限時間要包含執行的時間。",
};
const SAVE: Text = Text {
    en: "Save",
    zh: "儲存",
};
const PREVIEW: Text = Text {
    en: "Preview the next 3 times",
    zh: "預覽接下來 3 次",
};
const COMING: Text = Text {
    en: "The next 3 expected times: {}",
    zh: "接下來 3 次預計的時間：{}",
};
const LIST_SEPARATOR: Text = Text {
    en: ", ", zh: "、"
};
const UNREADABLE: Text = Text {
    en: r#"Cannot read the {} "{}". For example 1 day, 6 hours or 30 minutes."#,
    zh: "看不懂{}「{}」。例如 1 天、6 小時或 30 分鐘。",
};
const OUT_OF_RANGE: Text = Text {
    en: "The {} must be between 1 minute and 365 days.",
    zh: "{}最短 1 分鐘，最長 365 天。",
};
const BAD_CRON: Text = Text {
    en: r#"Cannot read the cron "{}". It needs 5 fields: minute, hour, day, month, weekday."#,
    zh: "看不懂 cron「{}」。要有 5 個欄位：分、時、日、月、星期。",
};
const NEVER_MATCHES: Text = Text {
    en: r#"The cron "{}" never matches a date."#,
    zh: "cron「{}」沒有符合的日期。",
};
const BAD_ZONE: Text = Text {
    en: r#"There is no time zone "{}". For example Europe/London."#,
    zh: "沒有時區「{}」。例如 Asia/Taipei。",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Every,
    Cron,
}

impl Kind {
    fn value(self) -> &'static str {
        match self {
            Kind::Every => "every",
            Kind::Cron => "cron",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Duration {
    Every,
    Grace,
    Limit,
}

impl Duration {
    fn field(self) -> &'static str {
        match self {
            Duration::Every => "every",
            Duration::Grace => "grace",
            Duration::Limit => "limit",
        }
    }

    fn name(self) -> Text {
        match self {
            Duration::Every => Text {
                en: "interval",
                zh: "間隔",
            },
            Duration::Grace => Text {
                en: "grace time",
                zh: "寬限時間",
            },
            Duration::Limit => Text {
                en: "run limit",
                zh: "執行時限",
            },
        }
    }
}

pub enum FormError {
    Form(Text),
    Name(Text),
    Unreadable(Duration, String),
    OutOfRange(Duration),
    Cron(String),
    NeverMatches(String),
    Zone(String),
}

impl FormError {
    fn text(&self, lang: Lang) -> String {
        match self {
            FormError::Form(text) | FormError::Name(text) => text.get(lang).to_owned(),
            FormError::Unreadable(duration, typed) => fill(
                UNREADABLE,
                lang,
                &[duration.name().get(lang), &escape(typed)],
            ),
            FormError::OutOfRange(duration) => {
                fill(OUT_OF_RANGE, lang, &[duration.name().get(lang)])
            }
            FormError::Cron(typed) => fill(BAD_CRON, lang, &[&escape(typed)]),
            FormError::NeverMatches(typed) => fill(NEVER_MATCHES, lang, &[&escape(typed)]),
            FormError::Zone(typed) => fill(BAD_ZONE, lang, &[&escape(typed)]),
        }
    }
}

impl FormError {
    fn field(&self) -> Option<&'static str> {
        match self {
            FormError::Form(_) => None,
            FormError::Name(_) => Some("name"),
            FormError::Unreadable(duration, _) | FormError::OutOfRange(duration) => {
                Some(duration.field())
            }
            FormError::Cron(_) | FormError::NeverMatches(_) => Some("cron"),
            FormError::Zone(_) => Some("zone"),
        }
    }
}

pub struct Fields {
    pub name: String,
    pub kind: Kind,
    pub every: String,
    pub cron: String,
    pub zone: String,
    pub grace: String,
    pub limit: String,
}

pub enum Target {
    New { project: i64 },
    Edit { check: i64, name: String },
}

pub struct FormView {
    pub target: Target,
    pub fields: Fields,
    pub errors: Vec<FormError>,
    pub preview: Vec<i64>,
    pub zones: Vec<String>,
}

pub fn check_form_page(viewer: Viewer, view: &FormView) -> Html<String> {
    let lang = viewer.lang;
    let (title, action, back) = match &view.target {
        Target::New { project } => (
            ADD_CHECK.get(lang).to_owned(),
            format!("/projects/{project}/new"),
            format!("/projects/{project}"),
        ),
        Target::Edit { check, name } => (
            fill(EDIT_TITLE, lang, &[name]),
            format!("/checks/{check}/edit"),
            format!("/checks/{check}"),
        ),
    };
    let errors: String = view
        .errors
        .iter()
        .filter(|error| error.field().is_none())
        .map(|error| alert(&error.text(lang)))
        .collect();
    let body = format!(
        "<h1>{}</h1>{errors}{}{}{}",
        escape(&title),
        preview_note(&view.preview, lang),
        form(view, &action, lang),
        back_link(&back, lang),
    );
    html::page(&title, "", viewer, &body)
}

fn checked_field(view: &FormView, lang: Lang, wanted: Field) -> String {
    let message = view
        .errors
        .iter()
        .find(|error| error.field() == Some(wanted.name))
        .map(|error| error.text(lang));
    let is_first = view.errors.iter().find_map(FormError::field) == Some(wanted.name);
    let extra = format!("{}{}", wanted.extra, autofocus(is_first));
    field(&Field {
        extra: &extra,
        error: message.as_deref(),
        ..wanted
    })
}

fn preview_note(preview: &[i64], lang: Lang) -> String {
    if preview.is_empty() {
        return String::new();
    }
    let times: Vec<String> = preview.iter().map(|&at| time_element(at)).collect();
    let listed = times.join(LIST_SEPARATOR.get(lang));
    format!(r#"<p role="status">{}</p>"#, fill(COMING, lang, &[&listed]))
}

fn form(view: &FormView, action: &str, lang: Lang) -> String {
    let fields = &view.fields;
    let save = SAVE.get(lang);
    let name = checked_field(
        view,
        lang,
        Field {
            label: NAME.get(lang),
            name: "name",
            value: &fields.name,
            help: "",
            extra: &format!(
                r#"required maxlength="80" placeholder="{}""#,
                NAME_PLACEHOLDER.get(lang)
            ),
            error: None,
        },
    );
    format!(
        r#"<form method="post" action="{action}"><button type="submit" name="do" value="save" class="visually-hidden" tabindex="-1" aria-hidden="true">{save}</button>{}{name}<h2>{}</h2>{}{}<h2>{}</h2>{}<div class="group"><button type="submit" name="do" value="save">{save}</button><button type="submit" name="do" value="preview" formnovalidate aria-pressed="false">{}</button></div></form>"#,
        hidden("kind", fields.kind.value()),
        SCHEDULE.get(lang),
        kind_switch(fields.kind, lang),
        schedule_fields(view, lang),
        OVERDUE.get(lang),
        overdue_fields(view, lang),
        PREVIEW.get(lang),
    )
}

fn kind_switch(current: Kind, lang: Lang) -> String {
    let buttons: String = [(Kind::Every, FIXED.get(lang)), (Kind::Cron, "cron")]
        .into_iter()
        .map(|(kind, label)| {
            format!(
                r#"<button type="submit" name="switch" value="{}" formnovalidate aria-pressed="{}">{label}</button>"#,
                kind.value(),
                kind == current
            )
        })
        .collect();
    format!(
        r#"<fieldset class="group"><legend class="visually-hidden">{}</legend>{buttons}</fieldset>"#,
        SCHEDULE.get(lang)
    )
}

fn schedule_fields(view: &FormView, lang: Lang) -> String {
    let fields = &view.fields;
    if fields.kind == Kind::Every {
        let every = checked_field(
            view,
            lang,
            Field {
                label: EVERY.get(lang),
                name: "every",
                value: &fields.every,
                help: EVERY_HELP.get(lang),
                extra: "required",
                error: None,
            },
        );
        return format!(
            "{every}{}{}",
            hidden("cron", &fields.cron),
            hidden("zone", &fields.zone)
        );
    }
    let cron = checked_field(
        view,
        lang,
        Field {
            label: "Cron",
            name: "cron",
            value: &fields.cron,
            help: CRON_HELP.get(lang),
            extra: r#"required autocapitalize="off" autocorrect="off" spellcheck="false""#,
            error: None,
        },
    );
    let zone = checked_field(
        view,
        lang,
        Field {
            label: ZONE.get(lang),
            name: "zone",
            value: &fields.zone,
            help: "",
            extra: r#"required list="zones" autocapitalize="off""#,
            error: None,
        },
    );
    let zones: String = view
        .zones
        .iter()
        .map(|zone| format!("<option>{}</option>", escape(zone)))
        .collect();
    format!(
        r#"{cron}{zone}{}<datalist id="zones">{zones}</datalist>"#,
        hidden("every", &fields.every)
    )
}

fn overdue_fields(view: &FormView, lang: Lang) -> String {
    let fields = &view.fields;
    let grace = checked_field(
        view,
        lang,
        Field {
            label: GRACE.get(lang),
            name: "grace",
            value: &fields.grace,
            help: GRACE_HELP.get(lang),
            extra: "required",
            error: None,
        },
    );
    let limit = checked_field(
        view,
        lang,
        Field {
            label: LIMIT.get(lang),
            name: "limit",
            value: &fields.limit,
            help: LIMIT_HELP.get(lang),
            extra: "required",
            error: None,
        },
    );
    format!("{grace}{limit}")
}
