use crate::routes::support_tests::{App, HOUR, NOW, OTHER, Page, State, USER};
use axum::http::StatusCode;
use ui::{Lang, escape, time_element};

const PROJECTS_HEADING: &str = "<h2>專案</h2>";
const ATTENTION_HEADING: &str = "<h2>需要處理</h2>";
const LABELS: [&str; 4] = ["有問題", "正常", "還沒回報", "已暫停"];
const ENGLISH_LABELS: [&str; 4] = ["With problems", "Normal", "No report yet", "Paused"];

fn row(page: &str, project: i64) -> String {
    let link = format!(r#"href="/projects/{project}""#);
    let (_, projects) = page.split_once(PROJECTS_HEADING).expect("no project list");
    let (_, after) = projects.split_once(&link).expect("no row for the project");
    after.split_once("</li>").expect("no list row").0.to_owned()
}

fn attention(page: &str) -> &str {
    let (_, after) = page
        .split_once(ATTENTION_HEADING)
        .expect("no list of problems");
    after
        .split_once(PROJECTS_HEADING)
        .expect("no project list")
        .0
}

fn figures(counts: [i64; 4], labels: [&str; 4]) -> String {
    let items: String = counts
        .iter()
        .zip(labels)
        .map(|(count, label)| format!(r#"<li><h2>{count}</h2><p class="meta">{label}</p></li>"#))
        .collect();
    format!(r#"<ul class="numbers">{items}</ul>"#)
}

fn assert_one_alert(page: &Page, message: &str) {
    assert_eq!(page.body.matches(r#"role="alert""#).count(), 1);
    page.assert_has(&format!(r#"<p role="alert">{message}</p>"#));
}

fn channels_link(project: i64, text: &str) -> String {
    format!(r#"<a href="/projects/{project}/channels">{text}</a>"#)
}

fn troubled_project(app: &App, name: &str, waiting: usize) -> i64 {
    let project = app.project(USER, name);
    let channel = app.ntfy(project, "phone");
    for number in 0..waiting {
        let check = app.check(project, &format!("job{number}"), State::Normal);
        app.delivery(channel, check);
    }
    app.problem(channel, 1);
    project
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
    page.assert_lacks(r#"class="numbers""#);
    page.assert_lacks(ATTENTION_HEADING);
    page.assert_lacks(PROJECTS_HEADING);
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
    let (_, projects) = page.body.split_once(PROJECTS_HEADING).unwrap();
    let places = ["c-failed", "d-late", "a-calm", "b-empty"].map(|name| projects.find(name));
    assert!(places.iter().all(Option::is_some), "{projects}");
    assert!(places.is_sorted(), "{projects}");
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
async fn one_waiting_notification_is_told_in_an_alert_and_not_in_the_row() {
    let app = App::new();
    let project = troubled_project(&app, "nas", 1);
    let page = app.get(USER, "/").await;
    let link = channels_link(project, "查看通知管道");
    assert_one_alert(&page, &format!("「nas」有 1 則通知沒有送達。{link}"));
    let row = row(&page.body, project);
    assert!(row.ends_with("1 個檢查</div>"), "{row}");
    let english = app.get_in(USER, "/", Lang::En).await;
    let link = channels_link(project, "Show channels");
    assert_one_alert(
        &english,
        &format!("nas: 1 notification was not delivered. {link}"),
    );
}

#[tokio::test]
async fn several_waiting_notifications_are_counted_in_the_alert() {
    let app = App::new();
    let project = troubled_project(&app, "nas", 2);
    let page = app.get(USER, "/").await;
    let link = channels_link(project, "查看通知管道");
    assert_one_alert(&page, &format!("「nas」有 2 則通知沒有送達。{link}"));
    let english = app.get_in(USER, "/", Lang::En).await;
    let link = channels_link(project, "Show channels");
    assert_one_alert(
        &english,
        &format!("nas: 2 notifications were not delivered. {link}"),
    );
}

#[tokio::test]
async fn a_channel_with_a_problem_is_told_even_with_nothing_waiting() {
    let app = App::new();
    let project = troubled_project(&app, "nas", 0);
    let page = app.get(USER, "/").await;
    let link = channels_link(project, "查看通知管道");
    assert_one_alert(&page, &format!("「nas」有通知管道送不出通知。{link}"));
    let english = app.get_in(USER, "/", Lang::En).await;
    let link = channels_link(project, "Show channels");
    assert_one_alert(
        &english,
        &format!("nas: a channel cannot send notifications. {link}"),
    );
}

#[tokio::test]
async fn several_troubled_projects_share_one_alert_in_list_order() {
    let app = App::new();
    let quiet = troubled_project(&app, "a-quiet", 1);
    let broken = troubled_project(&app, "z-broken", 0);
    app.project(USER, "m-fine");
    app.check(broken, "failing", State::Failed);
    let links = [
        channels_link(broken, "z-broken"),
        channels_link(quiet, "a-quiet"),
    ];
    let page = app.get(USER, "/").await;
    let names = links.join("、");
    assert_one_alert(&page, &format!("2 個專案的通知管道有問題：{names}"));
    let english = app.get_in(USER, "/", Lang::En).await;
    let names = links.join(", ");
    assert_one_alert(
        &english,
        &format!("2 projects have a channel problem: {names}"),
    );
}

#[tokio::test]
async fn braces_in_a_project_name_stay_in_the_name() {
    let app = App::new();
    let project = troubled_project(&app, "a{}b", 2);
    let page = app.get(USER, "/").await;
    let link = channels_link(project, "查看通知管道");
    assert_one_alert(&page, &format!("「a{{}}b」有 2 則通知沒有送達。{link}"));
    let second = troubled_project(&app, "c{}d", 0);
    let several = app.get(USER, "/").await;
    let names = [
        channels_link(project, "a{}b"),
        channels_link(second, "c{}d"),
    ];
    let names = names.join("、");
    assert_one_alert(&several, &format!("2 個專案的通知管道有問題：{names}"));
}

#[tokio::test]
async fn names_are_escaped_in_the_alert_and_the_list_of_problems() {
    let app = App::new();
    let first = troubled_project(&app, "<i>one</i>", 0);
    app.check(first, "<b>job</b>", State::Failed);
    let single = app.get(USER, "/").await;
    single.assert_has(&format!("「{}」", escape("<i>one</i>")));
    single.assert_lacks("<i>");
    single.assert_lacks("<b>");
    let listed = attention(&single.body);
    assert!(listed.contains(&escape("<b>job</b>")), "{listed}");
    assert!(listed.contains(&escape("<i>one</i>")), "{listed}");
    troubled_project(&app, "<s>two</s>", 0);
    let several = app.get(USER, "/").await;
    several.assert_has(&channels_link(first, &escape("<i>one</i>")));
    several.assert_lacks("<i>");
    several.assert_lacks("<s>");
}

#[tokio::test]
async fn the_figures_count_the_checks_of_all_projects_by_state() {
    let app = App::new();
    let nas = app.project(USER, "nas");
    let web = app.project(USER, "web");
    let states = [
        (nas, State::Late),
        (nas, State::Failed),
        (web, State::RanLong),
        (nas, State::Normal),
        (web, State::Running),
        (web, State::New),
        (nas, State::Paused),
        (nas, State::Paused),
        (web, State::Paused),
        (web, State::Paused),
    ];
    for (number, (project, state)) in states.into_iter().enumerate() {
        app.check(project, &format!("check{number}"), state);
    }
    let page = app.get(USER, "/").await;
    page.assert_has(&figures([3, 2, 1, 4], LABELS));
    let english = app.get_in(USER, "/", Lang::En).await;
    english.assert_has(&figures([3, 2, 1, 4], ENGLISH_LABELS));
    english.assert_has("<h2>Needs attention</h2>");
    english.assert_has("<h2>Projects</h2>");
}

#[tokio::test]
async fn projects_without_checks_show_four_zeros() {
    let app = App::new();
    app.project(USER, "nas");
    let page = app.get(USER, "/").await;
    page.assert_has(&figures([0, 0, 0, 0], LABELS));
    page.assert_lacks(ATTENTION_HEADING);
}

#[tokio::test]
async fn without_a_bad_check_or_channel_nothing_asks_for_attention() {
    let app = App::new();
    let project = app.project(USER, "nas");
    app.ntfy(project, "phone");
    app.check(project, "one", State::Normal);
    app.check(project, "two", State::New);
    app.check(project, "three", State::Paused);
    let page = app.get(USER, "/").await;
    page.assert_lacks(ATTENTION_HEADING);
    page.assert_lacks(r#"role="alert""#);
}

#[tokio::test]
async fn the_overview_shows_its_parts_in_order() {
    let app = App::new();
    let project = troubled_project(&app, "nas", 0);
    app.check(project, "failing", State::Failed);
    let page = app.get(USER, "/?deleted=1").await;
    let parts = [
        "<h1>總覽</h1>",
        r#"<p role="status">已刪除專案。</p>"#,
        r#"<p role="alert">"#,
        r#"<ul class="numbers">"#,
        r#"<section class="split"><h2>需要處理</h2>"#,
        r#"<section class="split"><h2>專案</h2>"#,
        "<h2>新增專案</h2>",
    ];
    let places = parts.map(|part| page.body.find(part));
    assert!(places.iter().all(Option::is_some), "{}", page.body);
    assert!(places.is_sorted(), "{}", page.body);
}

#[tokio::test]
async fn a_bad_check_is_listed_with_its_project() {
    let app = App::new();
    let project = app.project(USER, "nas");
    let check = app.check(project, "job", State::Failed);
    let page = app.get(USER, "/").await;
    let last = time_element(NOW - HOUR);
    let next = time_element(NOW + 23 * HOUR);
    let wanted = format!(
        r#"<ul class="list cells"><li><div><a href="/checks/{check}">job</a><div class="meta"><a href="/projects/{project}">nas</a></div></div><div class="meta"><div class="state error">失敗</div><div>上次 {last}，下次 {next}</div></div></li></ul>"#
    );
    let listed = attention(&page.body);
    assert!(listed.contains(&wanted), "{listed}");
}

#[tokio::test]
async fn a_bad_check_shows_the_state_and_times_of_the_project_page() {
    let app = App::new();
    let project = app.project(USER, "nas");
    let checks = [State::Failed, State::Late, State::RanLong]
        .into_iter()
        .enumerate()
        .map(|(number, state)| app.check(project, &format!("job{number}"), state))
        .collect::<Vec<_>>();
    let home = app.get(USER, "/").await;
    let own = app.get(USER, &format!("/projects/{project}")).await;
    for check in checks {
        let link = format!(r#"href="/checks/{check}""#);
        let (_, after) = own.body.split_once(&link).unwrap();
        let start = after
            .find(r#"<div class="meta"><div class="state"#)
            .unwrap();
        let shown = after[start..].split_once("</li>").unwrap().0;
        let (_, listed) = attention(&home.body).split_once(&link).unwrap();
        let listed = listed.split_once("</li>").unwrap().0;
        assert!(listed.ends_with(shown), "{listed} lacks {shown}");
    }
}

#[tokio::test]
async fn only_bad_checks_need_attention() {
    let app = App::new();
    let project = app.project(USER, "nas");
    app.check(project, "broken", State::Failed);
    for (number, state) in [State::Normal, State::Running, State::New, State::Paused]
        .into_iter()
        .enumerate()
    {
        app.check(project, &format!("fine{number}"), state);
    }
    let page = app.get(USER, "/").await;
    let listed = attention(&page.body);
    assert_eq!(listed.matches("<li>").count(), 1, "{listed}");
    assert!(listed.contains("broken"), "{listed}");
}

#[tokio::test]
async fn bad_checks_are_ordered_by_project_then_name() {
    let app = App::new();
    let second = app.project(USER, "b-project");
    let first = app.project(USER, "a-project");
    app.check(second, "a-job", State::Failed);
    app.check(first, "z-job", State::Failed);
    app.check(first, "c-job", State::Late);
    let page = app.get(USER, "/").await;
    let listed = attention(&page.body);
    let places = ["c-job", "z-job", "a-job"].map(|name| listed.find(name));
    assert!(places.iter().all(Option::is_some), "{listed}");
    assert!(places.is_sorted(), "{listed}");
}

#[tokio::test]
async fn another_users_checks_and_channels_stay_out_of_the_overview() {
    let app = App::new();
    let mine = app.project(USER, "mine");
    app.check(mine, "quiet", State::Normal);
    let theirs = app.project(OTHER, "theirs");
    let channel = app.ntfy(theirs, "phone");
    app.check(theirs, "secret", State::Failed);
    app.problem(channel, 1);
    let page = app.get(USER, "/").await;
    page.assert_has(&figures([0, 1, 0, 0], LABELS));
    page.assert_lacks(ATTENTION_HEADING);
    page.assert_lacks(r#"role="alert""#);
    page.assert_hides("theirs");
    page.assert_hides("secret");
}

#[tokio::test]
async fn only_the_project_list_is_reloaded_when_restored_on_back() {
    let app = App::new();
    let project = troubled_project(&app, "nas", 0);
    app.check(project, "failing", State::Failed);
    let page = app.get(USER, "/").await;
    assert_eq!(page.body.matches("data-refresh-on-return").count(), 1);
    let (_, projects) = page.body.split_once(PROJECTS_HEADING).unwrap();
    assert!(
        projects.contains(r#"<ul class="list cells" data-refresh-on-return>"#),
        "{projects}"
    );
}

#[tokio::test]
async fn a_refused_form_keeps_the_overview_and_is_not_reloaded() {
    let app = App::new();
    let project = app.project(USER, "nas");
    app.check(project, "failing", State::Failed);
    let page = app.post(USER, "/projects", &[("name", " ")]).await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    page.assert_has(&figures([1, 0, 0, 0], LABELS));
    page.assert_has(ATTENTION_HEADING);
    page.assert_lacks("data-refresh-on-return");
}

#[tokio::test]
async fn the_home_page_is_called_the_overview() {
    let app = App::new();
    let project = app.project(USER, "nas");
    for (lang, name) in [(Lang::ZhHant, "總覽"), (Lang::En, "Overview")] {
        let page = app.get_in(USER, "/", lang).await;
        page.assert_has(&format!("<title>{name}</title>"));
        page.assert_has(&format!("<h1>{name}</h1>"));
        let (_, nav) = page.body.split_once("<nav").unwrap();
        let (before, _) = nav.split_once("</a>").unwrap();
        assert!(
            before.ends_with(&format!(r#"<a href="/" aria-current="page">{name}"#)),
            "{before}"
        );
        let own = app
            .get_in(USER, &format!("/projects/{project}"), lang)
            .await;
        own.assert_has(&format!(r#"<p class="meta"><a href="/">{name}</a> · "#));
    }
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
    english.assert_has(r#"<div class="state muted">No report yet</div>"#);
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
