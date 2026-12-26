use crate::dns::resolve::Source;
use crate::logs::Outcome;
use crate::routes::support_tests::{ADMIN, App, ORIGIN, USER, form, query, request};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use ui::Lang;

const NAME_NEEDS_HTTPS: &str = "登記裝置需要 HTTPS。請用 https:// 開頭的網址開啟 hushd，再試一次。";

#[tokio::test]
async fn registering_gives_the_device_its_own_address_that_resolves() {
    let app = App::new();
    let response = app.register(USER, "  My \t  Phone ").await;
    let id = app.number("SELECT id FROM devices WHERE name = 'My Phone'");
    response.assert_redirect(&format!("/devices/{id}"), &[("registered", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已登記。接著設定裝置，它的查詢才會出現在查詢紀錄。");
    page.assert_shows("安裝時會顯示「尚未簽署」，這是正常的。");
    assert_eq!(page.headers[CACHE_CONTROL], "no-store");
    assert_eq!(page.headers[REFERRER_POLICY], "same-origin");
    let (_, token) = stored(&app, id);
    assert!(token.len() >= 22, "{token}");
    let url = format!(r#"value="{ORIGIN}/dns-query/{token}""#);
    assert!(page.body.contains(&url), "{}", page.body);
    assert_eq!(app.state.devices.find(&token), Some(id));
}

fn stored(app: &App, id: i64) -> (i64, String) {
    crate::state::lock_db(&app.state.db)
        .query_row("SELECT id, token FROM devices WHERE id = ?1", [id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap()
}

#[tokio::test]
async fn registering_needs_an_https_origin() {
    let app = App::new();
    let origins = [None, Some("null"), Some("http://dns.example.com")];
    for origin in origins {
        let mut builder = request(USER, "POST", "/devices", Lang::ZhHant);
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        let response = app.send(form(builder, &[("name", "Phone")])).await;
        response.assert_rejected(NAME_NEEDS_HTTPS);
        assert_eq!(response.headers[REFERRER_POLICY], "same-origin");
        assert!(response.body.contains(r#"value="Phone""#));
    }
    assert_eq!(app.count("devices"), 0);
}

#[tokio::test]
async fn a_name_is_unique_for_one_user_only() {
    let app = App::new();
    app.device(USER, "Phone").await;
    let response = app.register(USER, " Phone ").await;
    response.assert_rejected("這個名稱已經用過了。");
    assert_eq!(response.headers[REFERRER_POLICY], "same-origin");
    assert!(response.body.contains("Phone"));
    app.device(ADMIN, "Phone").await;
    app.device(USER, "phone").await;
    assert_eq!(app.count("devices"), 3);
}

#[tokio::test]
async fn a_name_has_1_to_40_characters() {
    let app = App::new();
    app.register(USER, "   ")
        .await
        .assert_rejected("請輸入名稱。");
    let long = "字".repeat(41);
    let response = app.register(USER, &long).await;
    response.assert_rejected("裝置名稱最多 40 個字元。");
    assert!(response.body.contains(&long));
    app.device(USER, &"字".repeat(40)).await;
    assert_eq!(app.count("devices"), 1);
}

#[tokio::test]
async fn a_user_has_at_most_50_devices() {
    let app = App::new();
    app.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50)
         INSERT INTO devices (user_id, name, token, origin, created_at)
         SELECT 2, 'd' || i, 't' || i, 'https://x', 0 FROM n",
    );
    let response = app.register(USER, "One more").await;
    response.assert_rejected("裝置最多 50 個");
    assert_eq!(app.count("devices"), 50);
    app.device(ADMIN, "Mine").await;
}

#[tokio::test]
async fn the_list_shows_own_devices_and_their_last_query() {
    let app = App::new();
    app.get(USER, "/devices")
        .await
        .assert_shows("還沒有登記裝置。");
    let (id, _) = app.device(USER, "Phone").await;
    app.device(ADMIN, "Laptop").await;
    let page = app.get(USER, "/devices").await;
    page.assert_shows("Phone");
    page.assert_shows("還沒有收到查詢");
    page.assert_hides("Laptop");
    assert!(page.body.contains(&format!(r#"href="/devices/{id}""#)));
    assert_eq!(page.headers[REFERRER_POLICY], "same-origin");
    app.state
        .dns
        .log
        .push(query(Source::Device(id), "a.example", Outcome::Allowed));
    app.get(USER, "/devices").await.assert_shows("最近查詢：");
}

#[tokio::test]
async fn the_profile_is_an_attachment_that_is_not_stored() {
    let app = App::new();
    let (id, token) = app.device(USER, "Phone").await;
    let page = app.get(USER, &format!("/devices/{id}/profile")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.headers[CONTENT_TYPE],
        "application/x-apple-aspen-config"
    );
    assert_eq!(
        page.headers[CONTENT_DISPOSITION],
        r#"attachment; filename="hushd.mobileconfig""#
    );
    assert_eq!(page.headers[CACHE_CONTROL], "no-store");
    assert_eq!(page.headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    let url = format!("{ORIGIN}/dns-query/{token}");
    for wanted in ["com.apple.dnsSettings.managed", "ServerURL", url.as_str()] {
        assert!(page.body.contains(wanted), "{wanted}");
    }
}

#[tokio::test]
async fn a_renamed_device_keeps_its_logs_and_its_address() {
    let app = App::new();
    let (id, token) = app.device(USER, "Phone").await;
    app.log(&[query(Source::Device(id), "a.example", Outcome::Allowed)]);
    let path = format!("/devices/{id}/rename");
    let response = app
        .post(USER, &path, &[("name", "  Old <b> \t Phone ")])
        .await;
    response.assert_redirect(&format!("/devices/{id}"), &[("renamed", "1")]);
    let page = app.follow(USER, &response).await;
    assert!(page.body.contains("名稱已改為「Old &lt;b&gt; Phone」。"));
    assert!(page.body.contains(r#"value="Old &lt;b&gt; Phone""#));
    assert!(page.body.contains(&format!("/dns-query/{token}")));
    assert_eq!(app.state.devices.find(&token), Some(id));
    let logs = app.get(USER, "/logs?q=Old+%3Cb%3E+Phone").await;
    logs.assert_shows("a.example");
}

#[tokio::test]
async fn a_rejected_rename_keeps_the_typed_name_and_focuses_the_field() {
    let app = App::new();
    let (id, _) = app.device(USER, "Phone").await;
    app.device(USER, "Tablet").await;
    let long = "字".repeat(41);
    let cases = [
        ("  ", "請輸入名稱。"),
        (long.as_str(), "裝置名稱最多 40 個字元。"),
        (" Tablet ", "這個名稱已經用過了。"),
    ];
    for (typed, message) in cases {
        let path = format!("/devices/{id}/rename");
        let page = app.post(USER, &path, &[("name", typed)]).await;
        page.assert_rejected(message);
        let field = format!(r#"value="{typed}" autofocus>"#);
        assert!(page.body.contains(&field), "{}", page.body);
        assert!(page.body.contains("<h1>Phone</h1>"));
        assert_eq!(page.headers[CACHE_CONTROL], "no-store");
        assert_eq!(page.headers[REFERRER_POLICY], "same-origin");
    }
    let page = app.get(USER, &format!("/devices/{id}")).await;
    assert!(page.body.contains(r#"value="Phone"></label>"#));
    assert!(!page.body.contains("autofocus"));
}

#[tokio::test]
async fn deleting_asks_first_then_removes_the_device_and_its_logs() {
    let app = App::new();
    let (id, token) = app.device(USER, "Phone").await;
    app.log(&[query(Source::Device(id), "gone.example", Outcome::Allowed)]);
    let confirm = app.get(USER, &format!("/devices/{id}/delete")).await;
    confirm.assert_shows("刪除「Phone」？它的紀錄會一起刪除。");
    assert_eq!(app.count("devices"), 1);
    let path = format!("/devices/{id}/delete");
    let response = app.post(USER, &path, &[]).await;
    response.assert_redirect("/devices", &[("deleted", "Phone")]);
    assert_eq!(app.count("devices"), 0);
    assert_eq!(app.state.devices.find(&token), None);
    app.follow(USER, &response)
        .await
        .assert_shows("已刪除「Phone」。");
    app.get(USER, "/logs").await.assert_hides("gone.example");
    let again = app.post(USER, &path, &[]).await;
    assert!(
        matches!(again.status, StatusCode::SEE_OTHER | StatusCode::NOT_FOUND),
        "{}",
        again.status
    );
    let gone = app.get(USER, &format!("/devices/{id}")).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_deleted_name_is_not_claimed_while_it_exists() {
    let app = App::new();
    app.device(USER, "Phone").await;
    let page = app.get(USER, "/devices?deleted=Phone").await;
    page.assert_hides("已刪除「Phone」。");
}

#[tokio::test]
async fn disabling_a_user_stops_their_devices_until_enabled_again() {
    let app = App::new();
    let (id, token) = app.device(USER, "Phone").await;
    let (mine, admin_token) = app.device(ADMIN, "Laptop").await;
    let disabled = app.post(ADMIN, "/account/users/2/disable", &[]).await;
    assert!(!disabled.status.is_client_error(), "{}", disabled.body);
    assert_eq!(app.state.devices.find(&token), None);
    assert_eq!(app.state.devices.find(&admin_token), Some(mine));
    app.post(ADMIN, "/account/users/2/enable", &[]).await;
    assert_eq!(app.state.devices.find(&token), Some(id));
}
