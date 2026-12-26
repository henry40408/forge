use crate::dns::resolve::Transport;
use crate::dns::upstream::Health;
use crate::dns::upstream::address::Address;
use crate::routes::support_tests::{ADMIN, App, Page};
use crate::support_tests::{FakeUpstream, Question};
use axum::http::StatusCode;
use std::time::{Duration, Instant};

const HEALTH_WAIT: Duration = Duration::from_secs(10);

async fn add(app: &App, address: &str) -> Page {
    app.post(ADMIN, "/upstreams", &[("address", address)]).await
}

async fn added(app: &App, address: &str) -> i64 {
    let response = add(app, address).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
    app.number("SELECT max(id) FROM upstreams")
}

fn order(app: &App) -> Vec<String> {
    let conn = crate::state::lock_db(&app.state.db);
    let mut statement = conn
        .prepare("SELECT address FROM upstreams ORDER BY position")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

async fn wait_for(app: &App, address: &str, health: Health) {
    let address = Address::parse(address).unwrap();
    let deadline = Instant::now() + HEALTH_WAIT;
    while app.state.dns.upstreams.health(&address) != health {
        assert!(Instant::now() < deadline, "never {health:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn an_added_upstream_is_stored_and_used_at_once() {
    let app = App::new();
    let upstream = FakeUpstream::answering(1);
    let address = upstream.address.to_string();
    let response = add(&app, &format!("  {address} ")).await;
    let id = app.number("SELECT id FROM upstreams").to_string();
    response.assert_redirect("/upstreams", &[("added", &id)]);
    assert_eq!(order(&app), std::slice::from_ref(&address));
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows(&format!("已新增 {address}，種類是 一般 DNS。"));
    page.assert_shows("第 1 順位");
    resolve(&app, "through.example").await;
    assert_eq!(upstream.queries_for("through.example").len(), 1);
}

#[tokio::test]
async fn an_unreadable_address_is_rejected_and_kept() {
    let app = App::new();
    let response = add(&app, "garbage").await;
    response.assert_rejected("看不懂「garbage」。輸入 DoH 網址、DoT 主機名稱，或一般 DNS 的 IP。");
    assert!(response.body.contains(r#"value="garbage""#));
    assert_eq!(app.count("upstreams"), 0);
}

#[tokio::test]
async fn the_same_address_cannot_be_added_twice() {
    let app = App::new();
    added(&app, "127.0.0.1:5999").await;
    let response = add(&app, "127.0.0.1:5999").await;
    response.assert_rejected("已經有這個上游。");
    assert_eq!(app.count("upstreams"), 1);
}

#[tokio::test]
async fn the_11th_upstream_is_rejected() {
    let app = App::new();
    for port in 5900..5910 {
        added(&app, &format!("127.0.0.1:{port}")).await;
    }
    let response = add(&app, "127.0.0.1:5999").await;
    response.assert_rejected("上游最多 10 個");
    assert_eq!(app.count("upstreams"), 10);
}

#[tokio::test]
async fn moving_swaps_two_positions() {
    let app = App::new();
    let first = added(&app, "127.0.0.1:5901").await;
    added(&app, "127.0.0.1:5902").await;
    let path = format!("/upstreams/{first}/move");
    let response = app.post(ADMIN, &path, &[("direction", "down")]).await;
    response.assert_redirect("/upstreams", &[("moved", &first.to_string())]);
    assert_eq!(order(&app), ["127.0.0.1:5902", "127.0.0.1:5901"]);
    let page = app.follow(ADMIN, &response).await;
    page.assert_shows("127.0.0.1:5901 改為第 2 順位。");
    app.post(ADMIN, &path, &[("direction", "up")]).await;
    assert_eq!(order(&app), ["127.0.0.1:5901", "127.0.0.1:5902"]);
}

#[tokio::test]
async fn the_ends_cannot_be_moved_past() {
    let app = App::new();
    let first = added(&app, "127.0.0.1:5901").await;
    let second = added(&app, "127.0.0.1:5902").await;
    let page = app.get(ADMIN, "/upstreams").await;
    assert_eq!(page.body.matches(" disabled").count(), 2, "{}", page.body);
    assert!(!page.body.contains("aria-pressed"));
    for (id, direction) in [(first, "up"), (second, "down"), (999, "up")] {
        let path = format!("/upstreams/{id}/move");
        let response = app.post(ADMIN, &path, &[("direction", direction)]).await;
        assert!(!response.status.is_server_error());
    }
    assert_eq!(order(&app), ["127.0.0.1:5901", "127.0.0.1:5902"]);
}

#[tokio::test]
async fn deleting_uses_the_id_so_a_stale_page_removes_nothing_else() {
    let app = App::new();
    let first = added(&app, "127.0.0.1:5901").await;
    added(&app, "127.0.0.1:5902").await;
    let path = format!("/upstreams/{first}/delete");
    let response = app.post(ADMIN, &path, &[]).await;
    response.assert_redirect("/upstreams", &[("deleted", "1")]);
    app.follow(ADMIN, &response).await.assert_shows("已刪除。");
    let again = app.post(ADMIN, &path, &[]).await;
    assert!(!again.status.is_server_error());
    assert_eq!(order(&app), ["127.0.0.1:5902"]);
}

#[tokio::test]
async fn no_upstream_is_an_alert_on_the_overview_for_the_admin() {
    let app = App::new();
    let home = app.get(ADMIN, "/").await;
    assert!(home.body.contains(r#"role="alert""#));
    home.assert_shows("沒有上游 DNS，沒有被攔截的網域都查不到。到上游 DNS 新增。");
    let home = app.get("bob", "/").await;
    home.assert_hides("沒有上游 DNS");
    let page = app.get(ADMIN, "/upstreams").await;
    page.assert_shows("沒有上游 DNS，沒有被攔截的網域都查不到。");
}

#[tokio::test]
async fn plain_beside_encrypted_is_warned_about() {
    let app = App::new();
    let warning = "輪到一般 DNS 時，查詢內容不加密。";
    added(&app, "127.0.0.1:5901").await;
    app.get(ADMIN, "/upstreams").await.assert_hides(warning);
    added(&app, "https://127.0.0.1:1/dns-query").await;
    app.get(ADMIN, "/upstreams").await.assert_shows(warning);
}

#[tokio::test]
async fn a_new_upstream_is_not_checked_yet_then_marked_when_silent() {
    let app = App::new();
    let silent = FakeUpstream::silent();
    let address = silent.address.to_string();
    added(&app, &address).await;
    app.get(ADMIN, "/upstreams")
        .await
        .assert_shows("還沒有檢查");
    wait_for(&app, &address, Health::Down).await;
    app.get(ADMIN, "/upstreams").await.assert_shows("沒有回應");
    let home = app.get(ADMIN, "/").await;
    home.assert_shows("上游 DNS 沒有回應，沒有被攔截的網域都查不到。到上游 DNS 檢查。");
    app.get("bob", "/").await.assert_hides("沒有回應");
}

#[tokio::test]
async fn one_silent_upstream_of_two_is_named_on_the_overview() {
    let app = App::new();
    let healthy = FakeUpstream::answering(1);
    let silent = FakeUpstream::silent();
    added(&app, &healthy.address.to_string()).await;
    added(&app, &silent.address.to_string()).await;
    wait_for(&app, &healthy.address.to_string(), Health::Up).await;
    wait_for(&app, &silent.address.to_string(), Health::Down).await;
    app.get(ADMIN, "/upstreams").await.assert_shows("正常");
    let home = app.get(ADMIN, "/").await;
    home.assert_shows(&format!(
        "上游 DNS「{}」沒有回應，目前改用其他上游。",
        silent.address
    ));
}

async fn resolve(app: &App, domain: &str) {
    let question = Question::a(domain).bytes();
    let source = crate::dns::resolve::Source::Device(1);
    let dns = app.state.dns.clone();
    let step = dns.start(&question, source, Transport::Udp);
    if let crate::dns::resolve::Step::AskUpstream(pending) = step {
        dns.finish(pending).await;
    }
}

#[tokio::test]
async fn changing_the_upstreams_empties_the_cache() {
    let app = App::new();
    let upstream = FakeUpstream::answering(1);
    added(&app, &upstream.address.to_string()).await;
    resolve(&app, "kept.example").await;
    resolve(&app, "kept.example").await;
    assert_eq!(upstream.queries_for("kept.example").len(), 1);
    added(&app, "127.0.0.1:5999").await;
    resolve(&app, "kept.example").await;
    assert_eq!(upstream.queries_for("kept.example").len(), 2);
}
