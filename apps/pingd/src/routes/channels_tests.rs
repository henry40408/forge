use crate::routes::support_tests::{
    ADMIN, App, NTFY, NTFY_TOKEN, PUSHOVER_TOKEN, Page, State, USER, USER_KEY, answering,
};
use axum::http::StatusCode;
use ui::Lang;

fn seeded() -> (App, i64) {
    let app = App::new();
    app.services();
    let project = app.project(USER, "nas");
    (app, project)
}

fn channels(project: i64) -> String {
    format!("/projects/{project}/channels")
}

fn fields<'a>(kind: &'a str, name: &'a str, target: &'a str) -> [(&'a str, &'a str); 3] {
    [("kind", kind), ("name", name), ("target", target)]
}

fn channel_id(app: &App, name: &str) -> i64 {
    app.number(&format!("SELECT id FROM channels WHERE name = '{name}'"))
}

#[tokio::test]
async fn without_channels_the_page_says_nobody_is_notified() {
    let (app, project) = seeded();
    let page = app.get(USER, &channels(project)).await;
    page.assert_shows("還沒有通知管道，所以不會收到通知。");
    page.assert_shows("新增通知管道");
    page.assert_shows("在 ntfy app 訂閱同一個 topic。");
    page.assert_shows(&format!("server 是 {NTFY}。"));
    page.assert_field("kind", "ntfy");
    page.assert_hides("現有的檢查全部啟用");
    page.assert_lacks(NTFY_TOKEN);
}

