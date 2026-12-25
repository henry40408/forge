use crate::authz::{AdminAction, Reauth, Refusal, TargetContext, Verdict};
use crate::pages::{error_paragraph, labeled_input, value_attribute};
use crate::users::User;
use crate::{PageShell, Viewer, authz};
use axum::response::Html;
use ui::{Lang, Text, escape, time_element};

pub(crate) const USERS_PATH: &str = "/account/users";
pub(crate) const WRONG_ADMIN_PASSWORD: Text = Text {
    en: "Wrong password",
    zh: "你的密碼錯誤",
};
pub(crate) const NAME_REQUIRED: Text = Text {
    en: "Enter a username",
    zh: "請輸入使用者名稱",
};
pub(crate) const NAME_TAKEN: Text = Text {
    en: "This username is taken",
    zh: "這個使用者名稱已經有人使用",
};
const USERS_TITLE: Text = Text {
    en: "Users",
    zh: "使用者",
};
const NEW_USER_TITLE: Text = Text {
    en: "Add user",
    zh: "新增使用者",
};
const FORBIDDEN_TITLE: Text = Text {
    en: "Not allowed",
    zh: "沒有權限",
};
const BACK_TO_USERS: Text = Text {
    en: "Back to users",
    zh: "回到使用者列表",
};
const BACK_TO_HOME: Text = Text {
    en: "Back to home",
    zh: "回到首頁",
};
const ONLY_ADMINS_MANAGE_USERS: Text = Text {
    en: "Only admins can manage users.",
    zh: "只有 admin 可以管理使用者。",
};
const NO_PASSWORD: Text = Text {
    en: "No password",
    zh: "沒有密碼",
};
const TEMP_PASSWORD_EXPIRED: Text = Text {
    en: "Temporary password expired",
    zh: "臨時密碼已失效",
};
const AWAITING_NEW_PASSWORD: Text = Text {
    en: "Has to set a new password",
    zh: "等待設定新密碼",
};
const ROLE_USER: Text = Text {
    en: "User",
    zh: "一般使用者",
};
const ROLE_DISABLED: Text = Text {
    en: "Disabled",
    zh: "已停用",
};
const ROLE_YOU: Text = Text {
    en: "You",
    zh: "你",
};
const YOUR_PASSWORD: Text = Text {
    en: "Your password",
    zh: "你的密碼",
};
const REAUTH_HINT: Text = Text {
    en: "Enter your password again to confirm it is you.",
    zh: "為了確認是你本人，請再輸入一次你的密碼。",
};
const PROXY_REAUTH: Text = Text {
    en: "The proxy confirms who you are.",
    zh: "確認身分由 proxy 負責。",
};
const USERNAME_LABEL: Text = Text {
    en: "Username",
    zh: "使用者名稱",
};
const ONE_TIME_NOTE: Text = Text {
    en: "The app creates a one-time temporary password and shows it to you once.",
    zh: "app 會產生一次性的臨時密碼，只顯示給你看一次。",
};
const USER_ADDED_TITLE: Text = Text {
    en: "User added",
    zh: "已新增使用者",
};
const PASSWORD_RESET_TITLE: Text = Text {
    en: "Password reset",
    zh: "已重設密碼",
};
const TEMP_PASSWORD_HEADING: Text = Text {
    en: "Temporary password",
    zh: "臨時密碼",
};
const RESET_PASSWORD: Text = Text {
    en: "Reset password",
    zh: "重設密碼",
};
const CREATE_TEMP_PASSWORD: Text = Text {
    en: "Create temporary password",
    zh: "產生臨時密碼",
};
const MAKE_ADMIN: Text = Text {
    en: "Make admin",
    zh: "設為 admin",
};
const REMOVE_ADMIN: Text = Text {
    en: "Remove admin role",
    zh: "取消 admin 身分",
};
const DISABLE_USER: Text = Text {
    en: "Disable user",
    zh: "停用使用者",
};
const ENABLE_USER: Text = Text {
    en: "Enable user",
    zh: "恢復使用者",
};
const SELF_DEMOTE_TEXT: Text = Text {
    en: "You will no longer manage users and will return to the home page.",
    zh: "取消後，你將不能再管理使用者，並回到首頁。",
};
const SELF_LAST_ADMIN_TEXT: Text = Text {
    en: "You are the only admin and must stay one.",
    zh: "你是唯一的 admin。只剩一個 admin 時，不能取消。",
};
const LAST_ADMIN_TEXT: Text = Text {
    en: "The only admin must stay one.",
    zh: "只剩一個 admin 時，不能取消。",
};
const NO_OTHER_ADMIN_TEXT: Text = Text {
    en: "No other admin has a password. You are the only admin who can sign in and must stay one.",
    zh: "其他 admin 都沒有密碼，不能登入。你是唯一能登入的 admin，不能取消。",
};
const OWN_PASSWORD_NOTE: Text = Text {
    en: r#"To change your own password, go to <a href="/account">Account</a>."#,
    zh: r#"要更改自己的密碼，請到<a href="/account">帳號</a>。"#,
};
const SECTION_ORDER: [AdminAction; 5] = [
    AdminAction::Reset,
    AdminAction::Promote,
    AdminAction::Demote,
    AdminAction::Disable,
    AdminAction::Enable,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Done {
    Promoted,
    Demoted,
    Disabled,
    Enabled,
}

impl Done {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "promoted" => Some(Self::Promoted),
            "demoted" => Some(Self::Demoted),
            "disabled" => Some(Self::Disabled),
            "enabled" => Some(Self::Enabled),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Promoted => "promoted",
            Self::Demoted => "demoted",
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
        }
    }

    fn message(self, name: &str, reauth: Reauth, lang: Lang) -> String {
        match (self, reauth, lang) {
            (Self::Promoted, _, Lang::En) => format!("{name} is now an admin."),
            (Self::Promoted, _, Lang::ZhHant) => format!("已把 {name} 設為 admin。"),
            (Self::Demoted, _, Lang::En) => format!("{name} is no longer an admin."),
            (Self::Demoted, _, Lang::ZhHant) => format!("已取消 {name} 的 admin 身分。"),
            (Self::Disabled, Reauth::Password, Lang::En) => {
                format!("{name} is disabled and signed out on all devices.")
            }
            (Self::Disabled, Reauth::Password, Lang::ZhHant) => {
                format!("已停用 {name}，{name} 的所有裝置都已登出。")
            }
            (Self::Disabled, Reauth::Proxy, Lang::En) => format!("{name} is disabled."),
            (Self::Disabled, Reauth::Proxy, Lang::ZhHant) => format!("已停用 {name}。"),
            (Self::Enabled, _, Lang::En) => {
                format!("{name} is enabled and can sign in again.")
            }
            (Self::Enabled, _, Lang::ZhHant) => format!("已恢復 {name}，{name} 可以再登入。"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TempKind {
    Created,
    Reset,
    ResetPasswordless,
}

#[derive(Clone, Copy)]
pub(crate) struct PageContext {
    pub shell: PageShell,
    pub viewer: Viewer,
    pub reauth: Reauth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdicts {
    reset: Verdict,
    promote: Verdict,
    demote: Verdict,
    disable: Verdict,
    enable: Verdict,
}

impl Verdicts {
    pub(crate) fn of(context: &TargetContext) -> Self {
        Self {
            reset: authz::verdict(AdminAction::Reset, context),
            promote: authz::verdict(AdminAction::Promote, context),
            demote: authz::verdict(AdminAction::Demote, context),
            disable: authz::verdict(AdminAction::Disable, context),
            enable: authz::verdict(AdminAction::Enable, context),
        }
    }

    pub(crate) fn get(&self, action: AdminAction) -> Verdict {
        match action {
            AdminAction::Reset => self.reset,
            AdminAction::Promote => self.promote,
            AdminAction::Demote => self.demote,
            AdminAction::Disable => self.disable,
            AdminAction::Enable => self.enable,
        }
    }

    pub(crate) fn with(mut self, action: AdminAction, verdict: Verdict) -> Self {
        match action {
            AdminAction::Reset => self.reset = verdict,
            AdminAction::Promote => self.promote = verdict,
            AdminAction::Demote => self.demote = verdict,
            AdminAction::Disable => self.disable = verdict,
            AdminAction::Enable => self.enable = verdict,
        }
        self
    }
}

pub(crate) struct SectionAlert<'a> {
    pub action: AdminAction,
    pub message: &'a str,
}

pub(crate) struct UsersView<'a> {
    pub page: PageContext,
    pub users: &'a [User],
    pub admin_id: i64,
    pub now: i64,
}

pub(crate) struct NewUserView<'a> {
    pub page: PageContext,
    pub name: &'a str,
    pub alert: Option<&'a str>,
}

pub(crate) struct UserView<'a> {
    pub page: PageContext,
    pub admin: &'a User,
    pub target: &'a User,
    pub verdicts: Verdicts,
    pub status: Option<Done>,
    pub alert: Option<SectionAlert<'a>>,
    pub now: i64,
}

