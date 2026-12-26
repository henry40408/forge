use crate::dns::resolve::Source;
use crate::logs::{Outcome, Reason};
use crate::routes::support_tests::{ADMIN, App, USER, because, query, unregistered};
use crate::support_tests::name;
use std::sync::Arc;
use ui::Lang;

const IP: &str = "192.168.1.23";

async fn seeded() -> (App, i64, i64) {
    let app = App::new();
    let (phone, _) = app.device(USER, "Phone").await;
    let (laptop, _) = app.device(ADMIN, "Laptop").await;
    let lists: Arc<[Arc<str>]> = vec!["First".into(), "Second".into()].into();
    app.log(&[
        because(
            query(Source::Device(phone), "tracker.example", Outcome::Blocked),
            Reason::Lists(lists),
        ),
        because(
            query(Source::Device(laptop), "owned.example", Outcome::Blocked),
            Reason::OwnDomain(name("owned.example")),
        ),
        because(
            query(Source::Device(laptop), "lost.example", Outcome::Failed),
            Reason::NoReply,
        ),
        because(
            query(unregistered(IP), "busy.example", Outcome::Failed),
            Reason::TooManyQuestions,
        ),
        query(unregistered(IP), "good.example", Outcome::Allowed),
    ]);
    (app, phone, laptop)
}

const ALL: [&str; 5] = [
    "tracker.example",
    "owned.example",
    "lost.example",
    "busy.example",
    "good.example",
];

async fn shown(app: &App, user: &str, uri: &str) -> Vec<&'static str> {
    let page = app.get(user, uri).await;
    let rows: String = page
        .body
        .split("<li")
        .skip(1)
        .map(|item| format!("<li{item}"))
        .collect();
    ALL.into_iter().filter(|d| rows.contains(d)).collect()
}

#[tokio::test]
async fn a_user_sees_own_devices_and_the_admin_also_the_unregistered() {
    let (app, _, _) = seeded().await;
    assert_eq!(shown(&app, USER, "/logs").await, ["tracker.example"]);
    assert_eq!(
        shown(&app, ADMIN, "/logs").await,
        [
            "owned.example",
            "lost.example",
            "busy.example",
            "good.example"
        ]
    );
}

#[tokio::test]
async fn rows_show_the_device_or_address_and_the_reason() {
    let (app, _, _) = seeded().await;
    let page = app.get(ADMIN, "/logs").await;
    for wanted in [
        "Laptop",
        IP,
        "自己的網域：owned.example",
        "上游 DNS 沒有回應",
        "同時查詢太多",
        "紀錄保留 7 天，最多 100 萬筆。「放行」和「封鎖」會影響所有裝置。",
    ] {
        page.assert_shows(wanted);
    }
    let page = app.get(USER, "/logs").await;
    page.assert_shows("Phone");
    page.assert_shows("First、Second");
    page.assert_shows("有網站被誤擋時，請 admin 放行。");
    let english = app.get_in(ADMIN, "/logs", Lang::En).await;
    english.assert_shows("Your domain: owned.example");
    english.assert_shows("Too many queries at once");
    let english = app.get_in(USER, "/logs", Lang::En).await;
    english.assert_shows("First, Second");
}

#[tokio::test]
async fn the_search_and_the_result_filter_work_together() {
    let (app, _, _) = seeded().await;
    let cases: [(&str, &[&str]); 7] = [
        ("q=OWNED", &["owned.example"]),
        ("q=lapt", &["owned.example", "lost.example"]),
        ("q=192.168", &["busy.example", "good.example"]),
        ("result=block", &["owned.example"]),
        ("result=ok", &["good.example"]),
        ("result=fail", &["lost.example", "busy.example"]),
        ("q=laptop&result=fail", &["lost.example"]),
    ];
    for (filter, expected) in cases {
        let rows = shown(&app, ADMIN, &format!("/logs?{filter}")).await;
        assert_eq!(rows, expected, "{filter}");
    }
}

#[tokio::test]
async fn the_search_never_reaches_what_a_user_may_not_see() {
    let (app, _, _) = seeded().await;
    for q in ["192.168", "Laptop", "owned"] {
        let page = app.get(USER, &format!("/logs?q={q}")).await;
        page.assert_shows("沒有符合的紀錄。");
    }
}

