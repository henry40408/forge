use crate::routes::support_tests::{ADMIN, App, DAY, HOUR, NOW, OTHER, Page, State, USER, moment};
use axum::http::StatusCode;
use ui::Lang;

fn project_id(app: &App, name: &str) -> i64 {
    app.number(&format!("SELECT id FROM projects WHERE name = '{name}'"))
}

#[tokio::test]
async fn a_new_project_opens_with_a_confirmation() {
    let app = App::new();
    let response = app
        .post(USER, "/projects", &[("name", "  Home \t  NAS ")])
        .await;
    let id = project_id(&app, "Home NAS");
    response.assert_redirect(&format!("/projects/{id}"), &[("added", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已新增專案。接著新增通知管道，再新增檢查。");
    page.assert_shows("Home NAS");
    let plain = app.get(USER, &format!("/projects/{id}")).await;
    plain.assert_hides("已新增專案");
    plain.assert_lacks(r#"role="status""#);
    let english = app
        .get_in(USER, &format!("/projects/{id}?added=1"), Lang::En)
        .await;
    english.assert_shows("Project added. Now add a channel, then a check.");
}

#[tokio::test]
async fn a_bad_project_name_is_refused_and_kept() {
    let app = App::new();
    let taken = r#"<b>"x"&"#;
    app.project(USER, taken);
    let long = "n".repeat(81);
    let cases = [
        ("   ", "請輸入名稱。"),
        (long.as_str(), "名稱最多 80 個字元。"),
        (taken, "這個名稱已經用過了。"),
    ];
    for (typed, message) in cases {
        let page = app.post(USER, "/projects", &[("name", typed)]).await;
        page.assert_rejected(message);
        page.assert_field("name", typed);
        page.assert_lacks("<b>");
    }
    let control = app.post(USER, "/projects", &[("name", "a\u{7}b")]).await;
    assert_eq!(control.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.count("projects"), 1);
    let english = app
        .post_in(USER, "/projects", &[("name", "")], Lang::En)
        .await;
    english.assert_rejected("Enter a name.");
}

#[tokio::test]
async fn names_of_80_characters_and_names_of_other_users_are_accepted() {
    let app = App::new();
    app.project(OTHER, "Shared name");
    for name in ["Shared name".to_owned(), "字".repeat(80)] {
        let response = app.post(USER, "/projects", &[("name", &name)]).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{name}");
    }
    assert_eq!(app.count("projects"), 3);
}

#[tokio::test]
async fn a_user_has_at_most_20_projects() {
    let app = App::new();
    for number in 0..19 {
        app.project(USER, &format!("p{number}"));
    }
    let last = app.post(USER, "/projects", &[("name", "twentieth")]).await;
    assert_eq!(last.status, StatusCode::SEE_OTHER);
    let page = app.post(USER, "/projects", &[("name", "one more")]).await;
    page.assert_rejected("最多 20 個專案。");
    page.assert_field("name", "one more");
    assert_eq!(app.count("projects"), 20);
    let other = app.post(OTHER, "/projects", &[("name", "mine")]).await;
    assert_eq!(other.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_project_can_be_renamed() {
    let app = App::new();
    let id = app.project(USER, "Old");
    let settings = app.get(USER, &format!("/projects/{id}/settings")).await;
    settings.assert_field("name", "Old");
    settings.assert_shows("更改名稱");
    settings.assert_shows("檢查、紀錄和通知管道會一起刪除，回報網址立即失效。");
    let path = format!("/projects/{id}/rename");
    let response = app.post(USER, &path, &[("name", "New")]).await;
    response.assert_redirect(&format!("/projects/{id}/settings"), &[("renamed", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("名稱已改為「New」。");
    page.assert_field("name", "New");
    let same = app.post(USER, &path, &[("name", "New")]).await;
    assert_eq!(same.status, StatusCode::SEE_OTHER);
    let plain = app.get(USER, &format!("/projects/{id}/settings")).await;
    plain.assert_lacks(r#"role="status""#);
    let unknown = app
        .get(USER, &format!("/projects/{id}/settings?renamed=0"))
        .await;
    unknown.assert_lacks(r#"role="status""#);
}

#[tokio::test]
async fn a_bad_new_name_is_refused_and_kept() {
    let app = App::new();
    let id = app.project(USER, "Old");
    app.project(USER, "Taken");
    let long = "n".repeat(81);
    let cases = [
        ("", "請輸入名稱。"),
        (long.as_str(), "名稱最多 80 個字元。"),
        ("Taken", "這個名稱已經用過了。"),
    ];
    for (typed, message) in cases {
        let page = app
            .post(USER, &format!("/projects/{id}/rename"), &[("name", typed)])
            .await;
        page.assert_rejected(message);
        page.assert_field("name", typed);
    }
    assert_eq!(project_id(&app, "Old"), id);
}

#[tokio::test]
async fn deleting_a_project_asks_first_and_takes_everything_with_it() {
    let app = App::new();
    let id = app.project(USER, "Doomed");
    app.project(USER, "Kept");
    let channel = app.ntfy(id, "phone");
    let one = app.check(id, "one", State::Failed);
    app.check(id, "two", State::New);
    app.enable(one, channel);
    app.delivery(channel, one);
    let path = format!("/projects/{id}/delete");
    let confirm = app.get(USER, &path).await;
    confirm.assert_shows("刪除「Doomed」？");
    confirm.assert_shows("裡面的 2 個檢查、所有紀錄和 1 個通知管道會一起刪除。");
    confirm.assert_shows("返回");
    confirm.assert_has(&format!(r#"action="{path}""#));
    assert_eq!(app.count("projects"), 2);
    let response = app.post(USER, &path, &[]).await;
    response.assert_redirect("/", &[("deleted", "1")]);
    let home = app.follow(USER, &response).await;
    home.assert_shows("已刪除專案。");
    home.assert_hides("Doomed");
    home.assert_shows("Kept");
    for table in ["channels", "checks", "check_channels", "deliveries"] {
        assert_eq!(app.count(table), 0, "{table}");
    }
    app.get(USER, "/").await.assert_hides("已刪除專案");
}

#[tokio::test]
async fn an_empty_project_says_what_a_check_is() {
    let app = App::new();
    let id = app.project(ADMIN, "Empty");
    let page = app.get(ADMIN, &format!("/projects/{id}")).await;
    page.assert_shows("還沒有檢查。一個檢查監控一個排程工作。");
    page.assert_shows("新增檢查");
    page.assert_has(r#"<p class="meta"><a href="/">總覽</a> · "#);
    page.assert_has(&format!(r#"action="/projects/{id}/new""#));
    page.assert_has(&format!(r#"href="/projects/{id}/channels""#));
    page.assert_has(&format!(r#"href="/projects/{id}/settings""#));
    page.assert_has(r#"href="/""#);
}

#[tokio::test]
async fn bad_checks_come_first_then_by_name() {
    let app = App::new();
    let id = app.project(USER, "nas");
    app.check(id, "a-normal", State::Normal);
    app.check(id, "z-late", State::Late);
    app.check(id, "b-paused", State::Paused);
    app.check(id, "y-failed", State::Failed);
    app.check(id, "c-new", State::New);
    app.check(id, "x-ran-long", State::RanLong);
    app.check(id, "d-running", State::Running);
    let page = app.get(USER, &format!("/projects/{id}")).await;
    page.assert_in_order(&[
        "x-ran-long",
        "y-failed",
        "z-late",
        "a-normal",
        "b-paused",
        "c-new",
        "d-running",
    ]);
}

async fn row_of(state: State) -> Page {
    let app = App::new();
    let id = app.project(USER, "nas");
    app.check(id, "job", state);
    app.get(USER, &format!("/projects/{id}")).await
}

#[tokio::test]
async fn a_new_check_waits_for_its_first_report() {
    let page = row_of(State::New).await;
    page.assert_state("div", " muted", "還沒回報");
    page.assert_shows("第一次回報後開始計時");
}

#[tokio::test]
async fn a_normal_check_shows_the_last_and_next_report() {
    let page = row_of(State::Normal).await;
    page.assert_state("div", "", "正常");
    let last = NOW - HOUR;
    page.assert_shows(&format!(
        "上次 {}，下次 {}",
        moment(last),
        moment(last + DAY)
    ));
}

#[tokio::test]
async fn a_running_check_shows_when_it_must_finish() {
    let page = row_of(State::Running).await;
    page.assert_state("div", "", "執行中");
    let started = NOW - 600;
    page.assert_shows(&format!(
        "{} 開始，最晚 {} 完成",
        moment(started),
        moment(started + HOUR)
    ));
}

#[tokio::test]
async fn a_check_that_ran_too_long_shows_when_it_should_have_finished() {
    let page = row_of(State::RanLong).await;
    page.assert_state("div", " error", "逾時：執行太久");
    let started = NOW - 2 * HOUR;
    page.assert_shows(&format!(
        "{} 開始，應該在 {} 前完成",
        moment(started),
        moment(started + HOUR)
    ));
}

#[tokio::test]
async fn a_failed_check_shows_the_last_and_next_report() {
    let page = row_of(State::Failed).await;
    page.assert_state("div", " error", "失敗");
    let last = NOW - HOUR;
    page.assert_shows(&format!(
        "上次 {}，下次 {}",
        moment(last),
        moment(last + DAY)
    ));
}

#[tokio::test]
async fn an_overdue_check_shows_when_it_should_have_reported() {
    let page = row_of(State::Late).await;
    page.assert_state("div", " error", "逾時：沒有準時回報");
    let last = NOW - 2 * DAY;
    page.assert_shows(&format!(
        "上次 {}，應該在 {} 回報",
        moment(last),
        moment(last + DAY)
    ));
    page.assert_hides("下次");
}

#[tokio::test]
async fn a_paused_check_shows_its_last_report() {
    let page = row_of(State::Paused).await;
    page.assert_state("div", " muted", "已暫停");
    page.assert_shows(&format!("上次 {}，不會通知", moment(NOW - HOUR)));
    page.assert_hides("下次");
    page.assert_hides("沒有啟用通知管道");
}

#[tokio::test]
async fn a_check_paused_before_any_report_says_only_that_nothing_is_sent() {
    let app = App::new();
    let id = app.project(USER, "nas");
    app.check(id, "job", State::New);
    app.execute("UPDATE checks SET paused = 1");
    let page = app.get(USER, &format!("/projects/{id}")).await;
    page.assert_shows("不會通知");
    page.assert_hides("上次");
}

#[tokio::test]
async fn a_check_without_a_next_time_says_so() {
    let app = App::new();
    let id = app.project(USER, "nas");
    app.check(id, "job", State::Normal);
    app.execute("UPDATE checks SET due_at = NULL, deadline_at = NULL");
    let page = app.get(USER, &format!("/projects/{id}")).await;
    page.assert_state("div", "", "正常");
    page.assert_shows(&format!("上次 {}，沒有下次的時間", moment(NOW - HOUR)));
}

#[tokio::test]
async fn a_check_is_overdue_from_the_moment_of_its_deadline() {
    let app = App::new();
    let id = app.project(USER, "nas");
    app.check(id, "job", State::Normal);
    app.execute(&format!("UPDATE checks SET deadline_at = {NOW}"));
    let page = app.get(USER, &format!("/projects/{id}")).await;
    page.assert_state("div", " error", "逾時：沒有準時回報");
}

#[tokio::test]
async fn a_check_without_a_channel_is_pointed_out() {
    let app = App::new();
    let id = app.project(USER, "nas");
    let check = app.check(id, "job", State::Normal);
    let path = format!("/projects/{id}");
    app.get(USER, &path)
        .await
        .assert_shows("沒有啟用通知管道，不會收到通知");
    let channel = app.ntfy(id, "phone");
    app.enable(check, channel);
    app.get(USER, &path).await.assert_hides("沒有啟用通知管道");
}

#[tokio::test]
async fn undelivered_notifications_alert_the_project_page() {
    let app = App::new();
    let id = app.project(USER, "nas");
    let channel = app.ntfy(id, "phone");
    let check = app.check(id, "job", State::Failed);
    app.enable(check, channel);
    let path = format!("/projects/{id}");
    let calm = app.get(USER, &path).await;
    calm.assert_lacks(r#"role="alert""#);
    app.problem(channel, 1);
    let empty = app.get(USER, &path).await;
    empty.assert_has(r#"role="alert""#);
    empty.assert_shows("有通知管道送不出通知。");
    empty.assert_shows("查看通知管道");
    app.delivery(channel, check);
    let waiting = app.get(USER, &path).await;
    waiting.assert_has(r#"role="alert""#);
    waiting.assert_shows("有 1 則通知沒有送達。");
    waiting.assert_shows("查看通知管道");
    let english = app.get_in(USER, &path, Lang::En).await;
    assert_eq!(english.status, StatusCode::OK);
    english.assert_shows("Show channels");
}
