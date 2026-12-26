use crate::dns::resolve::{OPEN_QUESTIONS, Source, Step, Transport};
use crate::lists::parse::Action;
use crate::logs::{Outcome, Reason};
use crate::support_tests::{
    AAAA, FakeUpstream, Question, Resolver, TXT, UPSTREAM_TTL, blocking_rules, name, opt_record,
    read_reply, wire_name,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::runtime::Handle;

fn blocker(upstream: &FakeUpstream) -> Resolver {
    let rules = blocking_rules(
        &[
            ("own.example", Action::Block),
            ("fine.ads.example", Action::Allow),
        ],
        &[("First", "ads.example"), ("Second", "ads.example")],
    );
    Resolver::new(Handle::current(), rules, &[upstream.address])
}

fn plain(upstream: &FakeUpstream) -> Resolver {
    Resolver::new(
        Handle::current(),
        blocking_rules(&[], &[]),
        &[upstream.address],
    )
}

fn with_opt(question: &Question, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut packet = question.bytes();
    packet[11] += 1;
    packet.extend(opt_record(1232, ttl, data));
    packet
}

#[tokio::test]
async fn a_blocked_a_question_gets_the_zero_address_for_ten_seconds() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    let question = Question::a("Sub.ADS.example");
    let reply = resolver.ask(&question).await;
    assert_eq!((reply.id, reply.rcode()), (question.id, 0));
    assert_eq!(reply.question, question.bytes()[12..]);
    assert_eq!(reply.answers.len(), 1);
    assert_eq!(reply.answers[0].data, [0, 0, 0, 0]);
    assert_eq!(reply.answers[0].ttl, 10);
    assert!(upstream.queries_for("sub.ads.example").is_empty());
}

#[tokio::test]
async fn a_blocked_aaaa_question_gets_the_unspecified_address() {
    let upstream = FakeUpstream::answering(1);
    let question = Question {
        qtype: AAAA,
        ..Question::a("ads.example")
    };
    let reply = blocker(&upstream).ask(&question).await;
    assert_eq!(reply.answers.len(), 1);
    assert_eq!(reply.answers[0].data, [0; 16]);
    assert_eq!(reply.answers[0].ttl, 10);
}

#[tokio::test]
async fn a_blocked_question_of_another_type_gets_no_records() {
    let upstream = FakeUpstream::answering(1);
    let question = Question {
        qtype: TXT,
        ..Question::a("ads.example")
    };
    let reply = blocker(&upstream).ask(&question).await;
    assert_eq!(reply.rcode(), 0);
    assert!(reply.answers.is_empty());
    assert!(upstream.queries_for("ads.example").is_empty());
}

#[tokio::test]
async fn a_block_by_lists_is_logged_with_every_list_and_the_source() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    resolver.ask(&Question::a("Ads.Example")).await;
    let entries = resolver.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, name("ads.example"));
    assert_eq!(entries[0].outcome, Outcome::Blocked);
    assert_eq!(
        entries[0].source,
        Source::Unregistered("192.168.1.20".parse().unwrap())
    );
    let lists: Arc<[Arc<str>]> = vec!["First".into(), "Second".into()].into();
    assert_eq!(entries[0].reason, Some(Reason::Lists(lists)));
}

#[tokio::test]
async fn a_block_by_an_own_domain_is_logged_with_that_domain() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    resolver.ask(&Question::a("deep.own.example")).await;
    let entries = resolver.entries();
    assert_eq!(
        entries[0].reason,
        Some(Reason::OwnDomain(name("own.example")))
    );
}

#[tokio::test]
async fn an_allowed_question_goes_upstream_and_is_logged_as_answered_there() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    for domain in ["fine.ads.example", "other.example"] {
        let reply = resolver.ask(&Question::a(domain)).await;
        assert_eq!(reply.answers[0].data, [192, 0, 2, 0], "{domain}");
    }
    let entries = resolver.entries();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        let logged = (entry.outcome, entry.reason);
        assert_eq!(logged, (Outcome::Allowed, Some(Reason::Upstream)));
    }
}

#[tokio::test]
async fn a_second_question_is_answered_from_the_cache() {
    let upstream = FakeUpstream::answering(1);
    let resolver = plain(&upstream);
    resolver.ask(&Question::a("cached.example")).await;
    let second = Question {
        id: 0x9abc,
        ..Question::a("CaChEd.example")
    };
    let source = Source::Device(3);
    let step = resolver.dns.start(&second.bytes(), source, Transport::Udp);
    let Step::Done(Some(reply)) = step else {
        panic!("a cached answer needs no upstream");
    };
    let reply = read_reply(&reply);
    assert_eq!(reply.id, 0x9abc);
    assert_eq!(reply.question, second.bytes()[12..]);
    assert!((UPSTREAM_TTL - 2..=UPSTREAM_TTL).contains(&reply.answers[0].ttl));
    assert_eq!(upstream.queries_for("cached.example").len(), 1);
    let entries = resolver.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].source, source);
    assert_eq!(entries[1].outcome, Outcome::Allowed);
    assert_eq!(entries[0].reason, Some(Reason::Upstream));
    assert_eq!(entries[1].reason, Some(Reason::Cache));
}

