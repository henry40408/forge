use crate::routes::support_tests::{
    ADMIN, App, DAY, HOUR, NOW, ORIGIN, Page, Report, State, USER, moment, request, uuid_text,
};
use axum::body::Body;
use axum::http::StatusCode;
use ui::Lang;

struct Seed {
    app: App,
    project: i64,
    check: i64,
    path: String,
}

fn seeded(state: State) -> Seed {
    let app = App::new();
    app.services();
    let project = app.project(USER, "nas");
    let check = app.check(project, "backup", state);
    let path = format!("/checks/{check}");
    Seed {
        app,
        project,
        check,
        path,
    }
}

impl Seed {
    async fn page(&self) -> Page {
        self.app.get(USER, &self.path).await
    }

    fn report(&self, report: &Report) -> i64 {
        self.app.report(self.check, report)
    }

    async fn press(&self, action: &str) -> Page {
        let path = format!("{}/{action}", self.path);
        self.app.post(USER, &path, &[]).await
    }

    async fn page_for_host(&self, host: Option<&str>) -> Page {
        let mut builder = request(USER, "GET", &self.path, Lang::ZhHant);
        if let Some(host) = host {
            builder = builder.header("host", host);
        }
        self.app.send(builder.body(Body::empty()).unwrap()).await
    }
}

fn shown_logs(page: &Page) -> Vec<&str> {
    page.body
        .split("<summary>log</summary>")
        .skip(1)
        .map(|rest| {
            let (_, content) = rest.split_once("<pre").unwrap();
            let (_, content) = content.split_once('>').unwrap();
            content.split_once("</pre>").unwrap().0
        })
        .collect()
}

