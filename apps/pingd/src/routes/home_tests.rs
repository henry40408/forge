use crate::routes::support_tests::{App, State, USER};
use ui::Lang;

fn row(page: &str, project: i64) -> String {
    let link = format!(r#"href="/projects/{project}""#);
    let (_, after) = page.split_once(&link).expect("no row for the project");
    after.split_once("</li>").expect("no list row").0.to_owned()
}

#[tokio::test]
async fn without_projects_the_home_page_says_how_to_start() {
    let app = App::new();
    let page = app.get(USER, "/").await;
    page.assert_ok();
    page.assert_shows("還沒有專案。先新增一個，再把排程工作加進去。");
    page.assert_has(r#"action="/projects""#);
    page.assert_shows("新增專案");
    page.assert_shows("專案名稱");
    let english = app.get_in(USER, "/", Lang::En).await;
    english.assert_shows("No projects yet. Add one, then add your scheduled jobs to it.");
}

#[tokio::test]
async fn projects_with_problems_come_first_then_by_name() {
    let app = App::new();
    let calm = app.project(USER, "a-calm");
    let empty = app.project(USER, "b-empty");
    let late = app.project(USER, "d-late");
    let failed = app.project(USER, "c-failed");
    app.check(calm, "one", State::Normal);
    app.check(late, "two", State::Late);
    app.check(failed, "three", State::Failed);
    let page = app.get(USER, "/").await;
    page.assert_in_order(&["c-failed", "d-late", "a-calm", "b-empty"]);
    assert!(row(&page.body, empty).contains(r#"<div class="state muted">還沒有檢查</div>"#));
}

#[tokio::test]
async fn each_project_shows_how_many_checks_have_problems() {
    let app = App::new();
    let mixed = app.project(USER, "mixed");
    let calm = app.project(USER, "calm");
    let states = [
        State::Late,
        State::Failed,
        State::RanLong,
        State::Normal,
        State::Running,
        State::New,
        State::Paused,
    ];
    for (number, state) in states.into_iter().enumerate() {
        app.check(mixed, &format!("check{number}"), state);
    }
    let paused = app.check(calm, "paused failure", State::Failed);
    app.execute(&format!("UPDATE checks SET paused = 1 WHERE id = {paused}"));
    let page = app.get(USER, "/").await;
    let mixed_row = row(&page.body, mixed);
    assert!(mixed_row.contains(r#"<div class="state error">3 個有問題</div>"#));
    assert!(mixed_row.contains("7 個檢查"), "{mixed_row}");
    let calm_row = row(&page.body, calm);
    assert!(calm_row.contains(r#"<div class="state muted">全部暫停</div>"#));
    assert!(calm_row.contains("1 個檢查"), "{calm_row}");
    let english = app.get_in(USER, "/", Lang::En).await;
    english.assert_shows("3 with problems");
    english.assert_shows("All paused");
    english.assert_shows("7 checks");
    english.assert_shows("1 check");
    english.assert_hides("1 checks");
}

#[tokio::test]
async fn notifications_that_were_not_delivered_are_counted() {
    let app = App::new();
    let project = app.project(USER, "nas");
    let channel = app.ntfy(project, "phone");
    let first = app.check(project, "one", State::Failed);
    let second = app.check(project, "two", State::Failed);
    app.problem(channel, 1);
    app.delivery(channel, first);
    app.delivery(channel, second);
    app.get(USER, "/")
        .await
        .assert_shows("2 個檢查，2 則通知沒有送達");
    app.execute(&format!("DELETE FROM deliveries WHERE check_id = {second}"));
    app.get_in(USER, "/", Lang::En)
        .await
        .assert_shows("2 checks, 1 notification not delivered");
}

#[tokio::test]
async fn a_channel_with_a_problem_is_named_even_with_nothing_waiting() {
    let app = App::new();
    let project = app.project(USER, "nas");
    let channel = app.ntfy(project, "phone");
    app.check(project, "one", State::Normal);
    app.get(USER, "/").await.assert_hides("通知管道有問題");
    app.problem(channel, 3);
    app.get(USER, "/")
        .await
        .assert_shows("1 個檢查，通知管道有問題");
    app.get_in(USER, "/", Lang::En)
        .await
        .assert_shows("1 check, a channel has a problem");
}

#[tokio::test]
async fn a_project_is_all_paused_only_when_every_check_is() {
    let app = App::new();
    let project = app.project(USER, "nas");
    app.check(project, "one", State::Paused);
    app.check(project, "two", State::Normal);
    let page = app.get(USER, "/").await;
    assert!(row(&page.body, project).contains(r#"<div class="state">全部正常</div>"#));
    app.execute("UPDATE checks SET paused = 1");
    let page = app.get(USER, "/").await;
    assert!(row(&page.body, project).contains(r#"<div class="state muted">全部暫停</div>"#));
}

#[tokio::test]
async fn a_refused_project_opens_at_the_form() {
    let app = App::new();
    app.get(USER, "/").await.assert_lacks("autofocus");
    let page = app.post(USER, "/projects", &[("name", " ")]).await;
    let name = page.tag("input", &[("name", "name")]).unwrap();
    assert!(name.contains(" autofocus"), "{name}");
}

#[tokio::test]
async fn a_project_is_not_all_normal_before_a_check_has_reported() {
    let app = App::new();
    let fresh = app.project(USER, "fresh");
    let half = app.project(USER, "half");
    let running = app.project(USER, "running");
    app.check(fresh, "one", State::New);
    app.check(fresh, "two", State::New);
    app.check(half, "three", State::Paused);
    app.check(half, "four", State::New);
    app.check(running, "five", State::Running);
    app.check(running, "six", State::New);
    let page = app.get(USER, "/").await;
    for project in [fresh, half] {
        let row = row(&page.body, project);
        assert!(
            row.contains(r#"<div class="state muted">還沒回報</div>"#),
            "{row}"
        );
    }
    assert!(row(&page.body, running).contains(r#"<div class="state">全部正常</div>"#));
    let english = app.get_in(USER, "/", Lang::En).await;
    english.assert_shows("No report yet");
}

#[tokio::test]
async fn a_refused_name_is_told_at_its_field() {
    let app = App::new();
    let page = app.post(USER, "/projects", &[("name", " ")]).await;
    page.assert_has(r#"<p role="alert" id="name-error">請輸入名稱。</p><label>"#);
    let name = page.tag("input", &[("name", "name")]).unwrap();
    assert!(name.contains(r#"aria-invalid="true""#), "{name}");
    assert!(name.contains(r#"aria-describedby="name-error""#), "{name}");
}

#[tokio::test]
async fn too_many_projects_is_told_above_the_form() {
    let app = App::new();
    for number in 0..20 {
        app.project(USER, &format!("p{number}"));
    }
    let page = app.post(USER, "/projects", &[("name", "more")]).await;
    page.assert_has(r#"<p role="alert">最多 20 個專案。</p><form"#);
    page.assert_lacks("aria-invalid");
}
