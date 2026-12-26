use super::support_tests::*;
use crate::notify::Notifier;
use crate::routes;
use crate::state::lock_db;
use crate::store::channels::Service;
use crate::store::support_tests::Hands;
use crate::watch::Watch;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

const TWO_DAYS: i64 = 2 * DAY;
const PATIENCE: Duration = Duration::from_secs(3);
const SETTLE: Duration = Duration::from_millis(100);

type Posted<'a> = &'a [(&'a str, &'a str)];

fn with_hands() -> (App, Hands) {
    let mut app = App::new();
    let hands = Hands::new();
    app.state.clock = hands.clock();
    app.state.notifier = Notifier::new(app.state.db.clone(), app.state.clock.clone());
    app.router = routes::router(app.state.clone());
    (app, hands)
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let waiting = async {
        while !done() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    assert!(timeout(PATIENCE, waiting).await.is_ok(), "{what}");
}

fn form(every: &'static str) -> [(&'static str, &'static str); 8] {
    [
        ("name", "target"),
        ("kind", "every"),
        ("every", every),
        ("cron", "0 3 * * *"),
        ("zone", "UTC"),
        ("grace", "1 小時"),
        ("limit", "1 小時"),
        ("do", "save"),
    ]
}

#[tokio::test]
async fn pause_resume_and_edit_notice_a_jump_of_the_clock_first() {
    let edit = form("7 天");
    let cases: [(&str, State, Posted); 3] = [
        ("pause", State::Normal, &[]),
        ("resume", State::Paused, &[]),
        ("edit", State::Normal, &edit),
    ];
    for (action, state, fields) in cases {
        let (app, hands) = with_hands();
        let project = app.project(USER, "nas");
        let target = app.check(project, "target", state);
        let bystander = app.check(project, "bystander", State::Normal);
        hands.jump(TWO_DAYS);
        let path = format!("/checks/{target}/{action}");
        app.post(USER, &path, fields).await.location();
        let deadline = app.number(&format!(
            "SELECT deadline_at FROM checks WHERE id = {bystander}"
        ));
        assert_eq!(deadline, NOW + TWO_DAYS + HOUR, "{action}");
    }
}

fn send_to(app: &App, url: &str) {
    app.execute(&format!("UPDATE settings SET ntfy_url = '{url}'"));
}

#[tokio::test]
async fn an_edit_wakes_the_senders() {
    let (app, _) = with_hands();
    app.services();
    send_to(&app, &answering("200 OK"));
    let project = app.project(USER, "nas");
    let check = app.check(project, "target", State::Late);
    app.enable(check, app.ntfy(project, "phone"));
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(app.state.notifier.clone().run(Service::Ntfy, stopped));
    sleep(SETTLE).await;
    let path = format!("/checks/{check}/edit");
    app.post(USER, &path, &form("7 天")).await.location();
    until("the recovery is sent", || app.count("deliveries") == 0).await;
    stop.send_replace(true);
}

#[tokio::test]
async fn saving_the_settings_retries_at_once() {
    let (app, _) = with_hands();
    app.services();
    send_to(&app, &answering("404 Not Found"));
    let project = app.project(USER, "nas");
    let check = app.check(project, "target", State::Failed);
    let channel = app.ntfy(project, "phone");
    app.delivery(channel, check);
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(app.state.notifier.clone().run(Service::Ntfy, stopped));
    until("the send fails", || {
        lock_db(&app.state.db)
            .query_row("SELECT problem FROM channels", [], |row| {
                row.get::<_, Option<i64>>(0)
            })
            .unwrap()
            .is_some()
    })
    .await;
    let url = answering("200 OK");
    let fields = [("url", url.as_str()), ("login", "none")];
    app.post(ADMIN, "/settings/ntfy", &fields).await.location();
    until("the message is sent", || app.count("deliveries") == 0).await;
    stop.send_replace(true);
}

#[tokio::test]
async fn deleting_a_project_removes_its_reports_without_waiting() {
    let (app, _) = with_hands();
    let project = app.project(USER, "nas");
    let check = app.check(project, "target", State::Normal);
    app.report(check, &Report::default());
    let watcher = Watch {
        db: app.state.db.clone(),
        alarm: app.state.alarm.clone(),
        notifier: app.state.notifier.clone(),
        clock: app.state.clock.clone(),
    };
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(watcher.run(stopped));
    sleep(SETTLE).await;
    let path = format!("/projects/{project}/delete");
    app.post(USER, &path, &[]).await.location();
    until("the reports are removed", || app.count("reports") == 0).await;
    stop.send_replace(true);
}
