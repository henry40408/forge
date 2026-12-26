use crate::routes::support_tests::{ADMIN, App, NTFY, NTFY_TOKEN, ORIGIN, PUSHOVER_TOKEN, State};
use axum::http::StatusCode;
use ui::Lang;

const ADDRESS: &str = "/settings/address";
const NTFY_PATH: &str = "/settings/ntfy";
const PUSHOVER_PATH: &str = "/settings/pushover";

fn seeded() -> App {
    let app = App::new();
    app.services();
    app
}

fn setting(app: &App, column: &str) -> Option<String> {
    app.string(&format!("SELECT {column} FROM settings"))
}

async fn save(app: &App, path: &str, fields: &[(&str, &str)], code: &str) {
    let response = app.post(ADMIN, path, fields).await;
    response.assert_redirect("/settings", &[("saved", code)]);
}

#[tokio::test]
async fn a_fresh_install_has_nothing_filled_in() {
    let app = App::new();
    let page = app.get(ADMIN, "/settings").await;
    page.assert_ok();
    page.assert_shows("所有專案共用。使用者再到自己的專案新增通知管道。");
    page.assert_shows("用在通知裡的連結和檢查的回報網址。");
    page.assert_shows("通知送到這個 ntfy server。可以是家裡網路的位址。");
    page.assert_shows("先在 pushover.net 建立一個 application");
    for path in [ADDRESS, NTFY_PATH, PUSHOVER_PATH] {
        page.assert_has(&format!(r#"action="{path}""#));
    }
    page.assert_hides("移除已儲存的 access token");
    page.assert_lacks("已儲存；留空就不變");
    page.assert_lacks(r#"role="status""#);
}

#[tokio::test]
async fn saved_tokens_are_never_in_a_page() {
    let app = seeded();
    let project = app.project(ADMIN, "nas");
    app.ntfy(project, "phone");
    app.pushover(project, "push");
    let check = app.check(project, "job", State::Failed);
    let paths = [
        "/".to_owned(),
        "/settings".to_owned(),
        "/settings?saved=ntfy".to_owned(),
        "/settings?saved=pushover".to_owned(),
        format!("/projects/{project}"),
        format!("/projects/{project}/channels"),
        format!("/projects/{project}/channels?kind=pushover"),
        format!("/checks/{check}"),
    ];
    for path in paths {
        for lang in [Lang::En, Lang::ZhHant] {
            let page = app.get_in(ADMIN, &path, lang).await;
            page.assert_ok();
            page.assert_lacks(NTFY_TOKEN);
            page.assert_lacks(PUSHOVER_TOKEN);
        }
    }
    let page = app.get(ADMIN, "/settings").await;
    page.assert_has("已儲存；留空就不變");
    page.assert_shows("移除已儲存的 access token");
    page.assert_has(&format!(r#"value="{ORIGIN}""#));
    page.assert_has(&format!(r#"value="{NTFY}""#));
    let fields = [("url", "not a url"), ("token", "typedSecret")];
    let refused = app.post(ADMIN, NTFY_PATH, &fields).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    refused.assert_lacks(NTFY_TOKEN);
    refused.assert_lacks("typedSecret");
}

#[tokio::test]
async fn the_external_address_is_saved_without_the_last_slash() {
    let app = App::new();
    for typed in ["https://pingd.example.com/", "http://192.168.1.5:8080"] {
        save(&app, ADDRESS, &[("url", typed)], "address").await;
        assert_eq!(
            setting(&app, "base_url").as_deref(),
            Some(typed.trim_end_matches('/'))
        );
    }
    let page = app.get(ADMIN, "/settings?saved=address").await;
    page.assert_shows("已儲存對外網址。");
    page.assert_has(r#"value="http://192.168.1.5:8080""#);
}

#[tokio::test]
async fn a_bad_address_is_refused_and_kept() {
    let long = format!("https://{}.example", "a".repeat(190));
    let cases = [
        "",
        "pingd.example.com",
        "ftp://pingd.example.com",
        "https://",
        "https://pingd.example.com/path",
        "https://pingd.example.com?x=1",
        "https://user:pw@pingd.example.com",
        r#"https://a"><b>"#,
        long.as_str(),
    ];
    let services = [
        (ADDRESS, "https://pingd.example.com"),
        (NTFY_PATH, "https://ntfy.sh"),
    ];
    for (path, example) in services {
        let app = seeded();
        let before = app.snapshot();
        for typed in cases {
            let page = app.post(ADMIN, path, &[("url", typed)]).await;
            page.assert_rejected(&format!("看不懂這個網址。例如 {example}，後面不加路徑。"));
            page.assert_has(&format!(r#"value="{}""#, ui::escape(typed)));
            page.assert_lacks("<b>");
        }
        assert_eq!(app.snapshot(), before);
    }
}

#[tokio::test]
async fn an_ntfy_server_on_the_home_network_is_accepted() {
    let app = App::new();
    let fields = [("url", "http://10.0.0.5:2586/"), ("token", "")];
    save(&app, NTFY_PATH, &fields, "ntfy").await;
    assert_eq!(
        setting(&app, "ntfy_url").as_deref(),
        Some("http://10.0.0.5:2586")
    );
    assert_eq!(setting(&app, "ntfy_token"), None);
    let page = app.get(ADMIN, "/settings?saved=ntfy").await;
    page.assert_shows("已儲存 ntfy 的設定。");
}

async fn token_after(fields: &[(&str, &str)], code: &str) -> Option<String> {
    let app = seeded();
    save(&app, NTFY_PATH, fields, code).await;
    setting(&app, "ntfy_token")
}

#[tokio::test]
async fn an_empty_token_field_keeps_the_ntfy_token() {
    for url in [NTFY.to_owned(), format!("{NTFY}/")] {
        let token = token_after(&[("url", &url), ("token", "")], "ntfy").await;
        assert_eq!(token.as_deref(), Some(NTFY_TOKEN), "{url}");
    }
}

#[tokio::test]
async fn a_typed_ntfy_token_replaces_the_saved_one() {
    let cases: [&[(&str, &str)]; 3] = [
        &[("url", NTFY), ("token", "tk_new")],
        &[("url", NTFY), ("token", "tk_new"), ("forget", "1")],
        &[("url", "https://other.example"), ("token", "tk_new")],
    ];
    for fields in cases {
        let token = token_after(fields, "ntfy").await;
        assert_eq!(token.as_deref(), Some("tk_new"), "{fields:?}");
    }
}

#[tokio::test]
async fn the_checkbox_removes_the_ntfy_token() {
    let fields = [("url", NTFY), ("token", ""), ("forget", "1")];
    assert_eq!(token_after(&fields, "ntfy-token-removed").await, None);
}

#[tokio::test]
async fn a_changed_server_deletes_the_saved_ntfy_token() {
    for url in [
        "https://other.example.com",
        "http://ntfy.example.com",
        "https://ntfy.example.com:8443",
    ] {
        let fields = [("url", url), ("token", "")];
        let token = token_after(&fields, "ntfy-token-removed").await;
        assert_eq!(token, None, "{url}");
    }
    let app = seeded();
    let fields = [("url", "https://other.example.com"), ("token", "")];
    let response = app.post(ADMIN, NTFY_PATH, &fields).await;
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已儲存 ntfy 的設定，並移除原本的 access token。");
}

#[tokio::test]
async fn the_pushover_token_is_kept_or_replaced() {
    let app = seeded();
    save(&app, PUSHOVER_PATH, &[("token", "")], "pushover").await;
    assert_eq!(
        setting(&app, "pushover_token").as_deref(),
        Some(PUSHOVER_TOKEN)
    );
    save(&app, PUSHOVER_PATH, &[("token", "aNewOne")], "pushover").await;
    assert_eq!(setting(&app, "pushover_token").as_deref(), Some("aNewOne"));
    let page = app.get(ADMIN, "/settings?saved=pushover").await;
    page.assert_shows("已儲存 Pushover 的設定。");
    page.assert_lacks("aNewOne");
}

#[tokio::test]
async fn saving_a_service_forgets_the_refusals_of_its_messages_only() {
    let app = seeded();
    let project = app.project(ADMIN, "nas");
    let check = app.check(project, "backup", State::New);
    for channel in [app.ntfy(project, "phone"), app.pushover(project, "push")] {
        app.execute(&format!(
            "INSERT INTO deliveries (channel_id, check_id, event, at, refused) \
             VALUES ({channel}, {check}, 3, 0, 1)"
        ));
    }
    save(&app, PUSHOVER_PATH, &[("token", "aNewOne")], "pushover").await;
    let still_refused = app.number(
        "SELECT sum(channels.kind) FROM deliveries \
         JOIN channels ON channels.id = deliveries.channel_id WHERE refused = 1",
    );
    assert_eq!(still_refused, 1);
}

#[tokio::test]
async fn pushover_needs_a_token_the_first_time() {
    let app = App::new();
    let page = app.post(ADMIN, PUSHOVER_PATH, &[("token", "")]).await;
    page.assert_rejected("請輸入 API token。");
    assert_eq!(setting(&app, "pushover_token"), None);
    let english = app
        .post_in(ADMIN, PUSHOVER_PATH, &[("token", "")], Lang::En)
        .await;
    english.assert_rejected("Enter the API token.");
}

#[tokio::test]
async fn a_token_that_cannot_be_sent_is_refused_and_not_shown() {
    let message = "token 只能用英文字母、數字和符號，最多 200 個字元。";
    let long = "t".repeat(201);
    for typed in ["has\nnewline", "tök\u{e9}n", long.as_str()] {
        let app = seeded();
        let before = app.snapshot();
        for path in [NTFY_PATH, PUSHOVER_PATH] {
            let fields = [("url", NTFY), ("token", typed)];
            let page = app.post(ADMIN, path, &fields).await;
            page.assert_rejected(message);
            page.assert_lacks(typed);
        }
        assert_eq!(app.snapshot(), before);
    }
}

#[tokio::test]
async fn a_code_that_does_not_match_the_settings_shows_nothing() {
    let empty = App::new();
    for code in ["address", "ntfy", "ntfy-token-removed", "pushover", "bogus"] {
        let page = empty.get(ADMIN, &format!("/settings?saved={code}")).await;
        page.assert_ok();
        page.assert_lacks(r#"role="status""#);
    }
    let full = seeded();
    for code in ["ntfy-token-removed", "bogus"] {
        let page = full.get(ADMIN, &format!("/settings?saved={code}")).await;
        page.assert_lacks(r#"role="status""#);
        page.assert_hides("移除原本的 access token");
    }
}

#[tokio::test]
async fn a_refused_ntfy_form_keeps_the_choice_to_remove_the_token() {
    let app = seeded();
    for forget in [None, Some("1")] {
        let mut fields = vec![("url", "not a url")];
        fields.extend(forget.map(|value| ("forget", value)));
        let page = app.post(ADMIN, NTFY_PATH, &fields).await;
        let checkbox = page.tag("input", &[("name", "forget")]).unwrap();
        assert_eq!(checkbox.contains("checked"), forget.is_some(), "{checkbox}");
    }
}

#[tokio::test]
async fn a_refused_setting_opens_at_its_form() {
    let app = seeded();
    app.get(ADMIN, "/settings").await.assert_lacks("autofocus");
    let cases = [
        (ADDRESS, "url", "x", "https://pingd.example.com"),
        (NTFY_PATH, "url", "x", "https://ntfy.sh"),
    ];
    for (path, name, typed, example) in cases {
        let page = app.post(ADMIN, path, &[(name, typed)]).await;
        assert_eq!(page.body.matches(" autofocus").count(), 1, "{path}");
        let input = page.tag("input", &[("placeholder", example)]).unwrap();
        assert!(input.contains(" autofocus"), "{input}");
    }
    let fields = [("token", "has space")];
    let page = app.post(ADMIN, "/settings/pushover", &fields).await;
    assert_eq!(page.body.matches(" autofocus").count(), 1);
    let (_, form) = page
        .body
        .split_once(r#"action="/settings/pushover""#)
        .unwrap();
    assert!(form.contains(" autofocus"), "{form}");
}

#[tokio::test]
async fn a_refused_setting_is_told_at_its_field() {
    let app = seeded();
    let cases = [
        (ADDRESS, "url", vec![("url", "x")]),
        (NTFY_PATH, "url", vec![("url", "x")]),
        (
            NTFY_PATH,
            "token",
            vec![("url", "https://ntfy.sh"), ("token", "has space")],
        ),
        ("/settings/pushover", "token", vec![("token", "has space")]),
    ];
    for (path, field, fields) in cases {
        let page = app.post(ADMIN, path, &fields).await;
        assert_eq!(page.body.matches(" autofocus").count(), 1, "{path}");
        assert_eq!(page.body.matches(r#"aria-invalid="true""#).count(), 1);
        page.assert_has(&format!(r#"<p role="alert" id="{field}-error">"#));
        let input = page.tag("input", &[("aria-invalid", "true")]).unwrap();
        let name = format!(r#"name="{field}""#);
        let described = format!(r#"aria-describedby="{field}-error"#);
        assert!(input.contains(&name), "{input}");
        assert!(input.contains(&described), "{input}");
        assert!(input.contains(" autofocus"), "{input}");
    }
}