pub(crate) struct TempPasswordView<'a> {
    pub page: PageContext,
    pub kind: TempKind,
    pub name: &'a str,
    pub temp: &'a str,
    pub expires_at: i64,
}

pub(crate) fn refusal_alert(refusal: Refusal, name: &str, lang: Lang) -> String {
    let text = match refusal {
        Refusal::LastAdmin => Text {
            en: "This is the only admin and must stay one.",
            zh: "只剩一個 admin，不能取消。",
        },
        Refusal::NoOtherAdminCanSignIn => Text {
            en: "No other admin can sign in, so this one must stay.",
            zh: "其他 admin 都不能登入，不能取消。",
        },
        Refusal::TargetIsAdmin => return target_is_admin_alert(name, lang),
        Refusal::TargetDisabled => return target_disabled_alert(name, lang),
    };
    text.get(lang).to_owned()
}

fn target_is_admin_alert(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => {
            format!("An admin cannot be disabled. To disable {name}, remove the admin role first.")
        }
        Lang::ZhHant => format!("不能停用 admin。要停用 {name}，請先取消 admin 身分。"),
    }
}

fn target_disabled_alert(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!("To make {name} an admin, enable {name} first."),
        Lang::ZhHant => format!("要把 {name} 設為 admin，請先恢復 {name}。"),
    }
}

fn admin_shell(page: &PageContext, title: &str, body: &str) -> Html<String> {
    (page.shell)(title, USERS_PATH, page.viewer, body)
}

