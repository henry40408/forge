use crate::dns::resolve::Source;
use crate::logs::Outcome;
use crate::routes::doh;
use crate::routes::support_tests::{
    ADMIN, App, ORIGIN, USER, form, query, request, send, stranger,
};
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_SECURITY_POLICY, LOCATION, REFERRER_POLICY, VARY};
use std::sync::Arc;
use ui::{Lang, PAGE_CSP};

const ADMIN_PAGES: [&str; 2] = ["/filters", "/upstreams"];
const ADMIN_POSTS: [&str; 7] = [
    "/rules",
    "/lists",
    "/lists/1/update",
    "/lists/1/delete",
    "/upstreams",
    "/upstreams/1/move",
    "/upstreams/1/delete",
];
const FIELDS: [(&str, &str); 7] = [
    ("domain", "x.example"),
    ("kind", "block"),
    ("back", "/filters"),
    ("name", "Intruder"),
    ("url", "http://127.0.0.1:1/x"),
    ("address", "127.0.0.1:5998"),
    ("direction", "down"),
];

async fn seeded() -> (App, i64) {
    let app = App::new();
    let (phone, _) = app.device(USER, "Phone").await;
    app.execute(
        "INSERT INTO lists (id, name, url, fetched_at, attempted_at, rules, skipped)
         VALUES (1, 'Mine', 'http://127.0.0.1:1/list', 0, 0, 5, 1);
         INSERT INTO upstreams (id, position, address)
         VALUES (1, 1, '127.0.0.1:5901'), (2, 2, '127.0.0.1:5902');
         INSERT INTO domain_rules (domain, action) VALUES ('kept.example', 'block');",
    );
    app.log(&[query(Source::Device(phone), "a.example", Outcome::Blocked)]);
    (app, phone)
}

fn snapshot(app: &App) -> (i64, i64, i64, i64, i64) {
    (
        app.count("devices"),
        app.count("lists"),
        app.count("domain_rules"),
        app.count("upstreams"),
        app.number("SELECT position FROM upstreams WHERE id = 1"),
    )
}

fn device_pages(id: i64) -> [String; 3] {
    [
        format!("/devices/{id}"),
        format!("/devices/{id}/delete"),
        format!("/devices/{id}/profile"),
    ]
}

