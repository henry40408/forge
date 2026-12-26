use crate::routes::support_tests::{
    ADMIN, App, NOW, ORIGIN, OTHER, Page, Report, State, USER, form, request, uuid_text,
};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, LOCATION};
use axum::http::{Request, StatusCode};
use std::net::SocketAddr;
use ui::{Lang, PAGE_CSP};

const FIELDS: [(&str, &str); 14] = [
    ("name", "Intruder"),
    ("kind", "every"),
    ("every", "1d"),
    ("cron", "0 3 * * *"),
    ("zone", "UTC"),
    ("grace", "1h"),
    ("limit", "1h"),
    ("do", "save"),
    ("target", "intruder"),
    ("apply", "1"),
    ("on", "1"),
    ("url", "https://intruder.example"),
    ("token", "intruder"),
    ("login", "none"),
];
const CHANNEL_FIELDS: [(&str, &str); 3] = [("kind", "ntfy"), ("name", "Intruder"), ("target", "x")];
const SETTINGS_POSTS: [&str; 3] = ["/settings/address", "/settings/ntfy", "/settings/pushover"];

struct Seed {
    project: i64,
    channel: i64,
    check: i64,
}

fn seeded() -> (App, Seed) {
    let app = App::new();
    app.services();
    let project = app.project(USER, "Private");
    let channel = app.ntfy(project, "Phone");
    let check = app.check(project, "Backup", State::Normal);
    app.enable(check, channel);
    app.report(
        check,
        &Report {
            log: b"secret log line",
            ..Report::default()
        },
    );
    app.delivery(channel, check);
    let seed = Seed {
        project,
        channel,
        check,
    };
    (app, seed)
}

fn project_pages(seed: &Seed) -> Vec<String> {
    let (project, check) = (seed.project, seed.check);
    [
        format!("/projects/{project}"),
        format!("/projects/{project}/channels"),
        format!("/projects/{project}/channels?kind=ntfy"),
        format!("/projects/{project}/settings"),
        format!("/projects/{project}/delete"),
        format!("/projects/{project}/new"),
        format!("/checks/{check}"),
        format!("/checks/{check}?before=2"),
        format!("/checks/{check}/edit"),
        format!("/checks/{check}/delete"),
    ]
    .to_vec()
}

fn project_posts(seed: &Seed) -> Vec<String> {
    let (project, channel, check) = (seed.project, seed.channel, seed.check);
    [
        format!("/projects/{project}/rename"),
        format!("/projects/{project}/delete"),
        format!("/projects/{project}/channels"),
        format!("/channels/{channel}/test"),
        format!("/channels/{channel}/delete"),
        format!("/checks/{check}/edit"),
        format!("/checks/{check}/delete"),
        format!("/checks/{check}/pause"),
        format!("/checks/{check}/resume"),
        format!("/checks/{check}/renew"),
        format!("/checks/{check}/channels"),
    ]
    .to_vec()
}

fn all_posts(seed: &Seed) -> Vec<String> {
    let mut posts = project_posts(seed);
    posts.push("/projects".to_owned());
    posts.extend(SETTINGS_POSTS.map(str::to_owned));
    posts
}

#[tokio::test]
async fn somebody_elses_pages_are_404_also_for_the_admin() {
    let (app, seed) = seeded();
    for user in [ADMIN, OTHER] {
        for path in project_pages(&seed) {
            let page = app.get(user, &path).await;
            assert_eq!(page.status, StatusCode::NOT_FOUND, "{user} {path}");
            page.assert_shows("找不到這一頁，或你沒有權限。");
            for secret in ["Private", "Backup", "nas-alerts", "secret log line"] {
                page.assert_lacks(secret);
            }
            page.assert_lacks(&uuid_text(seed.check));
        }
    }
}

