use crate::PAGE_CSP;
use axum::http::header::CONTENT_SECURITY_POLICY;
use axum::response::{Html, IntoResponse, Response};
use ui::{bare_page, escape};

pub fn secured(page: Html<String>) -> Response {
    ([(CONTENT_SECURITY_POLICY, PAGE_CSP)], page).into_response()
}

fn error_paragraph(error: Option<&str>) -> String {
    match error {
        Some(message) => format!(r#"<p role="alert">{}</p>"#, escape(message)),
        None => String::new(),
    }
}

fn labeled_input(label: &str, attributes: &str) -> String {
    format!("<label>{label}<input {attributes}></label>")
}

pub fn setup_page(error: Option<&str>) -> Html<String> {
    let title = "建立第一個使用者";
    let fields = [
        labeled_input(
            "使用者名稱",
            r#"type="text" name="username" autocomplete="username" required"#,
        ),
        labeled_input(
            "密碼",
            r#"type="password" name="password" autocomplete="new-password" required"#,
        ),
        labeled_input(
            "確認密碼",
            r#"type="password" name="password_confirmation" autocomplete="new-password" required"#,
        ),
        labeled_input(
            "Setup code",
            r#"type="text" name="setup_code" autocomplete="off" required maxlength="8""#,
        ),
    ]
    .concat();
    let body = format!(
        r#"<h1>{title}</h1>{errors}<form method="post" action="/setup">{fields}<button type="submit">建立</button></form>"#,
        errors = error_paragraph(error),
    );
    bare_page(title, &body)
}

pub fn login_page(error: Option<&str>) -> Html<String> {
    let title = "登入";
    let fields = [
        labeled_input(
            "使用者名稱",
            r#"type="text" name="username" autocomplete="username" required"#,
        ),
        labeled_input(
            "密碼",
            r#"type="password" name="password" autocomplete="current-password" required"#,
        ),
    ]
    .concat();
    let body = format!(
        r#"<h1>{title}</h1>{errors}<form method="post" action="/login">{fields}<button type="submit">登入</button></form>"#,
        errors = error_paragraph(error),
    );
    bare_page(title, &body)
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
        let html = rendered(setup_page(None));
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

    #[test]
    fn setup_page_with_an_error_shows_it_as_an_alert() {
        let html = rendered(setup_page(Some("<b>bad</b>")));
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
    }

    #[test]
    fn login_page_has_the_credentials_form_and_no_alert_without_an_error() {
        let html = rendered(login_page(None));
        assert!(html.contains(r#"<form method="post" action="/login">"#));
        assert!(html.contains(r#"name="username""#));
        assert!(html.contains(r#"name="password""#));
        assert!(!html.contains("role=\"alert\""));
    }

    #[test]
    fn login_page_with_an_error_shows_it_as_an_alert() {
        let html = rendered(login_page(Some("<b>bad</b>")));
        assert!(html.contains(r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#));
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
}