fn status_paragraph(message: Option<String>) -> String {
    message.map_or_else(String::new, |message| {
        format!(r#"<p role="status">{message}</p>"#)
    })
}

fn back_link(lang: Lang) -> String {
    format!(r#"<a href="{USERS_PATH}">{}</a>"#, BACK_TO_USERS.get(lang))
}

fn password_status(user: &User, now: i64, lang: Lang) -> Option<String> {
    if !user.has_password() {
        return Some(NO_PASSWORD.get(lang).to_owned());
    }
    if !user.must_change_password {
        return None;
    }
    match user.temp_password_expires_at {
        Some(expires_at) if expires_at > now => Some(valid_until_text(expires_at, lang)),
        Some(_) => Some(TEMP_PASSWORD_EXPIRED.get(lang).to_owned()),
        None => Some(AWAITING_NEW_PASSWORD.get(lang).to_owned()),
    }
}

fn valid_until_text(expires_at: i64, lang: Lang) -> String {
    let time = time_element(expires_at);
    match lang {
        Lang::En => format!("Temporary password valid until {time}"),
        Lang::ZhHant => format!("臨時密碼有效至 {time}"),
    }
}

fn shown_password_status(user: &User, view: &PageContext, now: i64) -> Option<String> {
    match view.reauth {
        Reauth::Password => password_status(user, now, view.viewer.lang),
        Reauth::Proxy => None,
    }
}

fn role_labels(user: &User, is_self: bool, lang: Lang) -> Vec<&'static str> {
    [
        (authz::is_admin(user), "admin"),
        (user.is_disabled(), ROLE_DISABLED.get(lang)),
        (is_self, ROLE_YOU.get(lang)),
    ]
    .into_iter()
    .filter_map(|(applies, label)| applies.then_some(label))
    .collect()
}

fn user_row(user: &User, view: &UsersView) -> String {
    let labels = role_labels(user, user.id == view.admin_id, view.page.viewer.lang);
    let role = if labels.is_empty() {
        String::new()
    } else {
        format!(r#"<span class="meta">{}</span>"#, labels.join(" · "))
    };
    let status = shown_password_status(user, &view.page, view.now)
        .map_or_else(String::new, |text| {
            format!(r#"<div class="meta">{text}</div>"#)
        });
    format!(
        r#"<li><a href="{USERS_PATH}/{id}"><strong>{name}</strong></a>{role}{status}</li>"#,
        id = user.id,
        name = escape(&user.username),
    )
}

pub(crate) fn users_page(view: &UsersView) -> Html<String> {
    let lang = view.page.viewer.lang;
    let create = if authz::can_create_users(view.page.reauth) {
        format!(
            r#"<p><a href="{USERS_PATH}/new">{}</a></p>"#,
            NEW_USER_TITLE.get(lang)
        )
    } else {
        String::new()
    };
    let rows: String = view.users.iter().map(|user| user_row(user, view)).collect();
    let title = USERS_TITLE.get(lang);
    let body = format!(r#"<h1>{title}</h1>{create}<ul class="list">{rows}</ul>"#);
    admin_shell(&view.page, title, &body)
}

fn reauth_field(reauth: Reauth, field_id: &str, lang: Lang) -> String {
    match reauth {
        Reauth::Password => format!(
            r#"{input}<p class="meta" id="{field_id}">{hint}</p>"#,
            input = labeled_input(
                YOUR_PASSWORD.get(lang),
                &format!(
                    r#"type="password" name="admin_password" autocomplete="current-password" required aria-describedby="{field_id}""#
                ),
            ),
            hint = REAUTH_HINT.get(lang),
        ),
        Reauth::Proxy => format!(r#"<p class="meta">{}</p>"#, PROXY_REAUTH.get(lang)),
    }
}

pub(crate) fn new_user_page(view: &NewUserView) -> Html<String> {
    let lang = view.page.viewer.lang;
    let name_input = labeled_input(
        USERNAME_LABEL.get(lang),
        &format!(
            r#"type="text" name="username" autocomplete="off" required{}"#,
            value_attribute(view.name)
        ),
    );
    let title = NEW_USER_TITLE.get(lang);
    let body = format!(
        r#"<h1>{title}</h1>{alert}<form method="post" action="{USERS_PATH}">{name_input}{reauth}<p class="meta">{note}</p><button type="submit">{title}</button></form><p>{back}</p>"#,
        alert = error_paragraph(view.alert),
        reauth = reauth_field(view.page.reauth, "reauth-create", lang),
        note = ONE_TIME_NOTE.get(lang),
        back = back_link(lang),
    );
    admin_shell(&view.page, title, &body)
}

fn temp_title(kind: TempKind, lang: Lang) -> &'static str {
    match kind {
        TempKind::Created => USER_ADDED_TITLE.get(lang),
        TempKind::Reset | TempKind::ResetPasswordless => PASSWORD_RESET_TITLE.get(lang),
    }
}

fn temp_status(kind: TempKind, name: &str, lang: Lang) -> String {
    match (kind, lang) {
        (TempKind::Created, Lang::En) => format!("{name} was added."),
        (TempKind::Created, Lang::ZhHant) => format!("已新增 {name}。"),
        (TempKind::Reset, Lang::En) => {
            format!("The password of {name} was reset. {name} is signed out on all devices.")
        }
        (TempKind::Reset, Lang::ZhHant) => {
            format!("已重設 {name} 的密碼，{name} 的所有裝置都已登出。")
        }
        (TempKind::ResetPasswordless, Lang::En) => {
            format!("{name} has a temporary password now.")
        }
        (TempKind::ResetPasswordless, Lang::ZhHant) => format!("已為 {name} 產生臨時密碼。"),
    }
}

fn shown_once_text(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!(
            "It is shown only once and is gone when you leave this page. Give it to {name} in a safe way."
        ),
        Lang::ZhHant => {
            format!("只顯示這一次，離開這個頁面後就看不到了。請用安全的方式交給 {name}。")
        }
    }
}

fn validity_text(name: &str, expires: &str, lang: Lang) -> String {
    match lang {
        Lang::En => {
            format!("Valid until {expires}, for one sign-in. {name} must then set a new password.")
        }
        Lang::ZhHant => {
            format!("有效至 {expires}，用過一次就失效。{name} 登入後必須先設定自己的密碼。")
        }
    }
}

pub(crate) fn temp_password_page(view: &TempPasswordView) -> Html<String> {
    let lang = view.page.viewer.lang;
    let name = escape(view.name);
    let title = temp_title(view.kind, lang);
    let body = format!(
        r#"<h1>{title}</h1>{status}<section class="split"><h2>{heading}</h2><div><p><code>{temp}</code></p><p>{once}</p><p class="meta">{validity}</p><p>{back}</p></div></section>"#,
        status = status_paragraph(Some(temp_status(view.kind, &name, lang))),
        heading = TEMP_PASSWORD_HEADING.get(lang),
        temp = escape(view.temp),
        once = shown_once_text(&name, lang),
        validity = validity_text(&name, &time_element(view.expires_at), lang),
        back = back_link(lang),
    );
    admin_shell(&view.page, title, &body)
}

pub(crate) fn forbidden_page(shell: PageShell, viewer: Viewer) -> Html<String> {
    let lang = viewer.lang;
    let title = FORBIDDEN_TITLE.get(lang);
    let body = format!(
        r#"<h1>{title}</h1><p>{}</p><p><a href="/">{}</a></p>"#,
        ONLY_ADMINS_MANAGE_USERS.get(lang),
        BACK_TO_HOME.get(lang),
    );
    shell(title, "", viewer, &body)
}

struct SectionLabels {
    heading: Text,
    button: Text,
    path: &'static str,
    field_id: &'static str,
}

fn labels_of(action: AdminAction) -> SectionLabels {
    let (heading, button, path, field_id) = match action {
        AdminAction::Reset => (
            RESET_PASSWORD,
            CREATE_TEMP_PASSWORD,
            "password",
            "reauth-reset",
        ),
        AdminAction::Promote => (MAKE_ADMIN, MAKE_ADMIN, "promote", "reauth-promote"),
        AdminAction::Demote => (REMOVE_ADMIN, REMOVE_ADMIN, "demote", "reauth-demote"),
        AdminAction::Disable => (DISABLE_USER, DISABLE_USER, "disable", "reauth-disable"),
        AdminAction::Enable => (ENABLE_USER, ENABLE_USER, "enable", "reauth-enable"),
    };
    SectionLabels {
        heading,
        button,
        path,
        field_id,
    }
}

fn is_self(view: &UserView) -> bool {
    view.admin.id == view.target.id
}

fn reset_text(view: &UserView, name: &str) -> String {
    let lang = view.page.viewer.lang;
    let kept = if view.target.is_disabled() {
        reset_kept_text(name, lang)
    } else {
        String::new()
    };
    let sentence = if view.target.has_password() {
        reset_sentence(name, lang)
    } else {
        no_password_reset_sentence(name, lang)
    };
    format!("{sentence}{kept}")
}

fn reset_kept_text(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!(" A reset does not enable {name}."),
        Lang::ZhHant => format!("重設不會恢復 {name}。"),
    }
}

fn reset_sentence(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!(
            "Create a new temporary password for {name}. It signs {name} out on all devices, and the old password stops working."
        ),
        Lang::ZhHant => {
            format!("產生新的臨時密碼給 {name}。{name} 的所有裝置會立即登出，原本的密碼也會失效。")
        }
    }
}

fn no_password_reset_sentence(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => {
            format!("{name} has no password. With a temporary password, {name} can sign in.")
        }
        Lang::ZhHant => format!("{name} 沒有密碼。產生臨時密碼後，{name} 才能用密碼登入。"),
    }
}

fn demote_text(view: &UserView, name: &str) -> String {
    let lang = view.page.viewer.lang;
    if is_self(view) {
        return SELF_DEMOTE_TEXT.get(lang).to_owned();
    }
    match lang {
        Lang::En => format!("{name} will no longer manage users."),
        Lang::ZhHant => format!("{name} 將不能再管理使用者。"),
    }
}

fn enable_text(view: &UserView, name: &str) -> String {
    let lang = view.page.viewer.lang;
    let when = view
        .target
        .disabled_at
        .map_or_else(String::new, time_element);
    match lang {
        Lang::En => format!(
            "{name} was disabled on {when} and cannot sign in. Once enabled, {name} can sign in again."
        ),
        Lang::ZhHant => format!("{name} 在 {when} 被停用，不能登入。恢復後，{name} 可以再登入。"),
    }
}

fn promote_sentence(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{name} will be able to manage all users."),
        Lang::ZhHant => format!("{name} 將可以管理所有使用者。"),
    }
}

fn disable_sentence(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!(
            "This signs {name} out on all devices and blocks new sign-ins. The data of {name} is kept, and you can enable {name} later."
        ),
        Lang::ZhHant => format!(
            "停用後，{name} 的所有裝置會立即登出，也不能再登入。{name} 的資料會保留，之後可以恢復。"
        ),
    }
}

fn allowed_text(view: &UserView, action: AdminAction, name: &str) -> String {
    let lang = view.page.viewer.lang;
    match action {
        AdminAction::Reset => reset_text(view, name),
        AdminAction::Promote => promote_sentence(name, lang),
        AdminAction::Demote => demote_text(view, name),
        AdminAction::Disable => disable_sentence(name, lang),
        AdminAction::Enable => enable_text(view, name),
    }
}

fn refused_text(view: &UserView, refusal: Refusal, name: &str) -> String {
    let lang = view.page.viewer.lang;
    match refusal {
        Refusal::LastAdmin if is_self(view) => SELF_LAST_ADMIN_TEXT.get(lang).to_owned(),
        Refusal::LastAdmin => LAST_ADMIN_TEXT.get(lang).to_owned(),
        Refusal::NoOtherAdminCanSignIn => NO_OTHER_ADMIN_TEXT.get(lang).to_owned(),
        Refusal::TargetIsAdmin | Refusal::TargetDisabled => refusal_alert(refusal, name, lang),
    }
}

