use crate::routes::support_tests::{App, DAY, HOUR, NOW, Page, State, USER, moment};
use axum::http::StatusCode;
use ui::Lang;

type Fields<'a> = Vec<(&'a str, &'a str)>;

fn valid() -> Fields<'static> {
    vec![
        ("name", "backup"),
        ("kind", "every"),
        ("every", "1 天"),
        ("cron", "0 3 * * *"),
        ("zone", "UTC"),
        ("grace", "1 小時"),
        ("limit", "1 小時"),
        ("do", "save"),
    ]
}

fn with<'a>(changes: &[(&'a str, &'a str)]) -> Fields<'a> {
    let mut fields: Fields<'a> = valid();
    for &(name, value) in changes {
        fields.retain(|(key, _)| *key != name);
        fields.push((name, value));
    }
    fields
}

fn switched<'a>(typed: &[(&'a str, &'a str)], (from, to): (&'a str, &'a str)) -> Fields<'a> {
    let mut fields = with(typed);
    fields.retain(|(key, _)| *key != "do" && *key != "kind");
    fields.extend([("kind", from), ("switch", to)]);
    fields
}

fn seeded() -> (App, i64) {
    let app = App::new();
    let project = app.project(USER, "nas");
    (app, project)
}

fn new_path(project: i64) -> String {
    format!("/projects/{project}/new")
}

