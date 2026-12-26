use crate::dns::resolve::Source;
use crate::logs::{Entry, Outcome};
use crate::routes::support_tests::{ADMIN, App, USER, query, unregistered};
use crate::state::now;

const IP: &str = "192.168.1.23";

#[tokio::test]
async fn a_fresh_install_says_what_to_do_next() {
    let app = App::new();
    let page = app.get(ADMIN, "/").await;
    page.assert_shows("還沒有攔截清單，目前不會擋廣告。到過濾規則選一份。");
    page.assert_shows("還沒有收到查詢。把路由器或裝置的 DNS 指向這台 server，或登記裝置。");
    let page = app.get(USER, "/").await;
    page.assert_shows("請 admin 加入。");
    page.assert_shows("還沒有收到查詢。先登記裝置。");
}

async fn seeded() -> App {
    let app = App::new();
    let (phone, _) = app.device(USER, "Phone").await;
    let old = Entry {
        at: now() - 2 * 86_400,
        ..query(Source::Device(phone), "old.example", Outcome::Blocked)
    };
    app.log(&[
        old,
        query(Source::Device(phone), "ads.example", Outcome::Blocked),
        query(Source::Device(phone), "a.example", Outcome::Allowed),
        query(Source::Device(phone), "b.example", Outcome::Allowed),
        query(unregistered(IP), "other.example", Outcome::Blocked),
    ]);
    app
}

#[tokio::test]
async fn a_user_sees_the_numbers_of_their_devices_for_24_hours() {
    let app = seeded().await;
    let page = app.get(USER, "/").await;
    page.assert_shows("最近 24 小時，只計算你的裝置。");
    for wanted in ["3次查詢", "1次攔截", "33%攔截比例"] {
        let text = page.text().replace(char::is_whitespace, "");
        assert!(text.contains(wanted), "no {wanted} in {text}");
    }
    page.assert_shows("ads.example");
    page.assert_shows("Phone");
    page.assert_hides("other.example");
    page.assert_hides("old.example");
    assert!(page.body.contains(r#"href="/logs?q=ads.example""#));
    assert!(page.body.contains(r#"href="/logs?q=Phone""#));
    assert!(page.body.contains(r#"href="/logs?result=block""#));
}

#[tokio::test]
async fn the_admin_also_counts_unregistered_devices() {
    let app = seeded().await;
    let page = app.get(ADMIN, "/").await;
    page.assert_shows("最近 24 小時，包含沒有登記的裝置。");
    page.assert_shows("other.example");
    page.assert_shows(IP);
    page.assert_hides("ads.example");
}

#[tokio::test]
async fn opening_the_overview_writes_the_waiting_entries_first() {
    let app = App::new();
    app.state
        .dns
        .log
        .push(query(unregistered(IP), "fresh.example", Outcome::Blocked));
    app.get(ADMIN, "/").await.assert_shows("fresh.example");
}
