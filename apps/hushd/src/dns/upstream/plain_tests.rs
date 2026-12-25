use super::fake_tests::*;
use std::collections::HashSet;

#[tokio::test(flavor = "multi_thread")]
async fn forged_udp_packets_do_not_fail_the_question() {
    let only = Fake::start(Mode::ForgedThenAnswer(1));
    let upstreams = upstreams(vec![only.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "example.test").await;
    assert_eq!(marker(answer), 1);
    assert!(elapsed < millis(1000), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_udp_packets_are_no_reply() {
    let first = Fake::start(Mode::OnlyForged);
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed >= millis(1900), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_name_of_a_reply_is_compared_without_case() {
    let only = Fake::start(Mode::AnswerUpperCase(1));
    let upstreams = upstreams(vec![only.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "example.test").await;
    assert_eq!(marker(answer), 1);
    assert!(elapsed < millis(1000), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_question_has_its_own_socket_and_a_random_id() {
    let only = Fake::start(Mode::Answer(1));
    let upstreams = upstreams(vec![only.address()]);
    let question = query("example.test");
    let answers = tokio::join!(
        upstreams.ask(&question),
        upstreams.ask(&question),
        upstreams.ask(&question),
        upstreams.ask(&question),
    );
    assert!(answers.0.is_some() && answers.1.is_some());
    assert!(answers.2.is_some() && answers.3.is_some());
    let seen = only.questions();
    let ports: HashSet<u16> = seen.iter().map(|seen| seen.source_port).collect();
    let ids: HashSet<u16> = seen.iter().map(|seen| seen.id).collect();
    assert_eq!(ports.len(), 4);
    assert!(ids.len() > 1, "{ids:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_udp_reply_is_asked_again_over_tcp() {
    let only = Fake::start_with_tcp(Mode::Truncated, 7);
    let upstreams = upstreams(vec![only.address()]);
    let answer = upstreams.ask(&query("example.test")).await;
    let answer = answer.expect("an answer");
    assert!(!answer.truncated);
    assert_eq!(answer.message.last(), Some(&7));
    let seen = only.questions();
    let transports: Vec<bool> = seen.iter().map(|seen| seen.over_tcp).collect();
    assert_eq!(transports, [false, true]);
    assert_eq!(seen[0].question, seen[1].question);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_tcp_repeat_moves_on_to_the_next_upstream() {
    let first = Fake::start(Mode::Truncated);
    let second = Fake::start(Mode::Answer(2));
    let upstreams = upstreams(vec![first.address(), second.address()]);
    let (answer, elapsed) = timed_ask(&upstreams, "example.test").await;
    assert_eq!(marker(answer), 2);
    assert!(elapsed < millis(1000), "{elapsed:?}");
}
