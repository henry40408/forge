use super::super::wire::{NOERROR, REFUSED, SERVFAIL};
use super::Health;
use super::address::Address;
use super::fake_tests::*;

#[tokio::test(flavor = "multi_thread")]
async fn the_first_upstream_answers_and_the_second_is_not_asked() {
    let first = Fake::start(Mode::Answer(1));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    for name in ["a.example.test", "b.example.test", "c.example.test"] {
        assert_eq!(marker(upstreams.ask(&query(name)).await), 1);
    }
    assert!(second.questions().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_upstreams_there_is_no_answer_at_once() {
    let upstreams = upstreams(Vec::new());
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert!(answer.is_none());
    assert!(elapsed < millis(500), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn after_two_seconds_without_a_reply_the_next_one_is_asked() {
    let first = Fake::start(Mode::Silent);
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed >= millis(1900), "{elapsed:?}");
    assert!(elapsed < millis(2800), "{elapsed:?}");
    assert_eq!(first.questions().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_single_upstream_gets_more_than_two_seconds() {
    let only = Fake::start(Mode::Late(millis(3500), 1));
    let upstreams = upstreams(vec![only.address()]);
    let (answer, _) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_upstream_gets_all_the_remaining_time() {
    let first = Fake::start(Mode::Silent);
    let last = Fake::start(Mode::Late(millis(2500), 2));
    let upstreams = upstreams(vec![first.address(), last.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed >= millis(4400), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_given_up_after_five_seconds() {
    let only = Fake::start(Mode::Silent);
    let upstreams = upstreams(vec![only.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert!(answer.is_none());
    assert!(elapsed >= millis(4800), "{elapsed:?}");
    assert!(elapsed < millis(5600), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn three_upstreams_share_the_five_seconds_in_order() {
    let fakes = [
        Fake::start(Mode::Silent),
        Fake::start(Mode::Silent),
        Fake::start(Mode::Answer(3)),
    ];
    let upstreams = upstreams(fakes.iter().map(Fake::address).collect());
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 3);
    assert!(elapsed >= millis(3800), "{elapsed:?}");
    assert!(elapsed < millis(4900), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn three_silent_upstreams_still_end_at_five_seconds() {
    let fakes = [Mode::Silent; 3].map(Fake::start);
    let upstreams = upstreams(fakes.iter().map(Fake::address).collect());
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert!(answer.is_none());
    assert!(elapsed < millis(5600), "{elapsed:?}");
    assert!(fakes.iter().all(|fake| fake.questions().len() == 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_error_moves_on_at_once() {
    let second = Fake::start(Mode::Answer(2));
    let refused = super::address::Address::Plain(closed_port());
    let upstreams = upstreams(vec![refused, second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed < millis(1000), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn servfail_counts_as_the_reply() {
    let first = Fake::start(Mode::Rcode(SERVFAIL));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let answer = upstreams.ask(&query("a.example.test")).await;
    assert_eq!(answer.expect("an answer").rcode, SERVFAIL);
    assert!(second.questions().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_moves_on_to_the_next_upstream() {
    let first = Fake::start(Mode::Rcode(REFUSED));
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "a.example.test").await;
    let answer = answer.expect("an answer");
    assert_eq!(answer.rcode, NOERROR);
    assert_eq!(answer.message.last(), Some(&2));
    assert!(elapsed < millis(1000), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_is_returned_when_all_refuse() {
    let fakes = [Mode::Rcode(REFUSED); 2].map(Fake::start);
    let upstreams = upstreams(fakes.iter().map(Fake::address).collect());
    let answer = upstreams.ask(&query("a.example.test")).await;
    assert_eq!(answer.expect("an answer").rcode, REFUSED);
    assert!(fakes.iter().all(|fake| fake.questions().len() == 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_is_returned_when_no_other_upstream_replies() {
    let first = Fake::start(Mode::Rcode(REFUSED));
    let second = Fake::start(Mode::Silent);
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let answer = upstreams.ask(&query("a.example.test")).await;
    assert_eq!(answer.expect("an answer").rcode, REFUSED);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upstream_without_an_address_leaves_its_time_to_the_others() {
    let slow = Fake::start(Mode::Late(millis(3000), 1));
    let unknown = Address::parse("nowhere.invalid").unwrap();
    let upstreams = upstreams(vec![slow.address(), unknown.clone()]);
    wait_for_health(&upstreams, &slow.address(), Health::Down).await;
    wait_for_health(&upstreams, &unknown, Health::Down).await;
    assert_eq!(marker(upstreams.ask(&query("a.example.test")).await), 1);
}
