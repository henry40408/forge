use axum::response::Html;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> Html<String> {
    let title = escape(title);
    Html(format!(
        r#"<!doctype html><html lang="zh-Hant"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title}</title></head><body>{body}</body></html>"#
    ))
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
    page(title, &body)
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
    page(title, &body)
}

fn logout_form(can_log_out: bool) -> &'static str {
    if !can_log_out {
        return "";
    }
    r#"<form method="post" action="/logout"><button type="submit">登出</button></form>"#
}

pub fn home_page(username: &str, can_log_out: bool) -> Html<String> {
    let body = format!(
        "<p>已登入：{}</p>{}",
        escape(username),
        logout_form(can_log_out)
    );
    page("reader", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_replaces_all_five_characters() {
        assert_eq!(escape("&<>\"'"), "&amp;&lt;&gt;&quot;&#39;");
    }

    #[test]
    fn home_page_escapes_username() {
        let html = home_page("<script>", true).0;
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn home_page_without_logout_has_no_logout_form() {
        let html = home_page("henry", false).0;
        assert!(!html.contains("/logout"));
    }

    #[test]
    fn setup_page_contains_all_input_names() {
        let html = setup_page(None).0;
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
    fn error_paragraph_escapes_message() {
        let html = error_paragraph(Some("<b>bad</b>"));
        assert_eq!(html, r#"<p role="alert">&lt;b&gt;bad&lt;/b&gt;</p>"#);
    }

    #[test]
    fn error_paragraph_is_empty_without_error() {
        assert_eq!(error_paragraph(None), "");
    }
}
