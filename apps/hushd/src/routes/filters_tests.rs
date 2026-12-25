use crate::routes::support_tests::{ADMIN, App, ListServer, Page, form, request};
use axum::http::StatusCode;
use std::sync::atomic::Ordering;
use std::time::Duration;
use ui::Lang;

const LIST: &str = "ads.example\n/regex/\n";

async fn rule(app: &App, domain: &str, kind: &str) -> Page {
    let fields = [("domain", domain), ("kind", kind), ("back", "/filters")];
    app.post(ADMIN, "/rules", &fields).await
}

async fn add_list(app: &App, name: &str, url: &str) -> Page {
    app.post(ADMIN, "/lists", &[("name", name), ("url", url)])
        .await
}

async fn added_list(app: &App) -> (ListServer, i64) {
    let server = ListServer::start(LIST);
    let response = add_list(app, "Test", &server.url).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
    (server, app.number("SELECT id FROM lists"))
}

#[tokio::test]
async fn blocking_a_domain_works_at_once_and_says_so() {
    let app = App::new();
    let response = rule(&app, " Ads.Example.COM. ", "block").await;
    response.assert_redirect("/filters", &[("ruled", "ads.example.com")]);
    assert!(app.blocks("x.ads.example.com"));
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("所有裝置都已封鎖 ads.example.com，包含子網域。");
}

#[tokio::test]
async fn allowing_a_domain_says_so() {
    let app = App::new();
    let response = rule(&app, "ok.example", "allow").await;
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("所有裝置都已放行 ok.example，包含子網域。");
    assert!(!app.blocks("ok.example"));
}

#[tokio::test]
async fn a_block_under_an_allowed_parent_says_it_stays_allowed() {
    let app = App::new();
    rule(&app, "example.com", "allow").await;
    let response = rule(&app, "ads.example.com", "block").await;
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已封鎖 ads.example.com，但 example.com 已放行，所以仍然放行。");
}

#[tokio::test]
async fn deleting_a_rule_removes_it() {
    let app = App::new();
    rule(&app, "ads.example.com", "block").await;
    let response = rule(&app, "ads.example.com", "delete").await;
    response.assert_redirect("/filters", &[("unruled", "ads.example.com")]);
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已刪除 ads.example.com 的規則。");
    page.assert_shows("還沒有自己的網域。");
    assert!(!app.blocks("ads.example.com"));
}

