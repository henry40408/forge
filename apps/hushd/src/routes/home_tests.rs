use crate::dns::resolve::Source;
use crate::logs::{Entry, Outcome, Reason};
use crate::routes::support_tests::{ADMIN, App, USER, because, query, unregistered};
use crate::state::now;
use ui::Lang;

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

fn answered(reason: Reason) -> Entry {
    let entry = query(unregistered(IP), "a.example", Outcome::Allowed);
    because(entry, reason)
}

async fn assert_figure(app: &App, lang: Lang, number: &str, label: &str) {
    let page = app.get_in(ADMIN, "/", lang).await;
    let figure = format!(r#"<li><h2>{number}</h2><p class="meta">{label}</p></li>"#);
    assert!(page.body.contains(&figure), "no {figure} in {}", page.body);
}

#[tokio::test]
async fn the_cache_hit_rate_is_the_rounded_share_of_answers_from_the_cache() {
    let app = App::new();
    app.log(&[answered(Reason::Upstream)]);
    assert_figure(&app, Lang::ZhHant, "0%", "快取命中率").await;
    app.log(&[answered(Reason::Cache), answered(Reason::Cache)]);
    assert_figure(&app, Lang::ZhHant, "67%", "快取命中率").await;
    assert_figure(&app, Lang::En, "67%", "Cache hit rate").await;
}

#[tokio::test]
async fn the_cache_hit_rate_is_left_out_when_no_answer_counts() {
    let app = seeded().await;
    let page = app.get(ADMIN, "/").await;
    page.assert_shows("攔截比例");
    page.assert_hides("快取命中率");
}