fn assert_pressed(page: &Page, kind: &str) {
    for (value, pressed) in [("every", kind == "every"), ("cron", kind == "cron")] {
        let button = page
            .tag("button", &[("name", "switch"), ("value", value)])
            .unwrap();
        let wanted = format!(r#"aria-pressed="{pressed}""#);
        assert!(button.contains(&wanted), "{button}");
        assert!(button.contains("formnovalidate"), "{button}");
    }
    page.assert_field("kind", kind);
}

#[tokio::test]
async fn a_new_check_starts_with_defaults() {
    let (app, project) = seeded();
    let page = app.get(USER, &new_path(project)).await;
    page.assert_ok();
    page.assert_has(&format!(r#"action="{}""#, new_path(project)));
    page.assert_field("name", "");
    page.assert_field("every", "1 天");
    page.assert_field("cron", "0 3 * * *");
    page.assert_field("zone", "Asia/Taipei");
    page.assert_field("grace", "1 小時");
    page.assert_field("limit", "1 小時");
    assert_pressed(&page, "every");
    page.assert_shows("從上一次完成開始算。例如 1 天、6 小時或 30 分鐘。");
    page.assert_shows("到了預計時間，最多再等多久。");
    page.assert_shows("預覽接下來 3 次");
    page.assert_hides("接下來 3 次預計的時間");
    page.assert_lacks(r#"role="alert""#);
    let english = app.get_in(USER, &new_path(project), Lang::En).await;
    english.assert_field("every", "1 day");
    english.assert_field("grace", "1 hour");
    english.assert_field("limit", "1 hour");
}

#[tokio::test]
async fn pressing_enter_saves() {
    let (app, project) = seeded();
    let page = app.get(USER, &new_path(project)).await;
    let action = format!(r#"action="{}""#, new_path(project));
    let (_, form) = page.body.split_once(&action).unwrap();
    let (_, button) = form.split_once("<button").unwrap();
    let (button, _) = button.split_once('>').unwrap();
    assert!(button.contains(r#"name="do""#), "{button}");
    assert!(button.contains(r#"value="save""#), "{button}");
}

#[tokio::test]
async fn a_saved_check_is_confirmed_and_uses_every_channel() {
    let (app, project) = seeded();
    app.ntfy(project, "phone");
    app.pushover(project, "push");
    let fields = with(&[
        ("name", "  Nightly   backup "),
        ("every", "1d 12h"),
        ("grace", "30 minutes"),
        ("limit", "2 時"),
    ]);
    let response = app.post(USER, &new_path(project), &fields).await;
    let id = app.number("SELECT id FROM checks WHERE name = 'Nightly backup'");
    response.assert_redirect(&format!("/checks/{id}"), &[("added", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已新增檢查。把下面的指令加到排程工作，第一次回報後開始計時。");
    page.assert_shows("還沒回報");
    let stored = "SELECT count(*) FROM checks
        WHERE by_cron = 0 AND every = 129600 AND grace = 1800 AND run_limit = 7200";
    assert_eq!(app.number(stored), 1);
    assert_eq!(app.count("check_channels"), 2);
    app.get(USER, &format!("/checks/{id}"))
        .await
        .assert_hides("已新增檢查");
}

#[tokio::test]
async fn a_cron_check_is_stored_with_the_zone_as_it_is_spelled() {
    let (app, project) = seeded();
    let fields = with(&[
        ("kind", "cron"),
        ("cron", "0 3 * * mon-fri"),
        ("zone", "asia/taipei"),
    ]);
    let response = app.post(USER, &new_path(project), &fields).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
    assert_eq!(app.number("SELECT by_cron FROM checks"), 1);
    assert_eq!(
        app.string("SELECT cron FROM checks").as_deref(),
        Some("0 3 * * mon-fri")
    );
    assert_eq!(
        app.string("SELECT zone FROM checks").as_deref(),
        Some("Asia/Taipei")
    );
}

#[tokio::test]
async fn switching_the_kind_keeps_what_was_typed_and_stores_nothing() {
    let (app, project) = seeded();
    let typed = [
        ("name", r#"<b>"job""#),
        ("every", "not yet"),
        ("cron", "5 4 * * *"),
        ("zone", "Europe/London"),
        ("grace", "2 h"),
        ("limit", ""),
    ];
    for (from, to) in [("every", "cron"), ("cron", "every")] {
        let fields = switched(&typed, (from, to));
        let page = app.post(USER, &new_path(project), &fields).await;
        page.assert_ok();
        page.assert_lacks(r#"role="alert""#);
        assert_pressed(&page, to);
        for (name, value) in typed {
            page.assert_field(name, value);
        }
    }
    assert_eq!(app.count("checks"), 0);
}

#[tokio::test]
async fn a_preview_shows_three_times_without_a_name_and_stores_nothing() {
    let (app, project) = seeded();
    app.check(project, "taken", State::New);
    let before = app.snapshot();
    for name in ["", "taken"] {
        let fields = with(&[("name", name), ("grace", "junk"), ("do", "preview")]);
        let page = app.post(USER, &new_path(project), &fields).await;
        page.assert_ok();
        page.assert_lacks(r#"role="alert""#);
        page.assert_shows("接下來 3 次預計的時間：");
        page.assert_in_order(&[
            "接下來 3 次預計的時間",
            &moment(NOW + DAY),
            &moment(NOW + 2 * DAY),
            &moment(NOW + 3 * DAY),
        ]);
        page.assert_field("name", name);
        page.assert_field("grace", "junk");
        let button = page
            .tag("button", &[("name", "do"), ("value", "preview")])
            .unwrap();
        assert!(button.contains("formnovalidate"), "{button}");
    }
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn a_cron_preview_follows_the_expression() {
    let (app, project) = seeded();
    let fields = with(&[("kind", "cron"), ("do", "preview")]);
    let page = app.post(USER, &new_path(project), &fields).await;
    let first = 1_800_068_400;
    page.assert_in_order(&[
        "接下來 3 次預計的時間",
        &moment(first),
        &moment(first + DAY),
        &moment(first + 2 * DAY),
    ]);
}

#[tokio::test]
async fn a_preview_of_a_check_counts_from_its_last_end() {
    let (app, project) = seeded();
    let check = app.check(project, "backup", State::Normal);
    let before = app.snapshot();
    let fields = with(&[("every", "6 小時"), ("do", "preview")]);
    let page = app
        .post(USER, &format!("/checks/{check}/edit"), &fields)
        .await;
    let ended = NOW - HOUR;
    page.assert_in_order(&[
        "接下來 3 次預計的時間",
        &moment(ended + 6 * HOUR),
        &moment(ended + 12 * HOUR),
        &moment(ended + 18 * HOUR),
    ]);
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn a_preview_of_a_bad_schedule_shows_the_error() {
    let (app, project) = seeded();
    let fields = with(&[("name", ""), ("every", "soon"), ("do", "preview")]);
    let page = app.post(USER, &new_path(project), &fields).await;
    page.assert_rejected("看不懂間隔「soon」。");
    page.assert_hides("請輸入名稱");
    page.assert_hides("接下來 3 次預計的時間");
}

async fn assert_refused(changes: &[(&str, &str)], message: &str) {
    let (app, project) = seeded();
    app.check(project, "taken", State::New);
    let before = app.snapshot();
    let fields = with(changes);
    let page = app.post(USER, &new_path(project), &fields).await;
    page.assert_rejected(message);
    for (name, value) in fields.iter().filter(|(name, _)| *name != "do") {
        page.assert_field(name, value);
    }
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn a_bad_name_is_refused() {
    assert_refused(&[("name", "")], "請輸入名稱。").await;
    assert_refused(&[("name", &"n".repeat(81))], "名稱最多 80 個字元。").await;
    assert_refused(&[("name", "taken")], "這個名稱已經用過了。").await;
}

#[tokio::test]
async fn an_unreadable_duration_is_refused() {
    let cases = [
        ("every", "soon", "間隔"),
        ("every", "5", "間隔"),
        ("every", "<i>\"", "間隔"),
        ("grace", "x", "寬限時間"),
        ("limit", "1 week", "執行時限"),
    ];
    for (field, typed, label) in cases {
        let message = format!("看不懂{label}「{typed}」。例如 1 天、6 小時或 30 分鐘。");
        assert_refused(&[(field, typed)], &message).await;
    }
}

#[tokio::test]
async fn a_duration_out_of_range_is_refused() {
    let cases = [
        ("every", "0 分鐘", "間隔"),
        ("every", "366 天", "間隔"),
        ("grace", "366 天", "寬限時間"),
        ("limit", "0 m", "執行時限"),
    ];
    for (field, typed, label) in cases {
        let message = format!("{label}最短 1 分鐘，最長 365 天。");
        assert_refused(&[(field, typed)], &message).await;
    }
}

#[tokio::test]
async fn a_bad_cron_or_zone_is_refused() {
    let long = "1,".repeat(60) + "1 * * * *";
    for typed in ["every day", "0 3 * *", "61 * * * *", long.as_str()] {
        let message = format!("看不懂 cron「{typed}」。要有 5 個欄位：分、時、日、月、星期。");
        assert_refused(&[("kind", "cron"), ("cron", typed)], &message).await;
    }
    assert_refused(
        &[("kind", "cron"), ("cron", "0 0 30 2 *")],
        "cron「0 0 30 2 *」沒有符合的日期。",
    )
    .await;
    assert_refused(
        &[("kind", "cron"), ("zone", "Mars/Base")],
        "沒有時區「Mars/Base」。例如 Asia/Taipei。",
    )
    .await;
}

#[tokio::test]
async fn errors_are_in_the_language_of_the_page() {
    let (app, project) = seeded();
    let fields = with(&[("every", "x"), ("grace", "366d"), ("limit", "1h")]);
    let page = app
        .post_in(USER, &new_path(project), &fields, Lang::En)
        .await;
    page.assert_rejected(
        "Cannot read the interval \"x\". For example 1 day, 6 hours or 30 minutes.",
    );
    page.assert_shows("The grace time must be between 1 minute and 365 days.");
}

#[tokio::test]
async fn a_project_has_at_most_100_checks() {
    let (app, project) = seeded();
    for number in 0..99 {
        app.check(project, &format!("c{number}"), State::New);
    }
    let response = app.post(USER, &new_path(project), &valid()).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let fields = with(&[("name", "one more")]);
    let page = app.post(USER, &new_path(project), &fields).await;
    page.assert_rejected("一個專案最多 100 個檢查。");
    assert_eq!(app.count("checks"), 100);
}

#[tokio::test]
async fn the_edit_form_holds_the_check() {
    let (app, project) = seeded();
    let check = app.check(project, "backup", State::Normal);
    app.execute("UPDATE checks SET every = 21600, grace = 1800, run_limit = 172800");
    let path = format!("/checks/{check}/edit");
    let page = app.get(USER, &path).await;
    page.assert_shows("修改「backup」");
    page.assert_has(&format!(r#"action="{path}""#));
    page.assert_field("name", "backup");
    page.assert_field("every", "6 小時");
    page.assert_field("grace", "30 分鐘");
    page.assert_field("limit", "2 天");
    page.assert_has(&format!(r#"href="/checks/{check}""#));
}

#[tokio::test]
async fn an_edit_is_confirmed() {
    let (app, project) = seeded();
    let check = app.check(project, "backup", State::Normal);
    let path = format!("/checks/{check}/edit");
    let fields = with(&[("name", "renamed"), ("every", "2 天")]);
    let response = app.post(USER, &path, &fields).await;
    response.assert_redirect(&format!("/checks/{check}"), &[("saved", "1")]);
    let page = app.follow(USER, &response).await;
    page.assert_shows("已儲存。");
    page.assert_shows("renamed");
    page.assert_shows("每 2 天");
    assert_eq!(app.number("SELECT every FROM checks"), 2 * DAY);
    let same = app.post(USER, &path, &fields).await;
    assert_eq!(same.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_bad_edit_changes_nothing() {
    let (app, project) = seeded();
    let check = app.check(project, "backup", State::Normal);
    app.check(project, "taken", State::New);
    let before = app.snapshot();
    let path = format!("/checks/{check}/edit");
    let page = app.post(USER, &path, &with(&[("name", "taken")])).await;
    page.assert_rejected("這個名稱已經用過了。");
    page.assert_field("name", "taken");
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn a_wrong_cron_and_a_wrong_zone_are_reported_together() {
    let (app, project) = seeded();
    for action in ["save", "preview"] {
        let fields = with(&[
            ("kind", "cron"),
            ("cron", "0 3 * *"),
            ("zone", "Taipei"),
            ("do", action),
        ]);
        let page = app.post(USER, &new_path(project), &fields).await;
        page.assert_rejected("看不懂 cron「0 3 * *」");
        page.assert_shows("沒有時區「Taipei」");
    }
}

#[tokio::test]
async fn each_error_stands_before_its_field_and_marks_it() {
    let (app, project) = seeded();
    let fields = with(&[("grace", "junk"), ("limit", "soon")]);
    let page = app.post(USER, &new_path(project), &fields).await;
    page.assert_in_order(&["寬限時間「junk」", "寬限時間", "執行時限「soon」"]);
    let grace = page.tag("input", &[("name", "grace")]).unwrap();
    assert!(grace.contains(r#"aria-invalid="true""#), "{grace}");
    assert!(grace.contains(r#"aria-describedby="grace-error grace-help""#));
    assert!(grace.contains(" autofocus"), "{grace}");
    let limit = page.tag("input", &[("name", "limit")]).unwrap();
    assert!(limit.contains(r#"aria-invalid="true""#), "{limit}");
    assert!(!limit.contains(" autofocus"), "{limit}");
    let name = page.tag("input", &[("name", "name")]).unwrap();
    assert!(!name.contains("aria-invalid"), "{name}");
    let (before, _) = page.body.split_once(r#"name="grace""#).unwrap();
    let (_, near) = before.split_once(r#"id="grace-error""#).unwrap();
    assert!(near.contains("junk"), "{near}");
    assert_eq!(near.matches("<input").count(), 1, "{near}");
}

#[tokio::test]
async fn a_time_below_a_minute_is_refused_with_the_limit() {
    for typed in ["5 seconds", "10 秒", "30s", "59 sec", "1 second"] {
        assert_refused(&[("grace", typed)], "寬限時間最短 1 分鐘，最長 365 天。").await;
    }
    assert_refused(&[("grace", "90 seconds")], "看不懂寬限時間「90 seconds」").await;
    assert_refused(&[("grace", "seconds")], "看不懂寬限時間「seconds」").await;
}