#[tokio::test]
async fn an_answer_to_a_question_open_while_the_cache_was_emptied_is_not_kept() {
    let upstream = FakeUpstream::answering(1);
    let resolver = plain(&upstream);
    let question = Question::a("moved.example").bytes();
    let source = Source::Device(1);
    let Step::AskUpstream(pending) = resolver.dns.start(&question, source, Transport::Udp) else {
        panic!("the first question goes upstream");
    };
    resolver.dns.cache.clear();
    Arc::clone(&resolver.dns).finish(pending).await;
    let next = resolver.dns.start(&question, source, Transport::Udp);
    assert!(matches!(next, Step::AskUpstream(_)));
}

#[tokio::test]
async fn a_new_rule_applies_to_a_cached_name_at_once() {
    let upstream = FakeUpstream::answering(1);
    let resolver = plain(&upstream);
    resolver.ask(&Question::a("turns.example")).await;
    resolver
        .dns
        .set_rules(blocking_rules(&[("turns.example", Action::Block)], &[]));
    let reply = resolver.ask(&Question::a("turns.example")).await;
    assert_eq!(reply.answers[0].data, [0, 0, 0, 0]);
}

#[tokio::test]
async fn resolver_arpa_is_empty_and_never_sent_upstream() {
    let upstream = FakeUpstream::answering(1);
    let resolver = plain(&upstream);
    for domain in ["resolver.arpa", "_dns.resolver.arpa", "_DNS.Resolver.ARPA"] {
        let reply = resolver.ask(&Question::a(domain)).await;
        assert_eq!(reply.rcode(), 0, "{domain}");
        assert!(reply.answers.is_empty(), "{domain}");
    }
    assert!(upstream.queries_for("_dns.resolver.arpa").is_empty());
    let entries = resolver.entries();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|entry| entry.reason.is_none()));
}

#[tokio::test]
async fn a_class_other_than_in_is_not_blocked() {
    let upstream = FakeUpstream::answering(1);
    let question = Question {
        qclass: 3,
        ..Question::a("ads.example")
    };
    blocker(&upstream).ask(&question).await;
    assert_eq!(upstream.queries_for("ads.example").len(), 1);
}

#[tokio::test]
async fn a_short_packet_and_a_response_get_no_reply_and_no_log() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    let mut response = Question::a("ads.example").bytes();
    response[2] |= 0x80;
    for packet in [&response[..], &response[..11], &[]] {
        assert!(resolver.resolve(packet, Transport::Udp).await.is_none());
    }
    assert!(resolver.entries().is_empty());
}

#[tokio::test]
async fn malformed_questions_get_formerr_or_notimp_and_no_log() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    let valid = Question::a("ads.example").bytes();
    let mut no_question = valid.clone();
    no_question[5] = 0;
    let mut two_questions = valid.clone();
    two_questions[5] = 2;
    let mut pointer = valid[..12].to_vec();
    pointer.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1]);
    let mut status = valid.clone();
    status[2] |= 2 << 3;
    let cases = [
        (no_question, 1),
        (two_questions, 1),
        (pointer, 1),
        (status, 4),
    ];
    for (packet, rcode) in cases {
        let reply = resolver.resolve(&packet, Transport::Udp).await.unwrap();
        assert_eq!(read_reply(&reply).rcode(), rcode, "{packet:?}");
    }
    assert!(resolver.entries().is_empty());
}

#[tokio::test]
async fn an_edns_version_above_zero_gets_badvers() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    let packet = with_opt(&Question::a("ads.example"), 1 << 16, &[]);
    let reply = read_reply(&resolver.resolve(&packet, Transport::Udp).await.unwrap());
    assert_eq!(reply.rcode(), 0);
    assert_eq!(reply.opts().len(), 1);
    assert_eq!(reply.opts()[0].ttl >> 24, 1);
    assert!(reply.answers.is_empty());
}

#[tokio::test]
async fn replies_carry_one_opt_record_only_when_the_question_had_one() {
    let upstream = FakeUpstream::answering(1);
    let resolver = blocker(&upstream);
    for domain in ["ads.example", "open.example", "resolver.arpa"] {
        let with = Question {
            udp_size: Some(1232),
            ..Question::a(domain)
        };
        assert_eq!(resolver.ask(&with).await.opts().len(), 1, "{domain}");
        let without = resolver.ask(&Question::a(domain)).await;
        assert!(without.opts().is_empty(), "{domain}");
    }
}