#[tokio::test]
async fn the_filters_keep_their_values() {
    let (app, _, _) = seeded().await;
    let page = app.get(ADMIN, "/logs?q=lapt&result=fail").await;
    assert!(page.body.contains(r#"value="lapt""#));
    assert_eq!(page.body.matches(r#"aria-pressed="true""#).count(), 1);
    assert_eq!(page.body.matches(r#"aria-pressed="false""#).count(), 3);
}

#[tokio::test]
async fn older_rows_are_behind_a_link() {
    let app = App::new();
    let entries: Vec<_> = (0..51)
        .map(|i| {
            let domain = format!("row{i:02}.example");
            query(unregistered(IP), &domain, Outcome::Allowed)
        })
        .collect();
    app.log(&entries);
    let first = app.get(ADMIN, "/logs?q=row").await;
    first.assert_shows("較舊的紀錄");
    first.assert_shows("row50.example");
    first.assert_hides("row00.example");
    let link = first
        .body
        .split("href=\"")
        .filter_map(|part| part.split('"').next())
        .find(|href| href.contains("before="))
        .expect("a link to older rows")
        .replace("&amp;", "&");
    assert!(link.contains("q=row"), "{link}");
    let older = app.get(ADMIN, &link).await;
    older.assert_shows("row00.example");
    older.assert_hides("row01.example");
    older.assert_hides("較舊的紀錄");
}

#[tokio::test]
async fn opening_the_logs_writes_the_waiting_entries_first() {
    let app = App::new();
    app.state
        .dns
        .log
        .push(query(unregistered(IP), "fresh.example", Outcome::Allowed));
    app.get(ADMIN, "/logs").await.assert_shows("fresh.example");
}

#[tokio::test]
async fn only_the_admin_gets_buttons_that_fit_the_current_rules() {
    let (app, _, _) = seeded().await;
    let page = app.get(ADMIN, "/logs?q=owned").await;
    assert!(page.body.contains(r#"action="/rules""#));
    assert!(page.body.contains(r#"name="domain" value="owned.example""#));
    assert!(page.body.contains(r#"name="kind" value="block""#));
    let fields = [
        ("domain", "owned.example"),
        ("kind", "block"),
        ("back", "/logs"),
    ];
    app.post(ADMIN, "/rules", &fields).await;
    let page = app.get(ADMIN, "/logs?q=owned").await;
    assert!(page.body.contains(r#"name="kind" value="allow""#));
    let page = app.get(USER, "/logs").await;
    assert!(!page.body.contains(r#"action="/rules""#));
}

#[tokio::test]
async fn a_row_that_the_rules_no_longer_match_says_so() {
    let (app, _, _) = seeded().await;
    let page = app.get(ADMIN, "/logs?q=owned").await;
    page.assert_shows("已改為放行");
}

#[tokio::test]
async fn the_button_is_disabled_for_a_name_that_cannot_be_a_rule() {
    let app = App::new();
    app.log(&[query(unregistered(IP), "nas", Outcome::Allowed)]);
    let page = app.get(ADMIN, "/logs").await;
    assert!(page.body.contains(" disabled"), "{}", page.body);
}

#[tokio::test]
async fn only_the_admin_is_told_about_a_rule() {
    let app = App::new();
    let fields = [
        ("domain", "secret.example"),
        ("kind", "block"),
        ("back", "/logs"),
    ];
    app.post(ADMIN, "/rules", &fields).await;
    let uri = "/logs?ruled=secret.example";
    app.get(ADMIN, uri).await.assert_shows("secret.example");
    app.get(USER, uri).await.assert_hides("secret.example");
    let uri = "/logs?unruled=other.example";
    app.get(ADMIN, uri).await.assert_shows("other.example");
    app.get(USER, uri).await.assert_hides("other.example");
}

#[tokio::test]
async fn only_a_row_answered_by_the_cache_says_so() {
    let app = App::new();
    app.log(&[
        because(
            query(unregistered(IP), "cached.example", Outcome::Allowed),
            Reason::Cache,
        ),
        because(
            query(unregistered(IP), "asked.example", Outcome::Allowed),
            Reason::Upstream,
        ),
    ]);
    for (lang, cached, plain) in [
        (Lang::ZhHant, "放行（快取） · ", "放行 · "),
        (Lang::En, "Allowed (cache) · ", "Allowed · "),
    ] {
        let page = app.get_in(ADMIN, "/logs", lang).await;
        let row = |domain: &str| {
            let start = format!("<li><div>{domain}</div>");
            let (_, rest) = page.body.split_once(&start).expect("no line under");
            rest.split_once("</li>").unwrap().0.to_owned()
        };
        assert!(row("cached.example").contains(cached), "{}", page.body);
        assert!(row("asked.example").contains(plain), "{}", page.body);
        assert_eq!(page.body.matches(cached).count(), 1);
    }
}
