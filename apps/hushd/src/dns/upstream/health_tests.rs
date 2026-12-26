use super::Health;
use super::fake_tests::*;
use super::settings::Settings;

#[tokio::test(flavor = "multi_thread")]
async fn a_new_upstream_is_probed_with_the_root_ns_question() {
    let only = Fake::start(Mode::Answer(1));
    let upstreams = upstreams(vec![only.address()]);
    wait_for_health(&upstreams, &only.address(), Health::Up).await;
    assert_eq!(only.probes(), 1);
    assert!(only.questions().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upstream_is_unchecked_until_the_probe_ends_and_down_without_a_reply() {
    let only = Fake::start(Mode::Silent);
    let upstreams = upstreams(vec![only.address()]);
    assert_eq!(upstreams.health(&only.address()), Health::Unchecked);
    tokio::time::sleep(millis(1000)).await;
    assert_eq!(upstreams.health(&only.address()), Health::Unchecked);
    wait_for_health(&upstreams, &only.address(), Health::Down).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn three_timeouts_and_an_unanswered_probe_mark_an_upstream() {
    let first = Fake::start(Mode::Answer(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Up).await;
    first.switch(Mode::Silent);
    let question = query("a.example.test");
    tokio::join!(
        upstreams.ask(&question),
        upstreams.ask(&question),
        upstreams.ask(&question),
    );
    wait_for_health(&upstreams, &first.address(), Health::Down).await;
    assert_eq!(first.probes(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_names_do_not_mark_an_upstream_that_answers_the_probe() {
    let first = Fake::start(Mode::SilentForSlowNames(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Up).await;
    let question = query("slow.example.test");
    tokio::join!(
        upstreams.ask(&question),
        upstreams.ask(&question),
        upstreams.ask(&question),
    );
    wait_until("the probe", millis(1000), || first.probes() == 2).await;
    tokio::time::sleep(millis(2300)).await;
    assert_eq!(upstreams.health(&first.address()), Health::Up);
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_restarts_the_count_of_timeouts() {
    let first = Fake::start(Mode::SilentForSlowNames(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Up).await;
    let slow = query("slow.example.test");
    tokio::join!(upstreams.ask(&slow), upstreams.ask(&slow));
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);
    tokio::join!(upstreams.ask(&slow), upstreams.ask(&slow));
    tokio::time::sleep(millis(300)).await;
    assert_eq!(first.probes(), 1);
    assert_eq!(upstreams.health(&first.address()), Health::Up);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marked_upstream_is_skipped() {
    let first = Fake::start(Mode::Silent);
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Down).await;
    first.switch(Mode::Answer(1));
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed < millis(1000), "{elapsed:?}");
    assert!(first.questions().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn when_all_are_marked_they_are_asked_in_order_anyway() {
    let first = Fake::start(Mode::Silent);
    let second = Fake::start(Mode::Silent);
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Down).await;
    wait_for_health(&upstreams, &second.address(), Health::Down).await;
    second.switch(Mode::Answer(2));
    let (answer, _) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert_eq!(first.questions().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_keeps_the_state_of_addresses_that_stay() {
    let down = Fake::start(Mode::Silent);
    let up = Fake::start(Mode::Answer(2));
    let added = Fake::start(Mode::Answer(3));
    let upstreams = upstreams(vec![down.address(), up.address()]);
    wait_for_health(&upstreams, &down.address(), Health::Down).await;
    wait_for_health(&upstreams, &up.address(), Health::Up).await;
    down.switch(Mode::Answer(1));

    upstreams.replace(vec![added.address(), down.address(), up.address()]);

    assert_eq!(upstreams.health(&down.address()), Health::Down);
    assert_eq!(upstreams.health(&up.address()), Health::Up);
    wait_for_health(&upstreams, &added.address(), Health::Up).await;
    assert_eq!(added.probes(), 1);
    assert_eq!(down.probes(), 1);
    assert_eq!(up.probes(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_changes_the_order_and_forgets_removed_addresses() {
    let first = Fake::start(Mode::Answer(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);

    upstreams.replace(vec![second.address(), first.address()]);
    assert_eq!(marker(upstreams.ask(&query("b.example.test")).await), 2);

    upstreams.replace(vec![second.address()]);
    second.switch(Mode::Silent);
    assert!(upstreams.ask(&query("c.example.test")).await.is_none());
    assert_eq!(first.questions().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_with_nothing_gives_no_answer_at_once() {
    let only = Fake::start(Mode::Answer(1));
    let upstreams = upstreams(vec![only.address()]);
    upstreams.replace(Vec::new());
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert!(answer.is_none());
    assert!(elapsed < millis(500), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marked_upstream_is_probed_again_after_fifteen_seconds() {
    let only = Fake::start(Mode::Silent);
    let upstreams = upstreams(vec![only.address()]);
    wait_for_health(&upstreams, &only.address(), Health::Down).await;
    only.switch(Mode::Answer(1));
    tokio::time::sleep(millis(13_000)).await;
    assert_eq!(only.probes(), 1);
    wait_until("the next probe", millis(4_000), || only.probes() == 2).await;
    wait_for_health(&upstreams, &only.address(), Health::Up).await;
}

#[test]
fn a_failed_lookup_is_repeated_every_fifteen_seconds() {
    assert_eq!(Settings::default().lookup_every, millis(15_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_connection_marks_an_upstream_at_once() {
    let only = Fake::start(Mode::AnswerOnceThenClose(1));
    let upstreams = upstreams(vec![only.address()]);
    wait_for_health(&upstreams, &only.address(), Health::Up).await;
    tokio::time::sleep(millis(100)).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    assert_eq!(upstreams.health(&only.address()), Health::Down);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_is_timed_and_the_probe_is_not() {
    let delay = millis(200);
    let only = Fake::start(Mode::Late(delay, 1));
    let upstreams = upstreams(vec![only.address()]);
    wait_for_health(&upstreams, &only.address(), Health::Up).await;
    assert_eq!(upstreams.latency(&only.address()), None);
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);
    let latency = upstreams.latency(&only.address()).expect("a latency");
    assert!(latency >= delay, "{latency:?}");
    assert!(latency < millis(1500), "{latency:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_is_not_timed() {
    let only = Fake::start(Mode::SilentForSlowNames(1));
    let upstreams = upstreams(vec![only.address()]);
    wait_for_health(&upstreams, &only.address(), Health::Up).await;
    let answer = upstreams.ask(&query("slow.example.test")).await;
    assert!(answer.is_none());
    assert_eq!(upstreams.health(&only.address()), Health::Up);
    assert_eq!(upstreams.latency(&only.address()), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn times_follow_the_address_through_order_changes_until_it_is_deleted() {
    let first = Fake::start(Mode::Answer(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    wait_for_health(&upstreams, &first.address(), Health::Up).await;
    wait_for_health(&upstreams, &second.address(), Health::Up).await;
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);
    let kept = upstreams.latency(&first.address());
    assert!(kept.is_some());
    assert_eq!(upstreams.latency(&second.address()), None);

    upstreams.replace(vec![second.address(), first.address()]);
    assert_eq!(upstreams.latency(&first.address()), kept);
    assert_eq!(marker(upstreams.ask(&query("b.example.test")).await), 2);
    assert!(upstreams.latency(&second.address()).is_some());

    upstreams.replace(vec![second.address()]);
    upstreams.replace(vec![second.address(), first.address()]);
    assert_eq!(upstreams.latency(&first.address()), None);
}