fn section_text(view: &UserView, action: AdminAction, name: &str) -> Option<String> {
    match view.verdicts.get(action) {
        Verdict::Allowed => Some(allowed_text(view, action, name)),
        Verdict::Refused(refusal) => Some(refused_text(view, refusal, name)),
        Verdict::AlreadyDone | Verdict::NotOffered => None,
    }
}

fn section_form(view: &UserView, action: AdminAction) -> String {
    if view.verdicts.get(action) != Verdict::Allowed {
        return String::new();
    }
    let lang = view.page.viewer.lang;
    let labels = labels_of(action);
    format!(
        r#"<form method="post" action="{USERS_PATH}/{id}/{path}">{field}<button type="submit">{button}</button></form>"#,
        id = view.target.id,
        path = labels.path,
        field = reauth_field(view.page.reauth, labels.field_id, lang),
        button = labels.button.get(lang),
    )
}

fn section_alert(view: &UserView, action: AdminAction) -> String {
    let Some(alert) = view.alert.as_ref().filter(|alert| alert.action == action) else {
        return String::new();
    };
    error_paragraph(Some(alert.message))
}

fn user_section(view: &UserView, action: AdminAction, name: &str) -> String {
    let Some(text) = section_text(view, action, name) else {
        return String::new();
    };
    format!(
        r#"<section class="split"><h2>{heading}</h2><div>{alert}<p>{text}</p>{form}</div></section>"#,
        heading = labels_of(action).heading.get(view.page.viewer.lang),
        alert = section_alert(view, action),
        form = section_form(view, action),
    )
}

