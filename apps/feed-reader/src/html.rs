use axum::response::Html;

fn escape(text: &str) -> String {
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
    page("feed-reader", &body)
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
}