#[tokio::test]
async fn the_kind_buttons_change_the_form_without_javascript() {
    let (app, project) = seeded();
    app.check(project, "job", State::New);
    let path = channels(project);
    let ntfy = app.get(USER, &path).await;
    ntfy.assert_shows("Topic");
    ntfy.assert_hides("User key");
    ntfy.assert_shows("現有的檢查全部啟用");
    let apply = ntfy.tag("input", &[("name", "apply")]).unwrap();
    assert!(apply.contains("checked"), "{apply}");
    let button = ntfy
        .tag("button", &[("name", "kind"), ("value", "pushover")])
        .unwrap();
    assert!(button.contains(r#"aria-pressed="false""#), "{button}");
    let pushover = app.get(USER, &format!("{path}?kind=pushover")).await;
    pushover.assert_shows("User key");
    pushover.assert_shows("登入 pushover.net 後，在首頁右上角。30 個字元。");
    pushover.assert_field("kind", "pushover");
}

#[tokio::test]
async fn a_kind_the_admin_has_not_set_up_cannot_be_added() {
    let (app, project) = seeded();
    app.execute("UPDATE settings SET pushover_token = NULL");
    let own = app.project(ADMIN, "admins");
    let path = format!("{}?kind=pushover", channels(project));
    let user = app.get(USER, &path).await;
    user.assert_shows("還沒有設定 Pushover，不能新增。");
    user.assert_shows("請 admin 設定。");
    user.assert_hides("User key");
    let path = format!("{}?kind=pushover", channels(own));
    let admin = app.get(ADMIN, &path).await;
    admin.assert_shows("到通知服務設定。");
    admin.assert_has(r#"href="/settings""#);
    let fields = fields("pushover", "key", USER_KEY);
    let response = app.post(USER, &channels(project), &fields).await;
    assert!(response.status.is_client_error(), "{}", response.status);
    assert_eq!(app.count("channels"), 0);
}

#[tokio::test]
async fn an_added_channel_is_confirmed_and_turned_on_for_existing_checks() {
    let (app, project) = seeded();
    app.check(project, "one", State::New);
    app.check(project, "two", State::Paused);
    let mut fields = fields("ntfy", "  My   phone ", "nas_alerts-1").to_vec();
    fields.push(("apply", "1"));
    let response = app.post(USER, &channels(project), &fields).await;
    let id = channel_id(&app, "My phone");
    response.assert_redirect(&channels(project), &[("added", &id.to_string())]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已新增「My phone」。按「測試」確認收得到。");
    page.assert_shows("ntfy · nas_alerts-1 · 2 個檢查使用");
    assert_eq!(app.count("check_channels"), 2);
    assert_eq!(app.number("SELECT lang FROM channels"), 2);
}

#[tokio::test]
async fn an_added_channel_can_stay_off_and_speaks_the_language_of_the_page() {
    let (app, project) = seeded();
    app.check(project, "one", State::New);
    let fields = fields("pushover", "push", USER_KEY);
    let response = app
        .post_in(USER, &channels(project), &fields, Lang::En)
        .await;
    let page = app.follow_in(USER, &response, Lang::En).await;
    page.assert_shows("\"push\" added. Press \"Test\" to see whether it arrives.");
    page.assert_shows("used by 0 checks");
    assert_eq!(app.count("check_channels"), 0);
    assert_eq!(app.number("SELECT lang FROM channels"), 1);
}

#[tokio::test]
async fn a_bad_channel_is_refused_and_kept() {
    let (app, project) = seeded();
    app.ntfy(project, "taken");
    let long_name = "n".repeat(81);
    let long_topic = "t".repeat(65);
    let topic = "Topic 只能用英文字母、數字、- 和 _，最多 64 個字元。";
    let key = "User key 是 30 個英文字母和數字。";
    let short_key = "k".repeat(29);
    let long_key = "k".repeat(31);
    let dashed_key = format!("{}-", "k".repeat(29));
    let cases = [
        ("ntfy", "", "alerts", "請輸入名稱。"),
        ("ntfy", long_name.as_str(), "alerts", "名稱最多 80 個字元。"),
        ("ntfy", "taken", "alerts", "這個名稱已經用過了。"),
        ("ntfy", "new", "bad topic", topic),
        ("ntfy", "new", "<i>\"", topic),
        ("ntfy", "new", long_topic.as_str(), topic),
        ("pushover", "new", short_key.as_str(), key),
        ("pushover", "new", long_key.as_str(), key),
        ("pushover", "new", dashed_key.as_str(), key),
    ];
    for (kind, name, target, message) in cases {
        let fields = fields(kind, name, target);
        let page = app.post(USER, &channels(project), &fields).await;
        page.assert_rejected(message);
        page.assert_field("name", name);
        page.assert_field("target", target);
        page.assert_field("kind", kind);
        page.assert_lacks("<i>");
    }
    assert_eq!(app.count("channels"), 1);
}

#[tokio::test]
async fn a_project_has_at_most_10_channels() {
    let (app, project) = seeded();
    for number in 0..9 {
        app.ntfy(project, &format!("c{number}"));
    }
    let tenth = fields("ntfy", "tenth", "alerts");
    let response = app.post(USER, &channels(project), &tenth).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let eleventh = fields("ntfy", "eleventh", "alerts");
    let page = app.post(USER, &channels(project), &eleventh).await;
    page.assert_rejected("一個專案最多 10 個通知管道。");
    assert_eq!(app.count("channels"), 10);
}

#[tokio::test]
async fn the_list_is_by_name_and_hides_the_middle_of_a_user_key() {
    let (app, project) = seeded();
    app.pushover(project, "b-push");
    let phone = app.ntfy(project, "a-phone");
    let check = app.check(project, "job", State::New);
    app.enable(check, phone);
    let page = app.get(USER, &channels(project)).await;
    page.assert_in_order(&["a-phone", "1 個檢查使用", "b-push", "0 個檢查使用"]);
    page.assert_shows("Pushover · uQiR…VRsG");
    page.assert_lacks(USER_KEY);
    page.assert_lacks(PUSHOVER_TOKEN);
    page.assert_has(&format!(r#"action="/channels/{phone}/"#));
    let english = app.get_in(USER, &channels(project), Lang::En).await;
    english.assert_shows("used by 1 check");
    english.assert_hides("used by 1 checks");
}

#[tokio::test]
async fn a_channel_can_be_deleted() {
    let (app, project) = seeded();
    let phone = app.ntfy(project, "phone");
    let check = app.check(project, "job", State::Failed);
    app.enable(check, phone);
    app.delivery(phone, check);
    let response = app
        .post(USER, &format!("/channels/{phone}/delete"), &[])
        .await;
    response.assert_redirect(&channels(project), &[("deleted", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已刪除通知管道。");
    for table in ["channels", "check_channels", "deliveries"] {
        assert_eq!(app.count(table), 0, "{table}");
    }
    app.get(USER, &channels(project))
        .await
        .assert_hides("已刪除通知管道");
}

#[tokio::test]
async fn delivery_problems_are_shown_on_the_channel() {
    let (app, project) = seeded();
    let phone = app.ntfy(project, "phone");
    let cases = [
        (1, "傳送失敗：server 沒有回應"),
        (2, "傳送失敗：憑證無效"),
        (1500, "傳送失敗：server 回覆 HTTP 500"),
        (2400, "傳送失敗：Pushover 拒絕（HTTP 400）"),
        (3, "重試 24 小時後放棄"),
    ];
    for (code, message) in cases {
        app.problem(phone, code);
        let page = app.get(USER, &channels(project)).await;
        page.assert_state("div", " error", message);
    }
}

#[tokio::test]
async fn waiting_and_refused_notifications_are_counted() {
    let (app, project) = seeded();
    let phone = app.ntfy(project, "phone");
    let first = app.check(project, "one", State::Failed);
    let second = app.check(project, "two", State::Failed);
    let path = channels(project);
    app.problem(phone, 1);
    app.delivery(phone, first);
    app.delivery(phone, second);
    app.get(USER, &path)
        .await
        .assert_shows("2 則通知等待重試，最多 24 小時");
    app.problem(phone, 2400);
    app.get(USER, &path)
        .await
        .assert_shows("2 則通知沒有送達。確認 user key，再按「測試」重送。");
    app.execute(&format!("DELETE FROM deliveries WHERE check_id = {second}"));
    app.get_in(USER, &path, Lang::En).await.assert_shows(
        "1 notification was not delivered. Check the user key, then press \"Test\" to send again.",
    );
    app.problem(phone, 1);
    app.get_in(USER, &path, Lang::En)
        .await
        .assert_shows("1 notification waits for another try, for up to 24 hours");
}

async fn press_test(app: &App, project: i64, channel: i64, result: &[(&str, &str)]) -> String {
    let path = format!("/channels/{channel}/test");
    let response = app.post(USER, &path, &[]).await;
    let id = channel.to_string();
    let mut expected = vec![("tested", id.as_str())];
    expected.extend_from_slice(result);
    response.assert_redirect(&channels(project), &expected);
    app.follow(USER, &response).await.text()
}

#[tokio::test]
async fn a_test_that_arrives_is_confirmed_and_the_next_one_must_wait() {
    let (app, project) = seeded();
    let server = answering("200 OK");
    app.execute(&format!("UPDATE settings SET ntfy_url = '{server}'"));
    let phone = app.ntfy(project, "phone");
    let first = press_test(&app, project, phone, &[("result", "ok")]).await;
    assert!(first.contains("已送出測試通知到「phone」。"), "{first}");
    let second = press_test(&app, project, phone, &[("result", "soon")]).await;
    assert!(
        second.contains("請稍後再試，兩次測試至少隔 10 秒。"),
        "{second}"
    );
}

#[tokio::test]
async fn a_pushover_test_that_arrives_is_confirmed() {
    let app = App::with_pushover(&answering("200 OK"));
    app.services();
    let project = app.project(USER, "nas");
    let push = app.pushover(project, "push");
    let page = press_test(&app, project, push, &[("result", "ok")]).await;
    assert!(page.contains("已送出測試通知到「push」。"), "{page}");
}

#[tokio::test]
async fn a_test_that_does_not_arrive_is_reported() {
    let (app, project) = seeded();
    let server = answering("500 Internal Server Error");
    app.execute(&format!("UPDATE settings SET ntfy_url = '{server}'"));
    let phone = app.ntfy(project, "phone");
    let failed = [("result", "failed"), ("why", "1500")];
    let page = press_test(&app, project, phone, &failed).await;
    let message = "測試通知送不到「phone」：server 回覆 HTTP 500。";
    assert!(page.contains(message), "{page}");
}

#[tokio::test]
async fn a_service_that_is_not_set_up_cannot_be_tested() {
    let (app, project) = seeded();
    app.execute("UPDATE settings SET ntfy_url = NULL, pushover_token = NULL");
    let phone = app.ntfy(project, "phone");
    let push = app.pushover(project, "push");
    let ntfy = press_test(&app, project, phone, &[("result", "unset")]).await;
    assert!(ntfy.contains("ntfy 還沒有設定，不能測試。"), "{ntfy}");
    let pushover = press_test(&app, project, push, &[("result", "unset")]).await;
    assert!(
        pushover.contains("Pushover 還沒有設定，不能測試。"),
        "{pushover}"
    );
}

#[tokio::test]
async fn a_code_without_a_matching_channel_shows_nothing() {
    let (app, project) = seeded();
    let phone = app.ntfy(project, "phone");
    let elsewhere = app.project(USER, "other project");
    let foreign = app.ntfy(elsewhere, "foreign");
    let queries = [
        "added=999".to_owned(),
        format!("added={foreign}"),
        "tested=999&result=ok".to_owned(),
        format!("tested={foreign}&result=ok"),
        format!("tested={foreign}&result=failed"),
        format!("tested={phone}&result=nonsense"),
        format!("tested={phone}&result=unset"),
    ];
    for query in queries {
        let page = app
            .get(USER, &format!("{}?{query}", channels(project)))
            .await;
        page.assert_ok();
        page.assert_lacks(r#"role="status""#);
        page.assert_hides("foreign");
        page.assert_hides("已新增「");
        page.assert_hides("測試通知送");
        page.assert_hides("不能測試");
    }
}

#[tokio::test]
async fn a_failed_test_says_why_as_an_alert() {
    let (app, project) = seeded();
    let phone = app.ntfy(project, "phone");
    let cases = [
        (1, "server 沒有回應"),
        (2, "憑證無效"),
        (1403, "server 回覆 HTTP 403"),
        (2400, "Pushover 拒絕（HTTP 400）"),
    ];
    for (code, reason) in cases {
        let path = format!(
            "{}?tested={phone}&result=failed&why={code}",
            channels(project)
        );
        let page = app.get(USER, &path).await;
        let message = format!("測試通知送不到「phone」：{reason}。");
        page.assert_has(&format!(r#"<p role="alert">{message}</p>"#));
        page.assert_lacks(r#"role="status""#);
    }
}

#[tokio::test]
async fn a_refused_channel_keeps_the_choice_for_existing_checks() {
    let (app, project) = seeded();
    app.check(project, "one", State::New);
    app.ntfy(project, "taken");
    for apply in [None, Some("1")] {
        let mut fields = fields("ntfy", "taken", "alerts").to_vec();
        fields.extend(apply.map(|value| ("apply", value)));
        let page = app.post(USER, &channels(project), &fields).await;
        let checkbox = page.tag("input", &[("name", "apply")]).unwrap();
        assert_eq!(checkbox.contains("checked"), apply.is_some(), "{checkbox}");
    }
}

#[tokio::test]
async fn a_refused_channel_opens_at_the_form() {
    let (app, project) = seeded();
    app.get(USER, &channels(project))
        .await
        .assert_lacks("autofocus");
    let refused = fields("ntfy", " ", "alerts");
    let page = app.post(USER, &channels(project), &refused).await;
    assert_told_at(&page, "name");
    let refused = fields("ntfy", "new", "bad topic");
    let page = app.post(USER, &channels(project), &refused).await;
    assert_told_at(&page, "target");
}

fn assert_told_at(page: &Page, field: &str) {
    assert_eq!(page.body.matches(" autofocus").count(), 1);
    assert_eq!(page.body.matches(r#"aria-invalid="true""#).count(), 1);
    page.assert_has(&format!(r#"<p role="alert" id="{field}-error">"#));
    let input = page.tag("input", &[("name", field)]).unwrap();
    assert!(input.contains(" autofocus"), "{input}");
    assert!(input.contains(r#"aria-invalid="true""#), "{input}");
    let described = format!(r#"aria-describedby="{field}-error"#);
    assert!(input.contains(&described), "{input}");
}