#[tokio::test]
async fn a_normal_user_gets_404_on_every_admin_route() {
    let (app, _) = seeded().await;
    let before = snapshot(&app);
    for path in ADMIN_PAGES {
        let page = app.get(USER, path).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
        page.assert_shows("找不到這一頁，或你沒有權限。");
    }
    for path in ADMIN_POSTS {
        let response = app.post(USER, path, &FIELDS).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(snapshot(&app), before);
    let home = app.get(USER, "/").await;
    for path in ADMIN_PAGES {
        assert!(!home.body.contains(&format!(r#"href="{path}""#)), "{path}");
    }
}

#[tokio::test]
async fn the_device_of_another_user_is_a_404_even_for_the_admin() {
    let (app, phone) = seeded().await;
    for path in device_pages(phone) {
        let page = app.get(ADMIN, &path).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!page.body.contains("dns-query"), "{path}");
    }
    for action in ["rename", "delete"] {
        let path = format!("/devices/{phone}/{action}");
        let response = app.post(ADMIN, &path, &FIELDS).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{action}");
    }
    let kept = "SELECT count(*) FROM devices WHERE name = 'Phone'";
    assert_eq!(app.number(kept), 1);
}

#[tokio::test]
async fn every_post_from_another_origin_is_refused() {
    let (app, phone) = seeded().await;
    let before = snapshot(&app);
    let delete = format!("/devices/{phone}/delete");
    let rename = format!("/devices/{phone}/rename");
    let posts = ADMIN_POSTS
        .into_iter()
        .chain(["/devices", delete.as_str(), rename.as_str()]);
    for path in posts {
        let builder = request(ADMIN, "POST", path, Lang::ZhHant).header("origin", ORIGIN);
        let mut request = form(builder, &FIELDS);
        request
            .headers_mut()
            .insert("sec-fetch-site", "cross-site".parse().unwrap());
        let response = app.send(request).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(snapshot(&app), before);
}

#[tokio::test]
async fn signed_out_visitors_are_sent_to_the_login_page() {
    let app = App::with_passwords();
    let pages = [
        "/",
        "/logs",
        "/filters",
        "/devices",
        "/upstreams",
        "/devices/1",
    ];
    for path in pages.into_iter().chain(["/devices/1/profile"]) {
        let request = stranger("GET", path).body(Body::empty()).unwrap();
        let page = app.send(request).await;
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(page.headers[LOCATION], "/login", "{path}");
    }
    for path in ADMIN_POSTS.into_iter().chain(["/devices"]) {
        let builder = stranger("POST", path).header("origin", ORIGIN);
        let response = app.send(form(builder, &FIELDS)).await;
        assert_eq!(response.headers[LOCATION], "/login", "{path}");
    }
    assert_eq!(app.count("domain_rules") + app.count("devices"), 0);
}

#[tokio::test]
async fn forward_auth_refuses_other_peers_and_missing_users() {
    let app = App::new();
    let untrusted = stranger("GET", "/").header("remote-user", ADMIN);
    let page = app.send(untrusted.body(Body::empty()).unwrap()).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let mut anonymous = request(ADMIN, "GET", "/", Lang::En)
        .body(Body::empty())
        .unwrap();
    anonymous.headers_mut().remove("remote-user");
    assert_eq!(app.send(anonymous).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn doh_is_outside_forward_auth_and_unknown_paths_are_inside_it() {
    let app = App::new();
    let (_, token) = app.device(USER, "Phone").await;
    let dns = Arc::clone(&app.state.dns);
    let router = doh::router(dns, Arc::clone(&app.state.devices)).merge(app.router.clone());
    let cases = [
        ("/dns-query/x/y".to_owned(), StatusCode::NOT_FOUND),
        ("/dns-query/nobody".to_owned(), StatusCode::NOT_FOUND),
        ("/nothing".to_owned(), StatusCode::FORBIDDEN),
    ];
    for (path, expected) in cases {
        let uri = format!("{path}?dns=AAABAAABAAAAAAAAAWEAAAEAAQ");
        let request = stranger("GET", &uri).body(Body::empty()).unwrap();
        let response = send(router.clone(), request).await;
        assert_eq!(response.status, expected, "{path}");
    }
    let uri = format!("/dns-query/{token}?dns=AAABAAABAAAAAAAACHJlc29sdmVyBGFycGEAAAEAAQ");
    let request = stranger("GET", &uri).body(Body::empty()).unwrap();
    assert_eq!(send(router, request).await.status, StatusCode::OK);
}

#[tokio::test]
async fn every_page_keeps_the_ui_contract_in_both_languages() {
    let (app, phone) = seeded().await;
    let (mine, _) = app.device(ADMIN, "Laptop").await;
    let mut admin_paths = vec!["/".to_owned(), "/logs".to_owned(), "/devices".to_owned()];
    admin_paths.extend(ADMIN_PAGES.map(str::to_owned));
    admin_paths.extend(device_pages(mine).into_iter().take(2));
    let mut user_paths = vec!["/".to_owned(), "/logs".to_owned(), "/devices".to_owned()];
    user_paths.extend(device_pages(phone).into_iter().take(2));
    user_paths.push("/filters".to_owned());
    for (user, paths) in [(ADMIN, admin_paths), (USER, user_paths)] {
        for path in paths {
            for lang in [Lang::En, Lang::ZhHant] {
                let page = app.get_in(user, &path, lang).await;
                assert!(page.body.contains("<h1>"), "{path}");
                assert!(page.body.contains("<footer>hushd "), "{path}");
                assert_eq!(page.headers[CONTENT_SECURITY_POLICY], PAGE_CSP, "{path}");
                if path.starts_with("/devices") {
                    assert_eq!(page.headers[REFERRER_POLICY], "same-origin", "{path}");
                }
            }
        }
    }
}

#[tokio::test]
async fn the_english_navigation_and_titles_are_those_approved() {
    let app = App::new();
    let page = app.get_in(ADMIN, "/upstreams", Lang::En).await;
    assert!(
        page.body.contains("<title>Upstream</title>") || page.body.contains("<h1>Upstream</h1>")
    );
    let nav = page.body.split("<nav").nth(1).unwrap();
    let nav = nav.split("</nav>").next().unwrap();
    let mut rest = nav;
    for (path, label) in [
        ("/", "Home"),
        ("/logs", "Logs"),
        ("/filters", "Filters"),
        ("/devices", "Devices"),
        ("/upstreams", "Upstream"),
        ("/account/users", "Users"),
    ] {
        let start = rest
            .find(&format!(r#"href="{path}""#))
            .unwrap_or_else(|| panic!("{path} out of order in {nav}"));
        rest = &rest[start..];
        let link = rest.split("</a>").next().unwrap();
        assert!(link.ends_with(&format!(">{label}")), "{link}");
    }
}

#[tokio::test]
async fn error_pages_are_english_too() {
    let app = App::new();
    let posts: [(&str, &[(&str, &str)]); 4] = [
        (
            "/rules",
            &[("domain", "nas"), ("kind", "block"), ("back", "/filters")],
        ),
        ("/lists", &[("name", ""), ("url", "http://127.0.0.1:1/x")]),
        ("/upstreams", &[("address", "garbage")]),
        ("/devices", &[("name", "Phone")]),
    ];
    for (path, fields) in posts {
        let response = app.post_in(ADMIN, path, fields, Lang::En).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{path}");
        assert!(response.body.contains(r#"role="alert""#), "{path}");
    }
}

#[tokio::test]
async fn an_unknown_address_shows_the_not_found_page() {
    let app = App::new();
    let page = app.get("bob", "/nope").await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    page.assert_shows("找不到");
}

#[tokio::test]
async fn pages_send_no_referrer_and_vary_by_language() {
    let app = App::new();
    for uri in ["/", "/logs", "/filters", "/upstreams"] {
        let page = app.get(ADMIN, uri).await;
        assert_eq!(page.headers[REFERRER_POLICY], "no-referrer", "{uri}");
        assert_eq!(page.headers[VARY], "Accept-Language", "{uri}");
    }
}