#[tokio::test]
async fn the_upstream_question_is_built_from_scratch() {
    let upstream = FakeUpstream::answering(1);
    let resolver = plain(&upstream);
    let cookie = [0, 10, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8];
    let mut packet = with_opt(&Question::a("fresh.example"), 0x8000, &cookie);
    packet[2] = 0;
    packet[3] = 0x10;
    resolver.resolve(&packet, Transport::Udp).await.unwrap();
    let sent = upstream.queries_for("fresh.example").remove(0);
    let parsed = read_reply(&sent);
    assert_eq!(sent[2] & 0x01, 1, "recursion desired");
    assert_eq!(sent[3] & 0x10, 0x10, "checking disabled");
    assert_eq!(parsed.question[..15], wire_name("fresh.example")[..]);
    assert_eq!(parsed.opts().len(), 1);
    assert!(parsed.opts()[0].data.is_empty());
    assert_eq!(parsed.opts()[0].ttl & 0x8000, 0x8000);
}

#[tokio::test]
async fn only_udp_replies_are_cut_to_the_client_size() {
    let upstream = FakeUpstream::answering(40);
    let resolver = plain(&upstream);
    let question = Question::a("large.example");
    let udp = resolver.ask(&question).await;
    assert!(udp.truncated());
    assert!(udp.answers.is_empty());
    let stream = resolver.resolve(&question.bytes(), Transport::Stream).await;
    let stream = read_reply(&stream.unwrap());
    assert!(!stream.truncated());
    assert_eq!(stream.answers.len(), 40);
    let roomy = Question {
        udp_size: Some(1232),
        ..Question::a("large.example")
    };
    assert_eq!(resolver.ask(&roomy).await.answers.len(), 40);
}

#[tokio::test]
async fn a_question_without_an_upstream_gets_servfail_and_is_logged_as_failed() {
    let resolver = Resolver::new(Handle::current(), blocking_rules(&[], &[]), &[]);
    let reply = resolver.ask(&Question::a("lost.example")).await;
    assert_eq!(reply.rcode(), 2);
    let entries = resolver.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Failed);
    assert_eq!(entries[0].reason, Some(Reason::NoReply));
}

#[tokio::test]
async fn only_512_questions_wait_for_upstreams_at_once() {
    let upstream = FakeUpstream::silent();
    let resolver = plain(&upstream);
    let source = Source::Device(1);
    let question = Question::a("slow.example").bytes();
    assert_eq!(OPEN_QUESTIONS, 512);
    let waiting: Vec<Step> = (0..512)
        .map(|_| resolver.dns.start(&question, source, Transport::Udp))
        .collect();
    assert!(waiting.iter().all(|s| matches!(s, Step::AskUpstream(_))));
    assert!(resolver.entries().is_empty());
    let Step::Done(Some(reply)) = resolver.dns.start(&question, source, Transport::Udp) else {
        panic!("the next question must be answered at once");
    };
    assert_eq!(read_reply(&reply).rcode(), 2);
    let entries = resolver.entries();
    assert_eq!(entries[0].reason, Some(Reason::TooManyQuestions));
    assert_eq!(entries[0].outcome, Outcome::Failed);
    drop(waiting);
    let again = resolver.dns.start(&question, source, Transport::Udp);
    assert!(matches!(again, Step::AskUpstream(_)));
}

#[tokio::test]
async fn a_full_log_queue_does_not_delay_an_answer() {
    let rules = blocking_rules(&[("own.example", Action::Block)], &[]);
    let resolver = Resolver::with_capacity(Handle::current(), rules, &[], 1);
    for _ in 0..100 {
        resolver.ask(&Question::a("own.example")).await;
    }
    assert_eq!(resolver.entries().len(), 1);
}

fn sources(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_owned()];
    }
    std::fs::read_dir(path)
        .unwrap()
        .flat_map(|entry| sources(&entry.unwrap().path()))
        .collect()
}

#[test]
fn the_dns_path_never_names_the_database() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = [
        sources(&root.join("dns")),
        sources(&root.join("routes/doh.rs")),
    ]
    .concat();
    for file in files {
        let text = file.to_string_lossy().into_owned();
        if !text.ends_with(".rs") || text.ends_with("_tests.rs") {
            continue;
        }
        let code = std::fs::read_to_string(&file).unwrap();
        for word in ["rusqlite", "store::", "lock_db"] {
            assert!(!code.contains(word), "{text} names {word}");
        }
    }
}