fn user_meta(view: &UserView) -> String {
    let lang = view.page.viewer.lang;
    let role = if authz::is_admin(view.target) {
        "admin"
    } else {
        ROLE_USER.get(lang)
    };
    let you = is_self(view).then_some(ROLE_YOU.get(lang).to_owned());
    let disabled = view
        .target
        .is_disabled()
        .then_some(ROLE_DISABLED.get(lang).to_owned());
    let password = shown_password_status(view.target, &view.page, view.now);
    let parts: Vec<String> = [Some(role.to_owned()), you, disabled, password]
        .into_iter()
        .flatten()
        .collect();
    format!(r#"<p class="meta">{}</p>"#, parts.join(" · "))
}

fn own_password_note(view: &UserView) -> String {
    if is_self(view) && view.page.reauth == Reauth::Password {
        return format!("<p>{}</p>", OWN_PASSWORD_NOTE.get(view.page.viewer.lang));
    }
    String::new()
}

pub(crate) fn user_page(view: &UserView) -> Html<String> {
    let name = escape(&view.target.username);
    let sections: String = SECTION_ORDER
        .iter()
        .map(|action| user_section(view, *action, &name))
        .collect();
    let body = format!(
        r#"<h1>{name}</h1>{status}{meta}<p>{back}</p>{note}{sections}"#,
        status = status_paragraph(view.status.map(|done| done.message(
            &name,
            view.page.reauth,
            view.page.viewer.lang
        ))),
        meta = user_meta(view),
        note = own_password_note(view),
        back = back_link(view.page.viewer.lang),
    );
    admin_shell(&view.page, &view.target.username, &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::tests::test_shell;
    use crate::users::OtherAdmins;

    const NOW: i64 = 1_766_200_000;
    const DAY: i64 = 24 * 60 * 60;
    const DISABLED_AT: i64 = NOW - 3_600;
    const TEMP: &str = "k7q2xmd4ra5tw3hp";
    const BACK: &str = r#"<p><a href="/account/users">回到使用者列表</a></p>"#;
    const PROXY_NOTE: &str = r#"<p class="meta">確認身分由 proxy 負責。</p>"#;
    const SELF_NOTE: &str = r#"<p>要更改自己的密碼，請到<a href="/account">帳號</a>。</p>"#;
    const LAST_ADMIN: &str = "只剩一個 admin 時，不能取消。";
    const LAST_ADMIN_SELF: &str = "你是唯一的 admin。只剩一個 admin 時，不能取消。";
    const NO_ADMIN_CAN_SIGN_IN_SELF: &str =
        "其他 admin 都沒有密碼，不能登入。你是唯一能登入的 admin，不能取消。";

    fn reauth_of(forward_auth: bool) -> Reauth {
        if forward_auth {
            return Reauth::Proxy;
        }
        Reauth::Password
    }

    fn rendered(page: Html<String>) -> String {
        ui::assert_contract(&page.0);
        page.0
    }

    fn page_context(forward_auth: bool) -> PageContext {
        PageContext {
            shell: test_shell,
            viewer: Viewer {
                can_log_out: !forward_auth,
                is_admin: true,
                lang: Lang::ZhHant,
            },
            reauth: reauth_of(forward_auth),
        }
    }

    fn users_html(admin: &User, listed: &[User], forward_auth: bool) -> String {
        rendered(users_page(&UsersView {
            page: page_context(forward_auth),
            users: listed,
            admin_id: admin.id,
            now: NOW,
        }))
    }

    fn new_user_html(alert: Option<&str>, username: &str) -> String {
        rendered(new_user_page(&NewUserView {
            page: page_context(false),
            name: username,
            alert,
        }))
    }

    fn temp_html(kind: TempKind, name: &str) -> String {
        rendered(temp_password_page(&TempPasswordView {
            page: page_context(false),
            kind,
            name,
            temp: TEMP,
            expires_at: NOW + DAY,
        }))
    }

    fn forbidden_html(viewer: Viewer) -> String {
        rendered(forbidden_page(test_shell, viewer))
    }

    struct UserCase {
        admin: User,
        target: User,
        forward_auth: bool,
        other_admins: (i64, i64),
        alert: Option<(AdminAction, &'static str)>,
        done: Option<&'static str>,
    }

    fn user_html(case: &UserCase) -> String {
        let context = TargetContext {
            admin: &case.admin,
            target: &case.target,
            other_admins: OtherAdmins {
                total: case.other_admins.0,
                with_password: case.other_admins.1,
            },
            reauth: reauth_of(case.forward_auth),
        };
        let alert = case
            .alert
            .map(|(action, message)| SectionAlert { action, message });
        rendered(user_page(&UserView {
            page: page_context(case.forward_auth),
            admin: &case.admin,
            target: &case.target,
            verdicts: Verdicts::of(&context),
            status: case.done.and_then(Done::from_name),
            alert,
            now: NOW,
        }))
    }

    fn user(id: i64, username: &str) -> User {
        User {
            id,
            username: username.to_owned(),
            password_hash: Some(format!("hash-of-{username}")),
            is_admin: false,
            must_change_password: false,
            temp_password_expires_at: None,
            disabled_at: None,
        }
    }

    fn admin(id: i64, username: &str) -> User {
        User {
            is_admin: true,
            ..user(id, username)
        }
    }

    fn without_password(user: User) -> User {
        User {
            password_hash: None,
            ..user
        }
    }

    fn with_temp(user: User, expires_at: Option<i64>) -> User {
        User {
            must_change_password: true,
            temp_password_expires_at: expires_at,
            ..user
        }
    }

    fn disabled(user: User) -> User {
        User {
            disabled_at: Some(DISABLED_AT),
            ..user
        }
    }

    fn alice() -> User {
        admin(1, "alice")
    }

    fn carol() -> User {
        admin(3, "carol")
    }

    fn dave() -> User {
        with_temp(user(4, "dave"), Some(NOW - 60))
    }

    fn erin() -> User {
        without_password(user(5, "erin"))
    }

    fn case_for(target: User) -> UserCase {
        UserCase {
            admin: alice(),
            target,
            forward_auth: false,
            other_admins: (1, 1),
            alert: None,
            done: None,
        }
    }

    fn proxied(case: UserCase) -> UserCase {
        UserCase {
            forward_auth: true,
            ..case
        }
    }

    fn main_of(html: &str) -> &str {
        let start = html.find("<main>").expect("page has no main") + "<main>".len();
        let end = html.find("</main>").expect("main is not closed");
        &html[start..end]
    }

    fn reauth_block(id: &str) -> String {
        format!(
            r#"<label>你的密碼<input type="password" name="admin_password" autocomplete="current-password" required aria-describedby="{id}"></label><p class="meta" id="{id}">為了確認是你本人，請再輸入一次你的密碼。</p>"#
        )
    }

    struct Kind {
        heading: &'static str,
        path: &'static str,
        button: &'static str,
        reauth_id: &'static str,
    }

    const RESET: Kind = Kind {
        heading: "重設密碼",
        path: "password",
        button: "產生臨時密碼",
        reauth_id: "reauth-reset",
    };
    const PROMOTE: Kind = Kind {
        heading: "設為 admin",
        path: "promote",
        button: "設為 admin",
        reauth_id: "reauth-promote",
    };
    const DEMOTE: Kind = Kind {
        heading: "取消 admin 身分",
        path: "demote",
        button: "取消 admin 身分",
        reauth_id: "reauth-demote",
    };
    const DISABLE: Kind = Kind {
        heading: "停用使用者",
        path: "disable",
        button: "停用使用者",
        reauth_id: "reauth-disable",
    };
    const ENABLE: Kind = Kind {
        heading: "恢復使用者",
        path: "enable",
        button: "恢復使用者",
        reauth_id: "reauth-enable",
    };

    struct Offer<'a> {
        kind: &'static Kind,
        target: i64,
        forward_auth: bool,
        text: &'a str,
        alert: Option<&'a str>,
    }

    fn offered(offer: &Offer) -> String {
        let Kind {
            heading,
            path,
            button,
            reauth_id,
        } = offer.kind;
        let field = if offer.forward_auth {
            PROXY_NOTE.to_owned()
        } else {
            reauth_block(reauth_id)
        };
        let alert = offer.alert.map_or_else(String::new, |message| {
            format!(r#"<p role="alert">{message}</p>"#)
        });
        let target = offer.target;
        let text = offer.text;
        format!(
            r#"<section class="split"><h2>{heading}</h2><div>{alert}<p>{text}</p><form method="post" action="/account/users/{target}/{path}">{field}<button type="submit">{button}</button></form></div></section>"#
        )
    }

    fn refused(heading: &str, text: &str) -> String {
        format!(r#"<section class="split"><h2>{heading}</h2><div><p>{text}</p></div></section>"#)
    }

    fn offer<'a>(kind: &'static Kind, target: &User, text: &'a str) -> Offer<'a> {
        Offer {
            kind,
            target: target.id,
            forward_auth: false,
            text,
            alert: None,
        }
    }

    fn through_proxy(offer: Offer) -> Offer {
        Offer {
            forward_auth: true,
            ..offer
        }
    }

    fn with_alert<'a>(offer: Offer<'a>, message: &'a str) -> Offer<'a> {
        Offer {
            alert: Some(message),
            ..offer
        }
    }

    fn reset_text(name: &str) -> String {
        format!("產生新的臨時密碼給 {name}。{name} 的所有裝置會立即登出，原本的密碼也會失效。")
    }

    fn passwordless_reset_text(name: &str) -> String {
        format!("{name} 沒有密碼。產生臨時密碼後，{name} 才能用密碼登入。")
    }

    fn promote_text(name: &str) -> String {
        format!("{name} 將可以管理所有使用者。")
    }

    fn promote_refused_text(name: &str) -> String {
        format!("要把 {name} 設為 admin，請先恢復 {name}。")
    }

    fn demote_text(name: &str) -> String {
        format!("{name} 將不能再管理使用者。")
    }

    const DEMOTE_SELF_TEXT: &str = "取消後，你將不能再管理使用者，並回到首頁。";

    fn disable_text(name: &str) -> String {
        format!(
            "停用後，{name} 的所有裝置會立即登出，也不能再登入。{name} 的資料會保留，之後可以恢復。"
        )
    }

    fn disable_refused_text(name: &str) -> String {
        format!("不能停用 admin。要停用 {name}，請先取消 admin 身分。")
    }

    fn enable_text(name: &str) -> String {
        let when = ui::time_element(DISABLED_AT);
        format!("{name} 在 {when} 被停用，不能登入。恢復後，{name} 可以再登入。")
    }

    struct Expected<'a> {
        name: &'a str,
        status: Option<&'a str>,
        meta: &'a str,
        sections: Vec<String>,
    }

    fn user_main(expected: &Expected) -> String {
        let Expected {
            name,
            meta,
            sections,
            ..
        } = expected;
        let status = expected.status.map_or_else(String::new, |text| {
            format!(r#"<p role="status">{text}</p>"#)
        });
        let sections = sections.concat();
        format!(r#"<h1>{name}</h1>{status}<p class="meta">{meta}</p>{BACK}{sections}"#)
    }

    fn assert_user_page(case: &UserCase, expected: &Expected) {
        let html = user_html(case);
        assert_eq!(main_of(&html), user_main(expected));
        assert!(html.contains(&format!("<title>{}</title>", expected.name)));
    }

    fn ordinary_sections(target: &User) -> Vec<String> {
        let name = target.username.as_str();
        vec![
            offered(&offer(&RESET, target, &reset_text(name))),
            offered(&offer(&PROMOTE, target, &promote_text(name))),
            offered(&offer(&DISABLE, target, &disable_text(name))),
        ]
    }

    #[test]
    fn an_ordinary_user_page_offers_reset_promote_and_disable() {
        assert_user_page(
            &case_for(dave()),
            &Expected {
                name: "dave",
                status: None,
                meta: "一般使用者 · 臨時密碼已失效",
                sections: ordinary_sections(&dave()),
            },
        );
    }

    #[test]
    fn the_user_page_nav_marks_the_users_link_and_offers_logout_in_password_mode() {
        let html = user_html(&case_for(dave()));
        assert!(html.contains(r#"<a href="/account">帳號</a>"#));
        assert!(html.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
        assert!(html.contains(crate::logout_form(true, Lang::ZhHant)));
    }

    #[test]
    fn a_wrong_admin_password_alert_shows_inside_the_reset_section() {
        let mut case = case_for(dave());
        case.alert = Some((AdminAction::Reset, "你的密碼錯誤"));
        let mut sections = ordinary_sections(&dave());
        let text = reset_text("dave");
        let reset = with_alert(offer(&RESET, &dave(), &text), "你的密碼錯誤");
        sections[0] = offered(&reset);
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: None,
                meta: "一般使用者 · 臨時密碼已失效",
                sections,
            },
        );
    }

    #[test]
    fn a_throttle_alert_shows_inside_the_section_that_was_submitted() {
        let message = "嘗試次數過多，請在 2 分鐘後再試";
        let mut case = case_for(dave());
        case.alert = Some((AdminAction::Disable, message));
        let mut sections = ordinary_sections(&dave());
        let text = disable_text("dave");
        let disable = with_alert(offer(&DISABLE, &dave(), &text), message);
        sections[2] = offered(&disable);
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: None,
                meta: "一般使用者 · 臨時密碼已失效",
                sections,
            },
        );
    }

    #[test]
    fn a_passwordless_user_page_explains_that_a_temp_password_comes_first() {
        let erin = erin();
        let sections = vec![
            offered(&offer(&RESET, &erin, &passwordless_reset_text("erin"))),
            offered(&offer(&PROMOTE, &erin, &promote_text("erin"))),
            offered(&offer(&DISABLE, &erin, &disable_text("erin"))),
        ];
        assert_user_page(
            &case_for(erin),
            &Expected {
                name: "erin",
                status: None,
                meta: "一般使用者 · 沒有密碼",
                sections,
            },
        );
    }

    #[test]
    fn another_admin_page_offers_reset_demote_and_explains_why_it_cannot_be_disabled() {
        let carol = carol();
        let sections = vec![
            offered(&offer(&RESET, &carol, &reset_text("carol"))),
            offered(&offer(&DEMOTE, &carol, &demote_text("carol"))),
            refused("停用使用者", &disable_refused_text("carol")),
        ];
        assert_user_page(
            &case_for(carol),
            &Expected {
                name: "carol",
                status: None,
                meta: "admin",
                sections,
            },
        );
    }

    #[test]
    fn a_just_promoted_user_shows_the_status_and_the_demote_section_instead_of_promote() {
        let promoted = admin(4, "dave");
        let promoted = with_temp(promoted, Some(NOW - 60));
        let mut case = case_for(promoted.clone());
        case.done = Some("promoted");
        let sections = vec![
            offered(&offer(&RESET, &promoted, &reset_text("dave"))),
            offered(&offer(&DEMOTE, &promoted, &demote_text("dave"))),
            refused("停用使用者", &disable_refused_text("dave")),
        ];
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: Some("已把 dave 設為 admin。"),
                meta: "admin · 臨時密碼已失效",
                sections,
            },
        );
    }

    #[test]
    fn a_just_demoted_user_shows_the_status_and_the_promote_section_instead_of_demote() {
        let carol = user(3, "carol");
        let mut case = case_for(carol.clone());
        case.done = Some("demoted");
        assert_user_page(
            &case,
            &Expected {
                name: "carol",
                status: Some("已取消 carol 的 admin 身分。"),
                meta: "一般使用者",
                sections: ordinary_sections(&carol),
            },
        );
    }

    fn disabled_dave() -> User {
        disabled(dave())
    }

    #[test]
    fn a_disabled_user_page_offers_reset_enable_and_explains_why_promote_waits() {
        let target = disabled_dave();
        let mut case = case_for(target.clone());
        case.done = Some("disabled");
        let reset_text = format!("{}重設不會恢復 dave。", reset_text("dave"));
        let sections = vec![
            offered(&offer(&RESET, &target, &reset_text)),
            refused("設為 admin", &promote_refused_text("dave")),
            offered(&offer(&ENABLE, &target, &enable_text("dave"))),
        ];
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: Some("已停用 dave，dave 的所有裝置都已登出。"),
                meta: "一般使用者 · 已停用 · 臨時密碼已失效",
                sections,
            },
        );
    }

    #[test]
    fn a_disabled_user_without_a_password_says_so_in_the_reset_section() {
        let target = disabled(erin());
        let reset_text = format!("{}重設不會恢復 erin。", passwordless_reset_text("erin"));
        let sections = vec![
            offered(&offer(&RESET, &target, &reset_text)),
            refused("設為 admin", &promote_refused_text("erin")),
            offered(&offer(&ENABLE, &target, &enable_text("erin"))),
        ];
        assert_user_page(
            &case_for(target),
            &Expected {
                name: "erin",
                status: None,
                meta: "一般使用者 · 已停用 · 沒有密碼",
                sections,
            },
        );
    }

    #[test]
    fn a_just_enabled_user_shows_the_status_and_the_ordinary_sections() {
        let mut case = case_for(dave());
        case.done = Some("enabled");
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: Some("已恢復 dave，dave 可以再登入。"),
                meta: "一般使用者 · 臨時密碼已失效",
                sections: ordinary_sections(&dave()),
            },
        );
    }

    fn self_case(other_admins: (i64, i64)) -> UserCase {
        UserCase {
            other_admins,
            ..case_for(alice())
        }
    }

    #[test]
    fn the_own_page_points_to_the_account_page_and_offers_only_demote() {
        let sections = vec![
            SELF_NOTE.to_owned(),
            offered(&offer(&DEMOTE, &alice(), DEMOTE_SELF_TEXT)),
        ];
        assert_user_page(
            &self_case((1, 1)),
            &Expected {
                name: "alice",
                status: None,
                meta: "admin · 你",
                sections,
            },
        );
    }

    #[test]
    fn the_only_admin_cannot_demote_self_and_sees_the_reason_without_a_form() {
        let sections = vec![
            SELF_NOTE.to_owned(),
            refused("取消 admin 身分", LAST_ADMIN_SELF),
        ];
        assert_user_page(
            &self_case((0, 0)),
            &Expected {
                name: "alice",
                status: None,
                meta: "admin · 你",
                sections,
            },
        );
    }

    #[test]
    fn an_admin_whose_peers_have_no_password_cannot_demote_self_in_password_mode() {
        let sections = vec![
            SELF_NOTE.to_owned(),
            refused("取消 admin 身分", NO_ADMIN_CAN_SIGN_IN_SELF),
        ];
        assert_user_page(
            &self_case((1, 0)),
            &Expected {
                name: "alice",
                status: None,
                meta: "admin · 你",
                sections,
            },
        );
    }

    #[test]
    fn a_demote_refused_at_write_time_keeps_the_form_and_shows_the_alert() {
        for message in [
            "只剩一個 admin，不能取消。",
            "其他 admin 都不能登入，不能取消。",
        ] {
            let mut case = self_case((1, 1));
            case.alert = Some((AdminAction::Demote, message));
            let demote = with_alert(offer(&DEMOTE, &alice(), DEMOTE_SELF_TEXT), message);
            let sections = vec![SELF_NOTE.to_owned(), offered(&demote)];
            assert_user_page(
                &case,
                &Expected {
                    name: "alice",
                    status: None,
                    meta: "admin · 你",
                    sections,
                },
            );
        }
    }

    #[test]
    fn another_admin_who_is_the_last_one_shows_the_plain_last_admin_text() {
        let carol = carol();
        let mut case = case_for(carol.clone());
        case.other_admins = (0, 0);
        let sections = vec![
            offered(&offer(&RESET, &carol, &reset_text("carol"))),
            refused("取消 admin 身分", LAST_ADMIN),
            refused("停用使用者", &disable_refused_text("carol")),
        ];
        assert_user_page(
            &case,
            &Expected {
                name: "carol",
                status: None,
                meta: "admin",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_user_page_offers_promote_and_disable_without_a_password_field() {
        let dave = dave();
        let sections = vec![
            offered(&through_proxy(offer(
                &PROMOTE,
                &dave,
                &promote_text("dave"),
            ))),
            offered(&through_proxy(offer(
                &DISABLE,
                &dave,
                &disable_text("dave"),
            ))),
        ];
        assert_user_page(
            &proxied(case_for(dave.clone())),
            &Expected {
                name: "dave",
                status: None,
                meta: "一般使用者",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_user_page_has_no_nav_link_to_the_account_and_no_logout() {
        let html = user_html(&proxied(case_for(dave())));
        assert!(!html.contains(r#"href="/account""#));
        assert!(!html.contains("/logout"));
        assert!(html.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
    }

    #[test]
    fn forward_auth_just_promoted_user_shows_demote_and_the_disable_refusal() {
        let promoted = admin(4, "dave");
        let mut case = proxied(case_for(promoted.clone()));
        case.done = Some("promoted");
        let sections = vec![
            offered(&through_proxy(offer(
                &DEMOTE,
                &promoted,
                &demote_text("dave"),
            ))),
            refused("停用使用者", &disable_refused_text("dave")),
        ];
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: Some("已把 dave 設為 admin。"),
                meta: "admin",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_other_admin_page_offers_demote_only() {
        let carol = carol();
        let sections = vec![
            offered(&through_proxy(offer(
                &DEMOTE,
                &carol,
                &demote_text("carol"),
            ))),
            refused("停用使用者", &disable_refused_text("carol")),
        ];
        assert_user_page(
            &proxied(case_for(carol)),
            &Expected {
                name: "carol",
                status: None,
                meta: "admin",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_just_disabled_user_shows_the_short_status_and_offers_enable() {
        let target = disabled_dave();
        let mut case = proxied(case_for(target.clone()));
        case.done = Some("disabled");
        let sections = vec![
            refused("設為 admin", &promote_refused_text("dave")),
            offered(&through_proxy(offer(
                &ENABLE,
                &target,
                &enable_text("dave"),
            ))),
        ];
        assert_user_page(
            &case,
            &Expected {
                name: "dave",
                status: Some("已停用 dave。"),
                meta: "一般使用者 · 已停用",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_own_page_offers_demote_without_the_account_note() {
        let case = proxied(self_case((1, 0)));
        let sections = vec![offered(&through_proxy(offer(
            &DEMOTE,
            &alice(),
            DEMOTE_SELF_TEXT,
        )))];
        assert_user_page(
            &case,
            &Expected {
                name: "alice",
                status: None,
                meta: "admin · 你",
                sections,
            },
        );
    }

    #[test]
    fn forward_auth_user_pages_have_no_password_input_and_no_reset_section() {
        let cases = [
            proxied(case_for(dave())),
            proxied(case_for(erin())),
            proxied(case_for(carol())),
            proxied(case_for(disabled_dave())),
            proxied(self_case((1, 1))),
        ];
        for case in &cases {
            let html = user_html(case);
            let name = &case.target.username;
            assert!(!html.contains(r#"type="password""#), "{name}");
            assert!(!html.contains("admin_password"), "{name}");
            assert!(!html.contains("重設密碼"), "{name}");
            assert!(!html.contains("/password\""), "{name}");
            assert!(html.contains(PROXY_NOTE), "{name}");
        }
    }

    fn describing_ids(html: &str) -> Vec<&str> {
        html.split(r#"aria-describedby=""#)
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect()
    }

    fn element_ids(html: &str) -> Vec<&str> {
        html.split(r#" id=""#)
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect()
    }

    fn assert_reauth_ids_are_unique_and_referenced(html: &str, expected: &[&str]) {
        let described = describing_ids(html);
        let ids = element_ids(html);
        assert_eq!(described, expected);
        for id in expected {
            assert_eq!(ids.iter().filter(|found| *found == id).count(), 1, "{id}");
        }
    }

    #[test]
    fn every_form_on_a_user_page_has_its_own_referenced_reauth_field() {
        let ordinary = user_html(&case_for(dave()));
        let ordinary_ids = ["reauth-reset", "reauth-promote", "reauth-disable"];
        assert_reauth_ids_are_unique_and_referenced(&ordinary, &ordinary_ids);
        let other_admin = user_html(&case_for(carol()));
        assert_reauth_ids_are_unique_and_referenced(
            &other_admin,
            &["reauth-reset", "reauth-demote"],
        );
        let disabled = user_html(&case_for(disabled_dave()));
        assert_reauth_ids_are_unique_and_referenced(&disabled, &["reauth-reset", "reauth-enable"]);
        let own = user_html(&self_case((1, 1)));
        assert_reauth_ids_are_unique_and_referenced(&own, &["reauth-demote"]);
    }

    #[test]
    fn no_password_input_on_any_admin_page_carries_a_value() {
        let create = new_user_html(Some("你的密碼錯誤"), "bob");
        let mut wrong = case_for(dave());
        wrong.alert = Some((AdminAction::Reset, "你的密碼錯誤"));
        let pages = [
            create,
            user_html(&wrong),
            user_html(&case_for(carol())),
            user_html(&self_case((1, 1))),
        ];
        for html in &pages {
            for input in html.split("<input ").skip(1) {
                let tag = input.split('>').next().unwrap();
                if tag.contains(r#"type="password""#) {
                    assert!(!tag.contains("value="), "{tag}");
                }
            }
        }
    }

    #[test]
    fn user_pages_escape_the_name_of_the_user() {
        let target = disabled(with_temp(user(9, "<i>x</i>"), None));
        let html = user_html(&case_for(target));
        assert!(!html.contains("<i>"));
        assert!(html.contains("&lt;i&gt;x&lt;/i&gt;"));
        assert!(html.contains(r#"action="/account/users/9/password""#));
    }

    #[test]
    fn user_pages_never_show_a_code_element() {
        for case in [case_for(dave()), case_for(carol()), self_case((0, 0))] {
            assert!(!user_html(&case).contains("<code>"));
        }
    }

    fn listed(users: &[User], forward_auth: bool) -> String {
        users_html(&alice(), users, forward_auth)
    }

    fn row(id: i64, name: &str, role: &str, state: &str) -> String {
        let role = if role.is_empty() {
            String::new()
        } else {
            format!(r#"<span class="meta">{role}</span>"#)
        };
        let state = if state.is_empty() {
            String::new()
        } else {
            format!(r#"<div class="meta">{state}</div>"#)
        };
        format!(
            r#"<li><a href="/account/users/{id}"><strong>{name}</strong></a>{role}{state}</li>"#
        )
    }

    fn roster() -> Vec<User> {
        vec![
            alice(),
            with_temp(user(2, "bob"), Some(NOW + 3_600)),
            carol(),
            dave(),
            erin(),
            with_temp(user(6, "frank"), None),
            user(7, "grace"),
            disabled(user(8, "heidi")),
        ]
    }

    #[test]
    fn the_list_shows_each_user_with_role_and_password_status() {
        let valid_until = format!("臨時密碼有效至 {}", ui::time_element(NOW + 3_600));
        let rows = [
            row(1, "alice", "admin · 你", ""),
            row(2, "bob", "", &valid_until),
            row(3, "carol", "admin", ""),
            row(4, "dave", "", "臨時密碼已失效"),
            row(5, "erin", "", "沒有密碼"),
            row(6, "frank", "", "等待設定新密碼"),
            row(7, "grace", "", ""),
            row(8, "heidi", "已停用", ""),
        ]
        .concat();
        let html = listed(&roster(), false);
        let create = r#"<p><a href="/account/users/new">新增使用者</a></p>"#;
        let expected = format!(r#"<h1>使用者</h1>{create}<ul class="list">{rows}</ul>"#);
        assert_eq!(main_of(&html), expected);
        assert!(html.contains("<title>使用者</title>"));
    }

    #[test]
    fn a_disabled_user_with_a_pending_temp_password_shows_both_tags() {
        let target = disabled(with_temp(user(9, "ivan"), Some(NOW - 1)));
        let html = listed(&[alice(), target], false);
        let expected = row(9, "ivan", "已停用", "臨時密碼已失效");
        assert!(html.contains(&expected));
    }

    #[test]
    fn the_forward_auth_list_has_no_create_link_and_no_password_status() {
        let rows = [
            row(1, "alice", "admin · 你", ""),
            row(2, "bob", "", ""),
            row(3, "carol", "admin", ""),
            row(4, "dave", "", ""),
            row(5, "erin", "", ""),
            row(6, "frank", "", ""),
            row(7, "grace", "", ""),
            row(8, "heidi", "已停用", ""),
        ]
        .concat();
        let html = listed(&roster(), true);
        assert_eq!(
            main_of(&html),
            format!(r#"<h1>使用者</h1><ul class="list">{rows}</ul>"#)
        );
        assert!(!html.contains("新增使用者"));
        assert!(!html.contains("/account/users/new"));
    }

    #[test]
    fn the_list_nav_marks_the_users_link_and_matches_the_login_mode() {
        let password = listed(&roster(), false);
        assert!(password.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
        assert!(password.contains(r#"<a href="/account">帳號</a>"#));
        assert!(password.contains(crate::logout_form(true, Lang::ZhHant)));
        let proxy = listed(&roster(), true);
        assert!(proxy.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
        assert!(!proxy.contains(r#"href="/account""#));
        assert!(!proxy.contains("/logout"));
    }

    #[test]
    fn the_list_escapes_user_names() {
        let html = listed(&[alice(), user(2, "<b>x</b>")], false);
        assert!(!html.contains("<b>"));
        assert!(html.contains("<strong>&lt;b&gt;x&lt;/b&gt;</strong>"));
    }

    #[test]
    fn the_list_has_no_password_input_and_no_code_element() {
        let html = listed(&roster(), false);
        assert!(!html.contains("<input"));
        assert!(!html.contains("<code>"));
    }

    fn new_user_main(alert: &str, username: &str) -> String {
        let value = if username.is_empty() {
            String::new()
        } else {
            format!(r#" value="{username}""#)
        };
        let reauth = reauth_block("reauth-create");
        format!(
            r#"<h1>新增使用者</h1>{alert}<form method="post" action="/account/users"><label>使用者名稱<input type="text" name="username" autocomplete="off" required{value}></label>{reauth}<p class="meta">app 會產生一次性的臨時密碼，只顯示給你看一次。</p><button type="submit">新增使用者</button></form>{BACK}"#
        )
    }

    #[test]
    fn the_new_user_form_asks_for_a_name_and_the_admin_password() {
        let html = new_user_html(None, "");
        assert_eq!(main_of(&html), new_user_main("", ""));
        assert!(html.contains("<title>新增使用者</title>"));
        assert!(html.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
    }

    #[test]
    fn each_new_user_error_shows_as_an_alert_and_keeps_the_typed_name() {
        let errors = [
            ("你的密碼錯誤", "bob"),
            ("請輸入使用者名稱", ""),
            ("這個使用者名稱已經有人使用", "carol"),
            ("嘗試次數過多，請在 2 分鐘後再試", "bob"),
        ];
        for (error, name) in errors {
            let html = new_user_html(Some(error), name);
            let alert = format!(r#"<p role="alert">{error}</p>"#);
            assert_eq!(main_of(&html), new_user_main(&alert, name), "{error}");
        }
    }

    #[test]
    fn the_new_user_form_escapes_the_typed_name_and_never_fills_a_password() {
        let html = new_user_html(Some("這個使用者名稱已經有人使用"), r#"a"><b>"#);
        assert!(!html.contains("<b>"));
        assert!(html.contains(r#"value="a&quot;&gt;&lt;b&gt;""#));
        assert_reauth_ids_are_unique_and_referenced(&html, &["reauth-create"]);
    }

    fn temp_main(heading: &str, status: &str, name: &str) -> String {
        let time = ui::time_element(NOW + DAY);
        format!(
            r#"<h1>{heading}</h1><p role="status">{status}</p><section class="split"><h2>臨時密碼</h2><div><p><code>{TEMP}</code></p><p>只顯示這一次，離開這個頁面後就看不到了。請用安全的方式交給 {name}。</p><p class="meta">有效至 {time}，用過一次就失效。{name} 登入後必須先設定自己的密碼。</p>{BACK}</div></section>"#
        )
    }

    #[test]
    fn the_page_after_creating_a_user_shows_the_temp_password_once_in_a_code_element() {
        let html = temp_html(TempKind::Created, "bob");
        assert_eq!(
            main_of(&html),
            temp_main("已新增使用者", "已新增 bob。", "bob")
        );
        assert!(html.contains("<title>已新增使用者</title>"));
        assert_eq!(html.matches("<code>").count(), 1);
    }

    #[test]
    fn the_page_after_a_reset_names_the_user_whose_devices_were_signed_out() {
        let html = temp_html(TempKind::Reset, "dave");
        let status = "已重設 dave 的密碼，dave 的所有裝置都已登出。";
        assert_eq!(main_of(&html), temp_main("已重設密碼", status, "dave"));
        assert!(html.contains("<title>已重設密碼</title>"));
    }

    #[test]
    fn the_page_after_a_reset_of_a_passwordless_user_says_a_temp_password_was_made() {
        let html = temp_html(TempKind::ResetPasswordless, "erin");
        let status = "已為 erin 產生臨時密碼。";
        assert_eq!(main_of(&html), temp_main("已重設密碼", status, "erin"));
    }

    #[test]
    fn the_temp_page_escapes_the_name_and_marks_the_users_link() {
        let html = temp_html(TempKind::Reset, "<i>x</i>");
        assert!(!html.contains("<i>"));
        assert!(html.contains("&lt;i&gt;x&lt;/i&gt;"));
        assert!(html.contains(r#"<a href="/account/users" aria-current="page">使用者</a>"#));
    }

    fn password_viewer() -> Viewer {
        Viewer {
            can_log_out: true,
            is_admin: false,
            lang: Lang::ZhHant,
        }
    }

    fn proxy_viewer() -> Viewer {
        Viewer {
            can_log_out: false,
            is_admin: false,
            lang: Lang::ZhHant,
        }
    }

    #[test]
    fn the_forbidden_page_says_only_admins_manage_users_and_links_home() {
        let html = forbidden_html(password_viewer());
        let expected =
            r#"<h1>沒有權限</h1><p>只有 admin 可以管理使用者。</p><p><a href="/">回到首頁</a></p>"#;
        assert_eq!(main_of(&html), expected);
        assert!(html.contains("<title>沒有權限</title>"));
    }

    #[test]
    fn the_forbidden_page_shows_a_non_admin_the_nav_without_a_users_link() {
        let html = forbidden_html(password_viewer());
        assert!(html.contains(r#"<a href="/account">帳號</a>"#));
        assert!(!html.contains("使用者</a>"));
        assert!(!html.contains("aria-current"));
        assert!(html.contains(crate::logout_form(true, Lang::ZhHant)));
    }

    #[test]
    fn the_forbidden_page_for_a_forward_auth_viewer_has_no_account_link_and_no_logout() {
        let html = forbidden_html(proxy_viewer());
        assert!(!html.contains(r#"href="/account""#));
        assert!(!html.contains("/logout"));
        assert!(!html.contains("使用者</a>"));
    }

    #[test]
    fn only_the_temp_page_has_a_code_element() {
        let others = [
            users_html(&alice(), &roster(), false),
            new_user_html(None, ""),
            forbidden_html(password_viewer()),
            user_html(&case_for(dave())),
        ];
        for html in &others {
            assert!(!html.contains("<code>"));
        }
        assert!(temp_html(TempKind::Created, "bob").contains("<code>"));
    }
}