#[tokio::test]
async fn a_made_up_success_code_claims_nothing() {
    let app = App::new();
    for query in ["ruled=no.example", "added=99", "updated=99"] {
        let page = app.get(ADMIN, &format!("/filters?{query}")).await;
        assert!(!page.body.contains(r#"role="status""#), "{query}");
    }
    let (_server, id) = added_list(&app).await;
    for query in ["removed=Test".to_owned(), format!("removed=Test&list={id}")] {
        let page = app.get(ADMIN, &format!("/filters?{query}")).await;
        page.assert_hides("已刪除「Test」。");
    }
}

#[tokio::test]
async fn a_bad_domain_is_rejected_and_kept_in_the_field() {
    let app = App::new();
    let cases = [
        ("nas", "網域格式不對，例如 ads.example.com。"),
        ("a b.example", "網域格式不對，例如 ads.example.com。"),
        ("例子.example", "網域要用 xn-- 開頭的形式。"),
    ];
    for (domain, message) in cases {
        let response = rule(&app, domain, "block").await;
        response.assert_rejected(message);
        assert!(response.body.contains(&format!(r#"value="{domain}""#)));
    }
    assert_eq!(app.count("domain_rules"), 0);
}

#[tokio::test]
async fn the_domain_after_the_10000th_is_rejected() {
    let app = App::new();
    app.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
         INSERT INTO domain_rules (domain, action) SELECT 'd' || i || '.example', 'block' FROM n",
    );
    let response = rule(&app, "one.example", "block").await;
    response.assert_rejected("自己的網域最多");
    assert_eq!(app.count("domain_rules"), 10_000);
}

#[tokio::test]
async fn back_never_leaves_the_app() {
    let app = App::new();
    for back in ["https://evil.example/", "//evil.example", "/account"] {
        let fields = [("domain", "a.example"), ("kind", "block"), ("back", back)];
        let response = app.post(ADMIN, "/rules", &fields).await;
        assert_eq!(response.location().0, "/filters", "{back}");
    }
}

#[tokio::test]
async fn a_rule_from_the_logs_returns_to_the_same_filters() {
    let app = App::new();
    let back = "/logs?q=ads&result=block";
    let fields = [("domain", "ads.example"), ("kind", "block"), ("back", back)];
    let response = app.post(ADMIN, "/rules", &fields).await;
    response.assert_redirect(
        "/logs",
        &[("q", "ads"), ("result", "block"), ("ruled", "ads.example")],
    );
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("所有裝置都已封鎖 ads.example，包含子網域。");
}

#[tokio::test]
async fn a_rule_error_from_the_logs_shows_the_logs_with_the_filters() {
    let app = App::new();
    let back = "/logs?q=printer&result=block";
    let fields = [("domain", "nas"), ("kind", "block"), ("back", back)];
    let response = app.post(ADMIN, "/rules", &fields).await;
    response.assert_rejected("網域格式不對");
    assert!(response.body.contains(r#"value="printer""#));
    assert!(response.body.contains(r#"action="/logs""#));
}

#[tokio::test]
async fn an_added_list_is_in_use_and_counted() {
    let app = App::new();
    let server = ListServer::start(LIST);
    let response = add_list(&app, "Test", &server.url).await;
    let id = app.number("SELECT id FROM lists").to_string();
    response.assert_redirect("/filters", &[("added", &id)]);
    assert!(app.blocks("ads.example"));
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已加入「Test」，所有裝置立即生效。");
    page.assert_shows("1 個網域");
    page.assert_shows("略過 1 條看不懂的規則");
    page.assert_shows(&server.url);
}

#[tokio::test]
async fn a_list_that_cannot_be_added_says_why_and_keeps_the_fields() {
    let app = App::new();
    let server = ListServer::start("<html>\n<body>login</body>\n</html>\n");
    let response = add_list(&app, "Bad", &server.url).await;
    response.assert_rejected("無法加入「Bad」：裡面沒有可用的規則");
    assert!(response.body.contains(r#"value="Bad""#));
    assert!(
        response
            .body
            .contains(&format!(r#"value="{}""#, server.url))
    );
    server.answer("404 Not Found", "");
    let response = add_list(&app, "Bad", &server.url).await;
    response.assert_rejected("無法加入「Bad」：");
    response.assert_shows("404");
    assert_eq!(app.count("lists"), 0);
}

#[tokio::test]
async fn a_list_needs_a_name_and_an_http_address() {
    let app = App::new();
    let response = add_list(&app, "  ", "http://127.0.0.1:1/x").await;
    response.assert_rejected("請輸入名稱。");
    for url in ["ftp://example.com/x", "not a url"] {
        let response = add_list(&app, "Kept", url).await;
        response.assert_rejected("網址無效，請輸入 http 或 https 網址");
        assert!(response.body.contains(r#"value="Kept""#));
    }
    assert_eq!(app.count("lists"), 0);
}

#[tokio::test]
async fn the_same_list_cannot_be_added_twice() {
    let app = App::new();
    let (server, _id) = added_list(&app).await;
    let response = add_list(&app, "Again", &server.url).await;
    response.assert_rejected("已經加入過這份清單。");
    assert_eq!(app.count("lists"), 1);
}

#[tokio::test]
async fn the_21st_list_is_rejected() {
    let app = App::new();
    app.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20)
         INSERT INTO lists (name, url, fetched_at, attempted_at, rules, skipped)
         SELECT 'l' || i, 'http://127.0.0.1:1/' || i, 0, 0, 1, 0 FROM n",
    );
    let server = ListServer::start(LIST);
    let response = add_list(&app, "One", &server.url).await;
    response.assert_rejected("攔截清單最多 20 份");
    assert_eq!(app.count("lists"), 20);
}

#[tokio::test]
async fn common_lists_are_offered_until_they_are_added() {
    let app = App::new();
    let page = app.get(ADMIN, "/filters").await;
    let names = [
        "OISD small",
        "HaGeZi Multi Normal",
        "AdGuard DNS filter",
        "StevenBlack hosts",
        "HaGeZi Threat Intelligence mini",
    ];
    for name in names {
        page.assert_shows(name);
    }
    assert!(
        page.body
            .contains(r#"name="common" value="https://small.oisd.nl""#)
    );
    app.execute(
        "INSERT INTO lists (name, url, fetched_at, attempted_at, rules, skipped)
         VALUES ('Mine', 'https://small.oisd.nl', 0, 0, 1, 0)",
    );
    let page = app.get(ADMIN, "/filters").await;
    assert!(
        !page
            .body
            .contains(r#"name="common" value="https://small.oisd.nl""#)
    );
    let fields = [("common", "https://small.oisd.nl")];
    let response = app.post(ADMIN, "/lists", &fields).await;
    response.assert_rejected("已經加入過這份清單。");
}

#[tokio::test]
async fn updating_a_list_brings_in_the_new_rules() {
    let app = App::new();
    let (server, id) = added_list(&app).await;
    server.answer("200 OK", "new.example\n");
    let response = app.post(ADMIN, &format!("/lists/{id}/update"), &[]).await;
    response.assert_redirect("/filters", &[("updated", &id.to_string())]);
    assert!(app.blocks("new.example"));
    assert!(!app.blocks("ads.example"));
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("「Test」已更新。");
}

#[tokio::test]
async fn a_failed_update_keeps_the_old_list_and_warns_the_admin() {
    let app = App::new();
    let (server, id) = added_list(&app).await;
    server.answer("500 Internal Server Error", "");
    let response = app.post(ADMIN, &format!("/lists/{id}/update"), &[]).await;
    response.assert_rejected("無法更新「Test」：");
    response.assert_shows("目前沿用舊的清單。");
    response.assert_shows("更新失敗");
    assert!(app.blocks("ads.example"));
    let home = app.get(ADMIN, "/").await;
    home.assert_shows("「Test」更新失敗，目前沿用舊的清單。");
    let home = app.get("bob", "/").await;
    home.assert_hides("更新失敗");
}

#[tokio::test]
async fn deleting_a_list_removes_its_rules() {
    let app = App::new();
    let (_server, id) = added_list(&app).await;
    let response = app.post(ADMIN, &format!("/lists/{id}/delete"), &[]).await;
    let list = id.to_string();
    response.assert_redirect("/filters", &[("removed", "Test"), ("list", &list)]);
    assert!(!app.blocks("ads.example"));
    assert_eq!(app.count("lists"), 0);
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已刪除「Test」。");
}

#[tokio::test]
async fn deleting_one_of_two_lists_with_the_same_name_says_so() {
    let app = App::new();
    let (_server, id) = added_list(&app).await;
    app.execute(
        "INSERT INTO lists (name, url, fetched_at, attempted_at, rules, skipped)
         VALUES ('Test', 'https://lists.example/other', 0, 0, 1, 0)",
    );
    let response = app.post(ADMIN, &format!("/lists/{id}/delete"), &[]).await;
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("已刪除「Test」。");
}

#[tokio::test]
async fn a_rejected_field_has_the_focus() {
    let app = App::new();
    let cases = [
        ("/rules", [("kind", "block"), ("domain", "nas")], "domain"),
        (
            "/lists",
            [("name", ""), ("url", "https://a.example")],
            "name",
        ),
        ("/lists", [("name", "A"), ("url", "ftp://a.example")], "url"),
    ];
    for (path, fields, field) in cases {
        let page = app.post(ADMIN, path, &fields).await;
        assert_eq!(page.body.matches(" autofocus").count(), 1, "{field}");
        let before = page.body.split(" autofocus").next().unwrap();
        let input = &before[before.rfind("<input").unwrap()..];
        assert!(input.contains(&format!(r#"name="{field}""#)), "{input}");
    }
    let page = app.get(ADMIN, "/filters").await;
    assert!(!page.body.contains("autofocus"));
}

#[tokio::test]
async fn a_common_list_error_is_right_below_the_title() {
    let app = App::new();
    app.execute(
        "INSERT INTO lists (name, url, fetched_at, attempted_at, rules, skipped)
         VALUES ('Mine', 'https://small.oisd.nl', 0, 0, 1, 0)",
    );
    let fields = [("common", "https://small.oisd.nl")];
    let page = app.post(ADMIN, "/lists", &fields).await;
    let after_title = page.body.split("</h1>").nth(1).unwrap();
    assert!(
        after_title.starts_with(r#"<p role="alert">"#),
        "{after_title}"
    );
}

#[tokio::test]
async fn reopening_the_address_of_a_form_leads_to_the_page() {
    let app = App::new();
    for path in ["/rules", "/lists", "/lists/1/update", "/lists/1/delete"] {
        let response = app.get(ADMIN, path).await;
        response.assert_redirect("/filters", &[]);
    }
}

#[tokio::test]
async fn an_unknown_list_changes_nothing() {
    let app = App::new();
    let (_server, _id) = added_list(&app).await;
    for action in ["update", "delete"] {
        let response = app.post(ADMIN, &format!("/lists/999/{action}"), &[]).await;
        assert!(!response.status.is_server_error(), "{action}");
    }
    assert_eq!(app.count("lists"), 1);
}

#[tokio::test]
async fn a_second_waiting_list_request_is_told_to_try_later() {
    let app = App::new();
    let (server, id) = added_list(&app).await;
    server.hold.store(true, Ordering::SeqCst);
    let update = format!("/lists/{id}/update");
    let spawn = || {
        let router = app.router.clone();
        let request = form(request(ADMIN, "POST", &update, Lang::ZhHant), &[]);
        tokio::spawn(crate::routes::support_tests::send(router, request))
    };
    let running = spawn();
    while server.requests.load(Ordering::SeqCst) < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let waiting = spawn();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let third = tokio::time::timeout(Duration::from_secs(5), app.post(ADMIN, &update, &[]));
    let third = third.await.expect("an answer without waiting");
    third.assert_rejected("另一份清單正在更新，請稍後再試。");
    server.hold.store(false, Ordering::SeqCst);
    for task in [running, waiting] {
        assert_eq!(task.await.unwrap().status, StatusCode::SEE_OTHER);
    }
}

#[tokio::test]
async fn a_success_code_that_the_state_denies_claims_nothing() {
    let app = App::new();
    rule(&app, "kept.example", "block").await;
    let (server, id) = added_list(&app).await;
    server.answer("500 Internal Server Error", "");
    app.post(ADMIN, &format!("/lists/{id}/update"), &[]).await;
    for query in ["unruled=kept.example".to_owned(), format!("updated={id}")] {
        let page = app.get(ADMIN, &format!("/filters?{query}")).await;
        assert!(!page.body.contains(r#"role="status""#), "{query}");
    }
}
