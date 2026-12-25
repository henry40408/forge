use crate::{PAGE_CSP, logout_form};
use axum::http::header::CONTENT_SECURITY_POLICY;
use axum::response::{Html, IntoResponse, Response};
use ui::{Lang, Text, bare_page, escape};

pub(crate) const NEW_PASSWORD: Text = Text {
    en: "New password",
    zh: "新密碼",
};

pub(crate) const CONFIRM_NEW_PASSWORD: Text = Text {
    en: "Confirm new password",
    zh: "確認新密碼",
};

const CREATE_FIRST_USER: Text = Text {
    en: "Create the first user",
    zh: "建立第一個使用者",
};
const USERNAME: Text = Text {
    en: "Username",
    zh: "使用者名稱",
};
const PASSWORD: Text = Text {
    en: "Password",
    zh: "密碼",
};
const CONFIRM_PASSWORD: Text = Text {
    en: "Confirm password",
    zh: "確認密碼",
};
const CREATE: Text = Text {
    en: "Create",
    zh: "建立",
};
const ACCOUNT_DISABLED: Text = Text {
    en: "Account disabled",
    zh: "帳號已停用",
};
const DISABLED_NOTICE: Text = Text {
    en: "An admin disabled your account. You cannot use this app.",
    zh: "你的帳號已被 admin 停用，不能使用這個 app。",
};
const DISABLED_CONTACT: Text = Text {
    en: "To get it back, contact an admin.",
    zh: "需要恢復時，請聯絡 admin。",
};
const SET_NEW_PASSWORD: Text = Text {
    en: "Set a new password",
    zh: "設定新密碼",
};
const SET_PASSWORD: Text = Text {
    en: "Set password",
    zh: "設定密碼",
};
const TEMPORARY_PASSWORD_NOTICE: Text = Text {
    en: "You signed in with a temporary password. Set your own password to continue.",
    zh: "你是用臨時密碼登入的。請先設定自己的密碼，才能繼續使用。",
};
const SET_PASSWORD_HELP: Text = Text {
    en: "At least 8 characters. It cannot contain your username, be a common password, or match the temporary password.",
    zh: "至少 8 個字元，不能包含使用者名稱，不能是常見密碼，也不能和臨時密碼相同。",
};
const SIGN_IN: Text = Text {
    en: "Sign in",
    zh: "登入",
};

pub fn secured(page: Html<String>) -> Response {
    ([(CONTENT_SECURITY_POLICY, PAGE_CSP)], page).into_response()
}