#[tokio::test]
async fn the_page_shows_the_status_and_the_plan() {
    let seed = seeded(State::Normal);
    let page = seed.page().await;
    page.assert_ok();
    page.assert_state("p", "", "正常");
    page.assert_shows("每 1 天 · 寬限時間 1 小時 · 執行時限 1 小時");
    page.assert_shows(&format!(
        "上次 {}，下次 {}",
        moment(NOW - HOUR),
        moment(NOW - HOUR + DAY)
    ));
    page.assert_has(&format!(r#"href="/projects/{}""#, seed.project));
    for heading in ["最近的回報", "通知管道", "怎麼回報", "刪除檢查"] {
        page.assert_shows(heading);
    }
    page.assert_shows("暫停");
    page.assert_shows("修改");
    page.assert_shows("紀錄會一起刪除，回報網址立即失效。");
    for action in ["pause", "renew", "edit", "delete"] {
        page.assert_has(&format!(r#"action="{}/{action}""#, seed.path));
    }
    let english = seed.app.get_in(USER, &seed.path, Lang::En).await;
    english.assert_shows("Every 1 day · grace time 1 hour · run limit 1 hour");
}

#[tokio::test]
async fn a_cron_check_shows_its_expression_and_zone() {
    let seed = seeded(State::New);
    seed.app
        .execute("UPDATE checks SET by_cron = 1, cron = '0 3 * * 1-5', zone = 'Europe/London'");
    let page = seed.page().await;
    page.assert_shows("0 3 * * 1-5");
    page.assert_shows("Europe/London");
    page.assert_hides("每 1 天");
}

#[tokio::test]
async fn every_status_has_its_text_and_look() {
    let cases = [
        (State::New, " muted", "還沒回報", "No report yet"),
        (State::Normal, "", "正常", "Normal"),
        (State::Running, "", "執行中", "Running"),
        (
            State::RanLong,
            " error",
            "逾時：執行太久",
            "Overdue: ran too long",
        ),
        (State::Failed, " error", "失敗", "Failed"),
        (
            State::Late,
            " error",
            "逾時：沒有準時回報",
            "Overdue: no report in time",
        ),
        (State::Paused, " muted", "已暫停", "Paused"),
    ];
    for (state, look, chinese, english) in cases {
        let seed = seeded(state);
        seed.page().await.assert_state("p", look, chinese);
        let page = seed.app.get_in(USER, &seed.path, Lang::En).await;
        page.assert_state("p", look, english);
    }
}

#[tokio::test]
async fn a_check_without_reports_says_so() {
    let page = seeded(State::New).page().await;
    page.assert_shows("還沒有收到回報。");
    page.assert_shows("第一次回報後開始計時");
}

#[tokio::test]
async fn reports_are_listed_newest_first_with_their_duration() {
    let seed = seeded(State::Failed);
    seed.report(&Report {
        at: NOW - 2 * DAY,
        took: Some(120),
        ..Report::default()
    });
    seed.report(&Report {
        at: NOW - HOUR,
        failed: true,
        ..Report::default()
    });
    let page = seed.page().await;
    page.assert_state("span", " error", "失敗");
    page.assert_state("span", "", "完成");
    page.assert_shows("執行 2 分鐘");
    page.assert_shows("只保留最近 100 次。");
    page.assert_hides("還沒有收到回報");
    page.assert_in_order(&[
        "最近的回報",
        &moment(NOW - HOUR),
        "完成",
        &moment(NOW - 2 * DAY),
    ]);
    assert!(shown_logs(&page).is_empty());
}

#[tokio::test]
async fn a_failed_report_shows_its_exit_code_when_it_has_one() {
    let seed = seeded(State::Failed);
    seed.report(&Report {
        failed: true,
        ..Report::default()
    });
    seed.report(&Report {
        failed: true,
        exit_code: Some(23),
        ..Report::default()
    });
    let cases = [
        (Lang::ZhHant, "失敗（exit code 23）", "失敗"),
        (Lang::En, "Failed (exit code 23)", "Failed"),
    ];
    for (lang, with_code, without_code) in cases {
        let page = seed.app.get_in(USER, &seed.path, lang).await;
        page.assert_state("p", " error", without_code);
        page.assert_state("span", " error", with_code);
        page.assert_state("span", " error", without_code);
    }
}

#[tokio::test]
async fn an_open_run_is_listed_as_started() {
    let seed = seeded(State::Running);
    let page = seed.page().await;
    page.assert_state("span", " muted", "開始");
}

#[tokio::test]
async fn a_log_is_shown_as_text() {
    let seed = seeded(State::Normal);
    seed.report(&Report {
        log: b"</pre><script>alert(1)</script> & \"q\"",
        ..Report::default()
    });
    let page = seed.page().await;
    page.assert_lacks("<script>alert");
    assert_eq!(
        shown_logs(&page),
        ["&lt;/pre&gt;&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;q&quot;"]
    );
}

#[tokio::test]
async fn a_log_loses_control_characters_and_keeps_lines_and_tabs() {
    let seed = seeded(State::Normal);
    seed.report(&Report {
        log: b"one\ttab\ntwo\rthree\x00\x07\x1b[31mred\x7f",
        ..Report::default()
    });
    let page = seed.page().await;
    assert_eq!(shown_logs(&page), ["one\ttab\ntwo\nthree[31mred"]);
}

#[tokio::test]
async fn a_log_that_is_not_utf8_is_still_shown() {
    let seed = seeded(State::Normal);
    seed.report(&Report {
        log: b"\x80\x80start \xff end",
        ..Report::default()
    });
    let page = seed.page().await;
    assert_eq!(shown_logs(&page), ["start \u{fffd} end"]);
}

#[tokio::test]
async fn a_log_that_was_too_large_or_cut_off_says_so() {
    let large = seeded(State::Normal);
    large.report(&Report {
        log_state: 1,
        ..Report::default()
    });
    let page = large.page().await;
    page.assert_shows("log 超過 1 MB，沒有保留。");
    page.assert_hides("不完整");
    let cut = seeded(State::Normal);
    cut.report(&Report {
        log: b"half a line",
        log_state: 2,
        ..Report::default()
    });
    let page = cut.page().await;
    page.assert_shows("log 傳到一半中斷，不完整。");
    assert_eq!(shown_logs(&page), ["half a line"]);
    let english = cut.app.get_in(USER, &cut.path, Lang::En).await;
    english.assert_shows("The log is incomplete: the connection broke.");
}

fn older_link(page: &Page) -> Option<String> {
    let (before, _) = page.body.split_once(">較早的回報</a>")?;
    let (_, href) = before.rsplit_once(r#"href=""#)?;
    Some(href.trim_end_matches('"').to_owned())
}

fn logs_from(newest: i64, oldest: i64) -> Vec<String> {
    (oldest..=newest)
        .rev()
        .map(|number| format!("entry {number}."))
        .collect()
}

fn numbered_reports(seed: &Seed, count: i64) {
    for number in 1..=count {
        let log = format!("entry {number}.");
        seed.report(&Report {
            at: NOW - DAY + number,
            log: log.as_bytes(),
            ..Report::default()
        });
    }
}

#[tokio::test]
async fn reports_come_20_to_a_page() {
    let seed = seeded(State::Normal);
    numbered_reports(&seed, 45);
    let first = seed.page().await;
    assert_eq!(shown_logs(&first), logs_from(45, 26));
    first.assert_hides("最新的回報");
    let second_path = older_link(&first).expect("no older link");
    assert!(
        second_path.starts_with(&format!("{}?before=", seed.path)),
        "{second_path}"
    );
    let second = seed.app.get(USER, &second_path).await;
    assert_eq!(shown_logs(&second), logs_from(25, 6));
    second.assert_shows("最新的回報");
    second.assert_has(&format!(r#"href="{}""#, seed.path));
    let third = seed.app.get(USER, &older_link(&second).unwrap()).await;
    assert_eq!(shown_logs(&third), logs_from(5, 1));
    assert_eq!(older_link(&third), None);
}

#[tokio::test]
async fn exactly_20_reports_need_no_older_page() {
    let seed = seeded(State::Normal);
    numbered_reports(&seed, 20);
    let page = seed.page().await;
    assert_eq!(shown_logs(&page).len(), 20);
    assert_eq!(older_link(&page), None);
}

fn assert_address(page: &Page, address: &str) {
    assert!(
        page.tag("input", &[("value", address)]).is_some(),
        "no address {address} in {}",
        page.body
    );
    let one_line = format!("./backup.sh; curl -fsS -m 10 --retry 5 {address}/$?");
    let with_log = [
        format!("curl -fsS -m 10 --retry 5 {address}/start"),
        "./backup.sh > /tmp/backup.log 2>&1".to_owned(),
        "code=$?".to_owned(),
        format!(
            "tail -c 10240 /tmp/backup.log | curl -fsS -m 10 --retry 5 --data-binary @- {address}/$code"
        ),
    ]
    .join("\n");
    for example in [one_line, with_log] {
        page.assert_has(&format!(
            r#"<pre tabindex="0">{}</pre>"#,
            ui::escape(&example)
        ));
    }
}

#[tokio::test]
async fn the_report_address_uses_the_external_address() {
    let seed = seeded(State::New);
    let page = seed.page_for_host(Some("elsewhere.example")).await;
    assert_address(&page, &format!("{ORIGIN}/ping/{}", uuid_text(seed.check)));
    page.assert_hides("admin 還沒設定對外網址");
    page.assert_lacks("elsewhere.example");
    page.assert_shows("回報網址");
    page.assert_shows("知道這個網址的人都能回報。外流時換一個，舊的立即失效。");
}

#[tokio::test]
async fn the_report_examples_are_explained_in_both_languages() {
    let seed = seeded(State::New);
    let cases = [
        (
            Lang::ZhHant,
            "在工作後面加上這一行，成功和失敗都會回報：",
            "也回報開始，並附上 log：",
            "網址的最後是 exit code：0 是完成，1 到 255 是失敗。",
        ),
        (
            Lang::En,
            "Add this after your job to report success and failure:",
            "Also report the start, with a log:",
            "The address ends with the exit code: 0 is done, 1 to 255 is failed.",
        ),
    ];
    for (lang, one_line, with_log, ending) in cases {
        let page = seed.app.get_in(USER, &seed.path, lang).await;
        page.assert_in_order(&[one_line, "./backup.sh;", with_log, "code=$?", ending]);
        page.assert_has(&format!(r#"<p class="meta">{ending}</p>"#));
    }
}

#[tokio::test]
async fn without_an_external_address_the_host_is_used_but_not_stored() {
    let seed = seeded(State::New);
    seed.app.execute("UPDATE settings SET base_url = NULL");
    let path = format!("/ping/{}", uuid_text(seed.check));
    let cases = [
        ("monitor.example.org", "https://monitor.example.org"),
        (
            "monitor.example.org:8443",
            "https://monitor.example.org:8443",
        ),
        ("localhost:8080", "http://localhost:8080"),
        ("192.168.1.5:8080", "http://192.168.1.5:8080"),
        ("[::1]:8080", "http://[::1]:8080"),
    ];
    for (host, origin) in cases {
        let page = seed.page_for_host(Some(host)).await;
        assert_address(&page, &format!("{origin}{path}"));
        page.assert_shows("admin 還沒設定對外網址。先確認排程工作連得到這個網址。");
    }
    assert_eq!(seed.app.string("SELECT base_url FROM settings"), None);
}

#[tokio::test]
async fn a_strange_host_leaves_only_the_path() {
    let seed = seeded(State::New);
    seed.app.execute("UPDATE settings SET base_url = NULL");
    let path = format!("/ping/{}", uuid_text(seed.check));
    let hosts = [
        None,
        Some(r#"evil"><script>"#),
        Some("a.example/path"),
        Some("user@a.example"),
        Some("a.example; rm -rf x"),
        Some("$(id).example"),
        Some("a.example:port"),
    ];
    for host in hosts {
        let page = seed.page_for_host(host).await;
        assert_address(&page, &path);
        page.assert_lacks("<script>");
        page.assert_lacks("a.example");
        page.assert_lacks("$(id)");
    }
}

fn with_waiting_trouble(seed: &Seed) {
    let channel = seed.app.ntfy(seed.project, "phone");
    seed.app.enable(seed.check, channel);
    seed.app.delivery(channel, seed.check);
}

#[tokio::test]
async fn pausing_and_resuming_are_confirmed() {
    let seed = seeded(State::Failed);
    with_waiting_trouble(&seed);
    let response = seed.press("pause").await;
    response.assert_redirect(&seed.path, &[("paused", "1")]);
    let page = seed.app.follow(USER, &response).await;
    page.assert_shows("已暫停，仍然接受回報，但不通知。");
    page.assert_shows("恢復");
    page.assert_has(&format!(r#"action="{}/resume""#, seed.path));
    assert_eq!(seed.app.number("SELECT paused FROM checks"), 1);
    assert_eq!(seed.app.count("deliveries"), 0);
    let response = seed.press("resume").await;
    response.assert_redirect(&seed.path, &[("resumed", "1")]);
    let page = seed.app.follow(USER, &response).await;
    page.assert_shows("已恢復。");
    assert_eq!(seed.app.number("SELECT paused FROM checks"), 0);
    assert_eq!(seed.app.count("deliveries"), 0);
}

#[tokio::test]
async fn pausing_forgets_a_trouble_that_nobody_was_told() {
    let seed = seeded(State::Failed);
    with_waiting_trouble(&seed);
    seed.press("pause").await;
    assert_eq!(seed.app.number("SELECT alerted FROM checks"), 0);
    let told = seeded(State::Failed);
    told.press("pause").await;
    assert_eq!(told.app.number("SELECT alerted FROM checks"), 1);
}

#[tokio::test]
async fn resuming_a_check_nobody_was_told_about_counts_from_now() {
    let seed = seeded(State::Late);
    seed.app
        .execute("UPDATE checks SET paused = 1, alerted = 0");
    let response = seed.press("resume").await;
    let page = seed.app.follow(USER, &response).await;
    page.assert_state("p", "", "正常");
}

#[tokio::test]
async fn resuming_a_known_overdue_check_leaves_it_overdue() {
    let seed = seeded(State::Late);
    seed.app.execute("UPDATE checks SET paused = 1");
    let response = seed.press("resume").await;
    let page = seed.app.follow(USER, &response).await;
    page.assert_state("p", " error", "逾時：沒有準時回報");
    assert_eq!(seed.app.count("deliveries"), 0);
}

#[tokio::test]
async fn a_code_that_does_not_match_the_check_shows_nothing() {
    for (state, query) in [
        (State::Normal, "paused=1"),
        (State::Paused, "resumed=1"),
        (State::Normal, "unknown=1"),
    ] {
        let seed = seeded(state);
        let page = seed.app.get(USER, &format!("{}?{query}", seed.path)).await;
        page.assert_ok();
        page.assert_lacks(r#"role="status""#);
        page.assert_hides("已暫停，仍然接受回報");
        page.assert_hides("已恢復");
    }
}

#[tokio::test]
async fn renewing_gives_a_new_address() {
    let seed = seeded(State::Normal);
    let old = uuid_text(seed.check);
    let response = seed.press("renew").await;
    response.assert_redirect(&seed.path, &[("renewed", "1")]);
    let page = seed.app.follow(USER, &response).await;
    page.assert_shows("已換成新的網址，舊的已失效。記得更新排程工作裡的指令。");
    page.assert_lacks(&old);
    page.assert_has(&format!(r#"value="{ORIGIN}/ping/"#));
    let count = format!(
        "SELECT count(*) FROM checks WHERE uuid = X'{}'",
        old.replace('-', "")
    );
    assert_eq!(seed.app.number(&count), 0);
}

#[tokio::test]
async fn channels_of_a_check_are_chosen_from_its_project() {
    let seed = seeded(State::Normal);
    let phone = seed.app.ntfy(seed.project, "phone");
    let push = seed.app.pushover(seed.project, "push");
    seed.app.enable(seed.check, push);
    let other = seed.app.project(ADMIN, "admins");
    let foreign = seed.app.ntfy(other, "foreign");
    let page = seed.page().await;
    page.assert_shows("phone（ntfy）");
    page.assert_shows("push（Pushover）");
    page.assert_hides("foreign");
    let on = |id: i64| {
        let value = id.to_string();
        page.tag("input", &[("name", "on"), ("value", &value)])
            .unwrap()
            .contains("checked")
    };
    assert!(!on(phone));
    assert!(on(push));
    let chosen = [phone.to_string(), foreign.to_string()];
    let fields = [("on", chosen[0].as_str()), ("on", chosen[1].as_str())];
    let path = format!("{}/channels", seed.path);
    let response = seed.app.post(USER, &path, &fields).await;
    response.assert_redirect(&seed.path, &[("channels", "1")]);
    let page = seed.app.follow(USER, &response).await;
    page.assert_shows("已儲存通知管道。");
    assert_eq!(seed.app.count("check_channels"), 1);
    assert_eq!(
        seed.app.number("SELECT channel_id FROM check_channels"),
        phone
    );
}

#[tokio::test]
async fn a_check_with_no_channel_on_warns() {
    let seed = seeded(State::Normal);
    let phone = seed.app.ntfy(seed.project, "phone");
    seed.app.enable(seed.check, phone);
    seed.page().await.assert_hides("沒有啟用通知管道");
    let response = seed.press("channels").await;
    let page = seed.app.follow(USER, &response).await;
    page.assert_has(r#"role="alert""#);
    page.assert_shows("沒有啟用通知管道，不會收到通知。");
    assert_eq!(seed.app.count("check_channels"), 0);
}

#[tokio::test]
async fn a_project_without_channels_links_to_adding_one() {
    let seed = seeded(State::Normal);
    let page = seed.page().await;
    page.assert_shows("這個專案還沒有通知管道。");
    page.assert_shows("新增一個");
    page.assert_has(&format!(r#"href="/projects/{}/channels""#, seed.project));
}

#[tokio::test]
async fn deleting_a_check_asks_first() {
    let seed = seeded(State::Normal);
    seed.app.check(seed.project, "kept", State::New);
    let path = format!("{}/delete", seed.path);
    let confirm = seed.app.get(USER, &path).await;
    confirm.assert_shows("刪除「backup」？");
    confirm.assert_shows("紀錄會一起刪除，回報網址立即失效。");
    confirm.assert_has(&format!(r#"action="{path}""#));
    assert_eq!(seed.app.count("checks"), 2);
    let response = seed.press("delete").await;
    let project = format!("/projects/{}", seed.project);
    response.assert_redirect(&project, &[("deleted", "1")]);
    let page = seed.app.follow(USER, &response).await;
    page.assert_shows("已刪除檢查。");
    page.assert_shows("kept");
    page.assert_hides("backup");
    assert_eq!(seed.app.count("checks"), 1);
    let gone = seed.page().await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_run_below_a_second_has_no_stray_space() {
    let seed = seeded(State::Normal);
    seed.report(&Report {
        took: Some(0),
        ..Report::default()
    });
    seed.page().await.assert_shows("執行不到 1 秒");
}