#[tokio::test]
async fn somebody_elses_things_cannot_be_changed_also_by_the_admin() {
    let (app, seed) = seeded();
    let before = app.snapshot();
    for user in [ADMIN, OTHER] {
        for path in project_posts(&seed) {
            let fields: &[(&str, &str)] = if path.ends_with("/channels") {
                &CHANNEL_FIELDS
            } else {
                &FIELDS
            };
            let response = app.post(user, &path, fields).await;
            assert_eq!(response.status, StatusCode::NOT_FOUND, "{user} {path}");
        }
    }
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn missing_things_are_404() {
    let app = App::new();
    let missing = Seed {
        project: 999,
        channel: 999,
        check: 999,
    };
    for path in project_pages(&missing) {
        let page = app.get(USER, &path).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
    }
    for path in project_posts(&missing) {
        let response = app.post(USER, &path, &FIELDS).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_project_of_somebody_else_is_not_on_the_home_page() {
    let (app, _) = seeded();
    for user in [ADMIN, OTHER] {
        app.get(user, "/").await.assert_hides("Private");
    }
}

#[tokio::test]
async fn only_the_admin_reaches_the_notification_settings() {
    let (app, _) = seeded();
    let before = app.snapshot();
    let page = app.get(USER, "/settings").await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    page.assert_shows("找不到這一頁，或你沒有權限。");
    page.assert_lacks("ntfy.example.com");
    for path in SETTINGS_POSTS {
        let response = app.post(USER, path, &FIELDS).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
    }
    let switch = [("url", ORIGIN), ("login", "token"), ("switch", "password")];
    let response = app.post(USER, "/settings/ntfy", &switch).await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    assert_eq!(app.snapshot(), before);
    app.get(USER, "/").await.assert_lacks(r#"href="/settings""#);
    app.get(ADMIN, "/").await.assert_has(r#"href="/settings""#);
    app.get(ADMIN, "/settings").await.assert_ok();
}

#[tokio::test]
async fn every_post_from_another_origin_is_refused() {
    let (app, seed) = seeded();
    let before = app.snapshot();
    for user in [USER, ADMIN] {
        for path in all_posts(&seed) {
            let builder = request(user, "POST", &path, Lang::ZhHant).header("origin", ORIGIN);
            let mut request = form(builder, &FIELDS);
            request
                .headers_mut()
                .insert("sec-fetch-site", "cross-site".parse().unwrap());
            let response = app.send(request).await;
            assert_eq!(response.status, StatusCode::FORBIDDEN, "{path}");
        }
    }
    assert_eq!(app.snapshot(), before);
}

#[tokio::test]
async fn signed_out_visitors_are_sent_to_the_login_page() {
    let app = App::with_passwords();
    for path in ["/", "/projects/1", "/checks/1", "/settings"] {
        let request = Request::get(path)
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
            .body(Body::empty())
            .unwrap();
        let page = app.send(request).await;
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(page.headers[LOCATION], "/login", "{path}");
    }
}

#[tokio::test]
async fn every_page_keeps_the_ui_contract_in_both_languages() {
    let (app, seed) = seeded();
    app.execute(&format!(
        "UPDATE checks SET alerted = 1, failed = 1, open_since = NULL;
         UPDATE channels SET problem = 1, problem_at = {NOW}"
    ));
    let mut paths = project_pages(&seed);
    paths.push("/".to_owned());
    for path in paths {
        for lang in [Lang::En, Lang::ZhHant] {
            let page = app.get_in(USER, &path, lang).await;
            page.assert_ok();
            page.assert_has("<h1>");
            page.assert_has("<footer>pingd ");
            assert_eq!(page.headers[CONTENT_SECURITY_POLICY], PAGE_CSP, "{path}");
        }
    }
    for lang in [Lang::En, Lang::ZhHant] {
        app.get_in(ADMIN, "/settings", lang).await.assert_ok();
    }
}

#[tokio::test]
async fn pages_with_a_report_address_or_a_log_are_not_stored() {
    let (app, seed) = seeded();
    let check = seed.check;
    for path in [
        format!("/checks/{check}"),
        format!("/checks/{check}?before=2"),
    ] {
        let page = app.get(USER, &path).await;
        assert_eq!(page.headers[CACHE_CONTROL], "no-store", "{path}");
    }
}

#[tokio::test]
async fn names_with_html_are_shown_as_text() {
    let app = App::new();
    app.services();
    let name = r#"<img src=x onerror="a()">'&"#;
    let project = app.project(USER, name);
    let channel = app.ntfy(project, name);
    let check = app.check(project, name, State::Failed);
    app.enable(check, channel);
    let pages = [
        "/".to_owned(),
        format!("/projects/{project}"),
        format!("/projects/{project}/channels?added={channel}"),
        format!("/projects/{project}/channels?tested={channel}&result=ok"),
        format!("/projects/{project}/channels?tested={channel}&result=failed"),
        format!("/projects/{project}/settings?renamed=1"),
        format!("/projects/{project}/delete"),
        format!("/checks/{check}"),
        format!("/checks/{check}/edit"),
        format!("/checks/{check}/delete"),
    ];
    for path in pages {
        let page = app.get(USER, &path).await;
        page.assert_ok();
        page.assert_lacks("<img src=x");
        page.assert_shows(name);
    }
}

#[tokio::test]
async fn no_page_is_stored_by_the_browser() {
    let (app, seed) = seeded();
    let mut paths = project_pages(&seed);
    paths.extend(["/".to_owned(), "/settings".to_owned(), "/gone".to_owned()]);
    for path in paths {
        let page = app.get(ADMIN, &path).await;
        assert_eq!(page.headers[CACHE_CONTROL], "no-store", "{path}");
        let page = app.get(USER, &path).await;
        assert_eq!(page.headers[CACHE_CONTROL], "no-store", "{path}");
    }
}

#[tokio::test]
async fn lists_and_checks_are_reloaded_when_restored_on_back() {
    let (app, seed) = seeded();
    let (project, check) = (seed.project, seed.check);
    for path in [
        "/".to_owned(),
        format!("/projects/{project}"),
        format!("/projects/{project}/channels"),
        format!("/checks/{check}"),
    ] {
        let page = app.get(USER, &path).await;
        assert!(page.body.contains(" data-refresh-on-return>"), "{path}");
    }
}

#[tokio::test]
async fn empty_lists_are_reloaded_when_restored_on_back() {
    let app = App::new();
    let empty_home = app.get(USER, "/").await;
    empty_home.assert_has("<p data-refresh-on-return>");
    let project = app.project(USER, "nas");
    for path in [
        format!("/projects/{project}"),
        format!("/projects/{project}/channels"),
    ] {
        let page = app.get(USER, &path).await;
        page.assert_has("<p data-refresh-on-return>");
    }
}

fn assert_answer_to_a_form(page: &Page) {
    assert_eq!(page.headers[CACHE_CONTROL], "no-cache", "{}", page.body);
    page.assert_lacks("data-refresh-on-return");
}

#[tokio::test]
async fn a_rejected_form_comes_back_on_back_without_being_sent_again() {
    let (app, seed) = seeded();
    let project = seed.project;
    let channels = format!("/projects/{project}/channels");
    let posts = [
        (ADMIN, "/projects".to_owned(), vec![("name", " ")]),
        (USER, "/projects".to_owned(), vec![("name", " ")]),
        (USER, channels, vec![("kind", "ntfy"), ("name", " ")]),
        (
            USER,
            format!("/projects/{project}/rename"),
            vec![("name", " ")],
        ),
        (ADMIN, "/settings/address".to_owned(), vec![("url", "x")]),
    ];
    for (user, path, fields) in posts {
        let page = app.post(user, &path, &fields).await;
        assert_eq!(page.status, StatusCode::BAD_REQUEST, "{path}");
        assert_answer_to_a_form(&page);
    }
}

#[tokio::test]
async fn a_kind_switch_and_a_preview_come_back_on_back_without_being_sent_again() {
    let (app, seed) = seeded();
    let path = format!("/projects/{}/new", seed.project);
    let fields = [
        [("switch", "cron"), ("every", "1 day")],
        [("do", "preview"), ("every", "1 day")],
    ];
    for fields in fields {
        let page = app.post(USER, &path, &fields).await;
        page.assert_ok();
        assert_answer_to_a_form(&page);
    }
}