pub(crate) fn error_paragraph(error: Option<&str>) -> String {
    match error {
        Some(message) => format!(r#"<p role="alert">{}</p>"#, escape(message)),
        None => String::new(),
    }
}

pub(crate) fn labeled_input(label: &str, attributes: &str) -> String {
    format!("<label>{label}<input {attributes}></label>")
}

pub(crate) fn value_attribute(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    format!(r#" value="{}""#, escape(value))
}

pub fn setup_page(error: Option<&str>, username: &str, lang: Lang) -> Html<String> {
    let title = CREATE_FIRST_USER.get(lang);
    let fields = [
        labeled_input(
            USERNAME.get(lang),
            &format!(
                r#"type="text" name="username" autocomplete="username" required{}"#,
                value_attribute(username)
            ),
        ),
        labeled_input(
            PASSWORD.get(lang),
            r#"type="password" name="password" autocomplete="new-password" required minlength="8""#,
        ),
        labeled_input(
            CONFIRM_PASSWORD.get(lang),
            r#"type="password" name="password_confirmation" autocomplete="new-password" required minlength="8""#,
        ),
        labeled_input(
            "Setup code",
            r#"type="text" name="setup_code" autocomplete="off" required maxlength="8""#,
        ),
    ]
    .concat();
    let body = format!(
        r#"<h1>{title}</h1>{errors}<form method="post" action="/setup">{fields}<button type="submit">{create}</button></form>"#,
        errors = error_paragraph(error),
        create = CREATE.get(lang),
    );
    bare_page(lang, title, &body)
}

pub(crate) fn account_disabled_page(lang: Lang) -> Html<String> {
    let title = ACCOUNT_DISABLED.get(lang);
    let body = format!(
        r#"<h1>{title}</h1><p>{notice}</p><p class="meta">{contact}</p>"#,
        notice = DISABLED_NOTICE.get(lang),
        contact = DISABLED_CONTACT.get(lang),
    );
    bare_page(lang, title, &body)
}

pub fn set_password_page(error: Option<&str>, lang: Lang) -> Html<String> {
    let title = SET_NEW_PASSWORD.get(lang);
    let fields = [
        labeled_input(
            NEW_PASSWORD.get(lang),
            r#"type="password" name="new_password" autocomplete="new-password" required minlength="8" aria-describedby="password-help""#,
        ),
        format!(
            r#"<p class="meta" id="password-help">{}</p>"#,
            SET_PASSWORD_HELP.get(lang)
        ),
        labeled_input(
            CONFIRM_NEW_PASSWORD.get(lang),
            r#"type="password" name="new_password_confirmation" autocomplete="new-password" required minlength="8""#,
        ),
    ]
    .concat();
    let body = format!(
        r#"<h1>{title}</h1>{errors}<p>{notice}</p><form method="post" action="/account/set-password">{fields}<button type="submit">{submit}</button></form>{logout}"#,
        errors = error_paragraph(error),
        notice = TEMPORARY_PASSWORD_NOTICE.get(lang),
        submit = SET_PASSWORD.get(lang),
        logout = logout_form(true, lang),
    );
    bare_page(lang, title, &body)
}

pub fn login_page(error: Option<&str>, username: &str, lang: Lang) -> Html<String> {
    let title = SIGN_IN.get(lang);
    let fields = [
        labeled_input(
            USERNAME.get(lang),
            &format!(
                r#"type="text" name="username" autocomplete="username" required{}"#,
                value_attribute(username)
            ),
        ),
        labeled_input(
            PASSWORD.get(lang),
            r#"type="password" name="password" autocomplete="current-password" required"#,
        ),
    ]
    .concat();
    let body = format!(
        r#"<h1>{title}</h1>{errors}<form method="post" action="/login">{fields}<button type="submit">{submit}</button></form>"#,
        errors = error_paragraph(error),
        submit = SIGN_IN.get(lang),
    );
    bare_page(lang, title, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(page: Html<String>) -> String {
        ui::assert_contract(&page.0);
        page.0
    }

    #[test]
    fn setup_page_contains_all_input_names() {
        let html = rendered(setup_page(None, "", Lang::ZhHant));
        for name in [
            "username",
            "password",
            "password_confirmation",
            "setup_code",
        ] {
            assert!(
                html.contains(&format!(r#"name="{name}""#)),
                "missing {name}"
            );
        }
    }

    fn input_tag<'a>(html: &'a str, name: &str) -> &'a str {
        let marker = format!(r#"name="{name}""#);
        let name_at = html.find(&marker).expect("input is missing");
        let start = html[..name_at].rfind("<input ").unwrap();
        let end = name_at + html[name_at..].find('>').unwrap();
        &html[start..=end]
    }

    #[test]
    fn setup_page_requires_eight_characters_in_both_password_fields() {
        let html = rendered(setup_page(None, "", Lang::ZhHant));
        for name in ["password", "password_confirmation"] {
            let input = input_tag(&html, name);
            assert!(input.contains(r#"type="password""#), "{name}");
            assert!(input.contains(r#"autocomplete="new-password""#), "{name}");
            assert!(input.contains(r#"minlength="8""#), "{name}");
            assert!(!input.contains("maxlength"), "{name}");
        }
    }

    #[test]
    fn setup_page_without_a_username_has_no_value_on_the_username_field() {
        let html = rendered(setup_page(None, "", Lang::ZhHant));
        assert!(!input_tag(&html, "username").contains("value="));
    }

    #[test]
    fn setup_page_keeps_the_given_username() {
        let html = rendered(setup_page(Some("bad"), "alice", Lang::ZhHant));
        assert!(input_tag(&html, "username").contains(r#"value="alice""#));
    }

    #[test]
    fn setup_page_with_an_error_shows_it_as_an_alert() {
        let html = rendered(setup_page(Some("<b>bad</b>"), "", Lang::ZhHant));
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
    }

    #[test]
    fn login_page_has_the_credentials_form_and_no_alert_without_an_error() {
        let html = rendered(login_page(None, "", Lang::ZhHant));
        assert!(html.contains(r#"<form method="post" action="/login">"#));
        assert!(html.contains(r#"name="username""#));
        assert!(html.contains(r#"name="password""#));
        assert!(!html.contains("role=\"alert\""));
    }

    #[test]
    fn login_page_with_an_error_shows_it_as_an_alert() {
        let html = rendered(login_page(Some("<b>bad</b>"), "", Lang::ZhHant));
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
    }

    #[test]
    fn login_page_without_a_username_has_no_value_on_the_username_field() {
        let html = rendered(login_page(None, "", Lang::ZhHant));
        assert!(!input_tag(&html, "username").contains("value="));
    }

    #[test]
    fn login_page_keeps_the_given_username() {
        let html = rendered(login_page(Some("bad"), "alice", Lang::ZhHant));
        assert!(input_tag(&html, "username").contains(r#"value="alice""#));
    }

    #[test]
    fn login_page_escapes_the_given_username() {
        let html = rendered(login_page(None, "a\"b<", Lang::ZhHant));
        assert!(input_tag(&html, "username").contains(r#"value="a&quot;b&lt;""#));
    }

    #[test]
    fn login_page_never_fills_the_password_field() {
        let html = rendered(login_page(Some("bad"), "alice", Lang::ZhHant));
        assert!(!input_tag(&html, "password").contains("value="));
    }

    #[test]
    fn value_attribute_is_empty_for_an_empty_value() {
        assert_eq!(value_attribute(""), "");
    }

    #[test]
    fn value_attribute_escapes_the_value() {
        assert_eq!(value_attribute("alice"), r#" value="alice""#);
        assert_eq!(value_attribute("a\"b<"), r#" value="a&quot;b&lt;""#);
    }

    #[test]
    fn error_paragraph_escapes_message() {
        let html = error_paragraph(Some("<b>bad</b>"));
        assert_eq!(html, r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#);
    }

    #[test]
    fn error_paragraph_is_empty_without_error() {
        assert_eq!(error_paragraph(None), "");
    }

    fn expected_set_password_page(alert: &str) -> String {
        let body = format!(
            r#"<h1>設定新密碼</h1>{alert}<p>你是用臨時密碼登入的。請先設定自己的密碼，才能繼續使用。</p><form method="post" action="/account/set-password"><label>新密碼<input type="password" name="new_password" autocomplete="new-password" required minlength="8" aria-describedby="password-help"></label><p class="meta" id="password-help">至少 8 個字元，不能包含使用者名稱，不能是常見密碼，也不能和臨時密碼相同。</p><label>確認新密碼<input type="password" name="new_password_confirmation" autocomplete="new-password" required minlength="8"></label><button type="submit">設定密碼</button></form><form method="post" action="/logout"><button type="submit">登出</button></form>"#
        );
        bare_page(Lang::ZhHant, "設定新密碼", &body).0
    }

    #[test]
    fn set_password_page_asks_twice_for_a_new_password_and_offers_logout() {
        let html = rendered(set_password_page(None, Lang::ZhHant));
        assert_eq!(html, expected_set_password_page(""));
    }

    #[test]
    fn set_password_page_is_a_bare_page_without_navigation() {
        let html = rendered(set_password_page(None, Lang::ZhHant));
        assert!(!html.contains("<header>"));
        assert!(!html.contains("<nav"));
    }

    #[test]
    fn set_password_page_with_an_error_shows_it_as_an_alert_after_the_heading() {
        let html = rendered(set_password_page(
            Some("新密碼不能和臨時密碼相同"),
            Lang::ZhHant,
        ));
        let alert = r#"<p role="alert">新密碼不能和臨時密碼相同</p>"#;
        assert_eq!(html, expected_set_password_page(alert));
    }

    #[test]
    fn set_password_page_escapes_its_error() {
        let html = rendered(set_password_page(Some("<b>bad</b>"), Lang::ZhHant));
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
    }

    #[test]
    fn set_password_page_never_fills_a_password_field() {
        let html = rendered(set_password_page(Some("bad"), Lang::ZhHant));
        for name in ["new_password", "new_password_confirmation"] {
            assert!(!input_tag(&html, name).contains("value="), "{name}");
        }
    }

    #[test]
    fn set_password_page_names_the_logout_form_of_the_shared_helper() {
        let html = rendered(set_password_page(None, Lang::ZhHant));
        assert!(html.contains(crate::logout_form(true, Lang::ZhHant)));
    }
}
