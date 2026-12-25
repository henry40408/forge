use super::message_tests::*;
use super::wire::*;

fn reply_bytes(packet: &[u8]) -> Vec<u8> {
    match parse_query(packet) {
        Parsed::Reply(reply) => reply,
        Parsed::Query(_) => panic!("parsed as a query"),
        Parsed::Ignore => panic!("ignored"),
    }
}

fn assert_error_reply(packet: &[u8], rcode: u8) {
    let reply = reply_bytes(packet);
    assert_eq!(reply[..2], ID.to_be_bytes());
    assert_ne!(reply[2] & 0x80, 0, "not a response");
    assert_eq!(reply[3] & 0x0f, rcode);
}

fn query_with_name(name: &[u8]) -> Vec<u8> {
    let mut message = query_message("a.example", A);
    let mut question = name.to_vec();
    question.extend_from_slice(&[0, 1, 0, 1]);
    message.questions = vec![question];
    message.bytes()
}

fn positive(query: &Query, ttl: u32) -> Answer {
    let mut message = response_to(query);
    message.answers.push(a_record(ttl));
    answer(query, &message)
}

#[test]
fn a_packet_shorter_than_a_header_is_dropped() {
    let packet = query_message("a.example", A).bytes();
    for length in 0..12 {
        assert!(matches!(parse_query(&packet[..length]), Parsed::Ignore));
    }
}

#[test]
fn a_response_is_dropped() {
    let mut message = query_message("a.example", A);
    message.flags = RESPONSE;
    assert!(matches!(parse_query(&message.bytes()), Parsed::Ignore));
}

#[test]
fn a_query_without_a_question_gets_formerr() {
    let mut message = query_message("a.example", A);
    message.questions.clear();
    assert_error_reply(&message.bytes(), FORMERR);
}

#[test]
fn a_query_with_two_questions_gets_formerr() {
    let mut message = query_message("a.example", A);
    message.questions.push(question("b.example", A, IN));
    assert_error_reply(&message.bytes(), FORMERR);
}

#[test]
fn an_opcode_other_than_query_gets_notimp() {
    for opcode in [1u16, 2, 4, 5, 15] {
        let mut message = query_message("a.example", A);
        message.flags |= opcode << 11;
        assert_error_reply(&message.bytes(), NOTIMP);
    }
}

#[test]
fn a_compression_pointer_in_a_query_name_gets_formerr() {
    assert_error_reply(&query_with_name(&[0xc0, 0x0c]), FORMERR);
    assert_error_reply(&query_with_name(&[0xc0, 0x00]), FORMERR);
    assert_error_reply(&query_with_name(&[1, b'a', 0xc0, 0x0c]), FORMERR);
}

#[test]
fn a_query_label_longer_than_63_bytes_gets_formerr() {
    assert_error_reply(&query_with_name(&wire_name(&"a".repeat(64))), FORMERR);
}

#[test]
fn a_query_name_longer_than_255_bytes_gets_formerr() {
    let label = "a".repeat(63);
    let longest = format!("{label}.{label}.{label}.{}", "a".repeat(61));
    let too_long = format!("{longest}a");
    assert!(matches!(
        parse_query(&query_with_name(&wire_name(&longest))),
        Parsed::Query(_)
    ));
    assert_error_reply(&query_with_name(&wire_name(&too_long)), FORMERR);
}

#[test]
fn an_opt_longer_than_the_packet_gets_formerr() {
    let mut message = query_message("a.example", A);
    let mut record = opt_record(1232, 0, &[0; 4]);
    record.truncate(record.len() - 1);
    message.additional.push(record);
    assert_error_reply(&message.bytes(), FORMERR);
}

#[test]
fn a_second_opt_gets_formerr() {
    let message = with_opt(
        with_opt(query_message("a.example", A), 1232, false),
        512,
        false,
    );
    assert_error_reply(&message.bytes(), FORMERR);
}

#[test]
fn an_opt_that_is_not_at_the_root_gets_formerr() {
    let mut message = query_message("a.example", A);
    message
        .additional
        .push(raw_record(&wire_name("x"), OPT, 1232, 0, &[]));
    assert_error_reply(&message.bytes(), FORMERR);
}

#[test]
fn an_edns_version_above_zero_gets_badvers() {
    let mut message = query_message("a.example", A);
    message.additional.push(opt_record(1232, 1 << 16, &[]));
    let reply = decode(&reply_bytes(&message.bytes()));
    let opts = reply.opts();
    assert_eq!(opts.len(), 1);
    assert_eq!(reply.rcode(), 0);
    assert_eq!(opts[0].ttl >> 24, 1, "extended rcode");
    assert_eq!((opts[0].ttl >> 16) & 0xff, 0, "version");
}

#[test]
fn a_query_keeps_the_original_question_and_a_lowercase_name() {
    let mut message = query_message("WWW.Example.com", AAAA);
    message.flags = RD | CD;
    let query = parsed(&message);
    assert_eq!(query.id, ID);
    assert_eq!(query.question, question("WWW.Example.com", AAAA, IN));
    assert_eq!(query.name.as_wire(), wire_name("www.example.com"));
    assert_eq!((query.qtype, query.qclass), (AAAA, IN));
    assert!(query.recursion_desired && query.checking_disabled);
    assert_eq!(query.edns, None);
}

#[test]
fn a_query_reports_the_udp_size_and_do_bit_of_its_opt() {
    let query = parsed(&with_opt(query_message("a.example", A), 1000, true));
    let expected = Edns {
        udp_size: 1000,
        dnssec_ok: true,
    };
    assert_eq!(query.edns, Some(expected));
    assert!(!query.checking_disabled);
}

#[test]
fn a_query_cut_at_any_byte_is_never_accepted() {
    let packet = with_opt(query_message("www.example.com", A), 1232, true).bytes();
    for length in 0..packet.len() {
        let result = parse_query(&packet[..length]);
        assert!(!matches!(result, Parsed::Query(_)), "length {length}");
    }
}

#[test]
fn random_bytes_as_a_query_do_not_panic() {
    let mut random = Random(0x5eed);
    let packet = with_opt(query_message("www.example.com", A), 1232, true).bytes();
    for _ in 0..20_000 {
        parse_query(&random.bytes(600));
        parse_query(&random.mutate(&packet));
    }
}

#[test]
fn the_upstream_question_is_built_from_scratch() {
    let mut message = query_message("A.Example", A);
    message.flags = 0x0040;
    message
        .additional
        .push(opt_record(4096, 0x8000, &[0, 8, 0, 4, 0, 1, 0, 0]));
    let sent = upstream_query(&parsed(&message), UPSTREAM_ID);
    let expected = Message {
        id: UPSTREAM_ID,
        flags: RD | AD,
        questions: vec![question("A.Example", A, IN)],
        additional: vec![opt(1232, true)],
        ..Message::default()
    };
    assert_eq!(sent, expected.bytes());
}

#[test]
fn the_upstream_question_carries_the_cd_bit_and_a_clear_do_bit() {
    let mut message = query_message("a.example", A);
    message.flags = RD | CD;
    let sent = decode(&upstream_query(&parsed(&message), UPSTREAM_ID));
    assert_eq!(sent.flags, RD | CD | AD);
    assert_eq!(sent.opts().len(), 1);
    assert_eq!(sent.opts()[0].ttl, 0);
}

fn replied_authentic_data(client: Message) -> bool {
    let query = parsed(&client);
    let mut upstream = response_to(&query);
    upstream.flags |= AD;
    upstream.answers.push(a_record(60));
    let reply = reply(&query, &answer(&query, &upstream), 0);
    decode(&reply).flags & AD != 0
}

#[test]
fn a_client_that_sets_neither_ad_nor_do_gets_no_ad() {
    let plain = query_message("a.example", A);
    assert!(!replied_authentic_data(plain.clone()));
    assert!(!replied_authentic_data(with_opt(plain, 1232, false)));
}

#[test]
fn a_client_that_sets_ad_or_do_keeps_the_ad_of_the_upstream() {
    let plain = query_message("a.example", A);
    let mut with_ad = plain.clone();
    with_ad.flags |= AD;
    assert!(replied_authentic_data(with_ad));
    assert!(replied_authentic_data(with_opt(plain, 1232, true)));
}

#[test]
fn the_upstream_question_always_asks_for_ad() {
    let sent = decode(&upstream_query(&a_query("a.example"), UPSTREAM_ID));
    assert_eq!(sent.flags & AD, AD);
}

#[test]
fn the_probe_asks_ns_for_the_root_with_recursion() {
    let probe = probe_query(7);
    assert_eq!(probe.id, 7);
    assert!(probe.recursion_desired);
    assert_eq!((probe.qtype, probe.qclass), (NS, IN));
    assert_eq!(probe.name.as_wire(), [0]);
    assert_eq!(probe.question, question("", NS, IN));
}

#[test]
fn an_upstream_reply_with_another_id_is_refused() {
    let query = a_query("a.example");
    let message = response_to(&query).bytes();
    assert!(accept(message, &query, UPSTREAM_ID.wrapping_add(1)).is_none());
}

#[test]
fn an_upstream_reply_without_qr_is_refused() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.flags = RD;
    assert!(accept(message.bytes(), &query, UPSTREAM_ID).is_none());
}

#[test]
fn an_upstream_reply_with_another_question_is_refused() {
    let query = a_query("a.example");
    let others = [
        vec![question("b.example", A, IN)],
        vec![question("a.example", AAAA, IN)],
        vec![question("a.example", A, 3)],
        vec![],
        vec![query.question.clone(), query.question.clone()],
    ];
    for questions in others {
        let mut message = response_to(&query);
        message.questions = questions;
        assert!(accept(message.bytes(), &query, UPSTREAM_ID).is_none());
    }
}

#[test]
fn an_upstream_question_name_is_compared_without_case() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.questions = vec![question("A.EXAMPLE", A, IN)];
    assert!(accept(message.bytes(), &query, UPSTREAM_ID).is_some());
}

#[test]
fn an_upstream_reply_cut_at_any_byte_is_refused() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.authority.push(soa_record(60, 60));
    message.additional.push(opt(1232, false));
    let bytes = message.bytes();
    for length in 0..bytes.len() {
        let cut = bytes[..length].to_vec();
        assert!(
            accept(cut, &query, UPSTREAM_ID).is_none(),
            "length {length}"
        );
    }
}

#[test]
fn an_upstream_reply_that_counts_more_records_than_it_holds_is_refused() {
    let query = a_query("a.example");
    for count_at in [6, 8, 10] {
        let mut bytes = response_to(&query).bytes();
        bytes[count_at] = 0xff;
        assert!(accept(bytes, &query, UPSTREAM_ID).is_none());
    }
}

#[test]
fn pointers_in_record_names_are_skipped_and_never_followed() {
    let query = a_query("a.example");
    let own_offset = 12 + query.question.len() as u8;
    for target in [own_offset, own_offset + 16, 0xff] {
        let mut message = response_to(&query);
        let owner = [0xc0, target];
        message.answers.push(raw_record(&owner, A, IN, 60, &[1; 4]));
        message.answers.push(raw_record(&owner, A, IN, 60, &[2; 4]));
        let answer = answer(&query, &message);
        reply(&query, &answer, 0);
    }
}

#[test]
fn random_upstream_replies_do_not_panic() {
    let query = edns_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.authority.push(soa_record(60, 60));
    message.additional.push(opt(1232, false));
    let bytes = message.bytes();
    let plain = a_query("a.example");
    let mut random = Random(0xfeed);
    for _ in 0..20_000 {
        accept(random.bytes(600), &query, UPSTREAM_ID);
        if let Some(answer) = accept(random.mutate(&bytes), &query, UPSTREAM_ID) {
            assert!(reply(&query, &answer, 5).len() <= 65_535);
            assert!(reply(&plain, &answer, 5).len() <= 65_535);
        }
    }
}

#[test]
fn an_answer_reports_its_rcode_and_truncation() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.flags = RESPONSE | 0x0200 | u16::from(SERVFAIL);
    let answer = answer(&query, &message);
    assert_eq!(answer.rcode, SERVFAIL);
    assert!(answer.truncated);
}

#[test]
fn a_truncated_reply_cut_inside_a_record_is_kept_without_records() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.flags = RESPONSE | 0x0200;
    message.answers.push(a_record(60));
    let mut bytes = message.bytes();
    bytes.truncate(bytes.len() - 2);
    let answer = accept(bytes, &query, UPSTREAM_ID).expect("a truncated answer");
    assert!(answer.truncated);
    assert_eq!(answer.lifetime, None);
    let sent = decode(&reply(&query, &answer, 0));
    assert!(sent.is_truncated() && sent.answers.is_empty());
}

#[test]
fn ttl_offsets_point_at_every_ttl_except_the_opt() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.authority.push(soa_record(60, 60));
    message.additional.push(opt(1232, false));
    message.additional.push(a_record(60));
    let decoded = decode(&message.bytes());
    let expected = [
        decoded.answers[0].ttl_offset,
        decoded.authority[0].ttl_offset,
        decoded.additional[1].ttl_offset,
    ];
    let answer = answer(&query, &message);
    assert_eq!(answer.ttl_offsets, expected);
    assert!(answer.opt_offset.is_some());
}

#[test]
fn an_answer_without_opt_has_no_opt_offset() {
    let query = a_query("a.example");
    assert_eq!(positive(&query, 60).opt_offset, None);
}

#[test]
fn the_lifetime_is_the_lowest_ttl() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers = vec![record(CNAME, 300, &wire_name("b.example")), a_record(40)];
    message.additional.push(a_record(200));
    assert_eq!(answer(&query, &message).lifetime, Some(40));
}

#[test]
fn the_opt_flags_are_not_a_ttl_for_the_lifetime() {
    let query = edns_query("a.example");
    for dnssec_ok in [false, true] {
        let mut message = response_to(&query);
        message.answers.push(a_record(60_000));
        message.additional.push(opt(1232, dnssec_ok));
        assert_eq!(answer(&query, &message).lifetime, Some(60_000));
    }
}

#[test]
fn a_ttl_of_zero_is_not_stored() {
    let query = a_query("a.example");
    assert_eq!(positive(&query, 0).lifetime, None);
}

#[test]
fn the_soa_minimum_limits_the_lifetime() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(600));
    message.authority.push(soa_record(900, 60));
    assert_eq!(answer(&query, &message).lifetime, Some(60));
}

#[test]
fn nxdomain_is_stored_for_the_lower_of_soa_ttl_and_minimum() {
    let query = a_query("a.example");
    for (ttl, minimum, expected) in [(900, 60, 60), (30, 600, 30)] {
        let mut message = response_to(&query);
        message.flags = RESPONSE | u16::from(NXDOMAIN);
        message.authority.push(soa_record(ttl, minimum));
        assert_eq!(answer(&query, &message).lifetime, Some(expected));
    }
}

#[test]
fn nxdomain_without_an_soa_is_not_stored() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.flags = RESPONSE | u16::from(NXDOMAIN);
    message
        .answers
        .push(record(CNAME, 300, &wire_name("b.example")));
    assert_eq!(answer(&query, &message).lifetime, None);
}

#[test]
fn no_data_without_an_soa_is_not_stored() {
    let query = parsed(&query_message("a.example", HTTPS));
    let mut message = response_to(&query);
    assert_eq!(answer(&query, &message).lifetime, None);
    message
        .answers
        .push(record(CNAME, 300, &wire_name("b.example")));
    assert_eq!(answer(&query, &message).lifetime, None);
}

#[test]
fn a_cname_without_the_asked_type_takes_the_soa_minimum() {
    let query = parsed(&query_message("a.example", AAAA));
    let mut message = response_to(&query);
    message
        .answers
        .push(record(CNAME, 300, &wire_name("b.example")));
    message.authority.push(soa_record(900, 120));
    assert_eq!(answer(&query, &message).lifetime, Some(120));
}

#[test]
fn servfail_and_refused_are_not_stored() {
    let query = a_query("a.example");
    for rcode in [SERVFAIL, REFUSED] {
        let mut message = response_to(&query);
        message.flags = RESPONSE | u16::from(rcode);
        message.answers.push(a_record(60));
        message.authority.push(soa_record(60, 60));
        assert_eq!(answer(&query, &message).lifetime, None);
    }
}

#[test]
fn a_truncated_reply_is_not_stored() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.flags = RESPONSE | 0x0200;
    message.answers.push(a_record(60));
    assert_eq!(answer(&query, &message).lifetime, None);
}

#[test]
fn a_reply_carries_the_clients_id_and_question_bytes() {
    let asked = a_query("a.example");
    let stored = positive(&asked, 60);
    let mut message = query_message("A.ExAmPlE", A);
    message.id = 0x0909;
    let bytes = reply(&parsed(&message), &stored, 0);
    let decoded = decode(&bytes);
    assert_eq!(decoded.id, 0x0909);
    assert_eq!(decoded.question, question("A.ExAmPlE", A, IN));
    assert_eq!(decoded.answers[0].rdata, [192, 0, 2, 1]);
}

#[test]
fn reply_ttls_are_lowered_by_the_age() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(100));
    message.authority.push(soa_record(500, 500));
    message.additional.push(a_record(30));
    let decoded = decode(&reply(&query, &answer(&query, &message), 40));
    assert_eq!(decoded.answers[0].ttl, 60);
    assert_eq!(decoded.authority[0].ttl, 460);
    assert_eq!(decoded.additional[0].ttl, 0, "never below zero");
}

#[test]
fn reply_ttl_patching_leaves_the_opt_flags_alone() {
    let query = parsed(&with_opt(query_message("a.example", A), 1232, true));
    let mut message = response_to(&query);
    message.answers.push(a_record(100));
    message.additional.push(opt(4096, true));
    let decoded = decode(&reply(&query, &answer(&query, &message), 40));
    assert_eq!(decoded.opts().len(), 1);
    assert_eq!(decoded.opts()[0].ttl, 0x8000);
    assert_eq!(decoded.opts()[0].class, 4096, "the upstream's OPT is kept");
}

#[test]
fn a_reply_adds_an_opt_when_the_answer_has_none() {
    let stored = positive(&a_query("a.example"), 60);
    for dnssec_ok in [false, true] {
        let client = parsed(&with_opt(query_message("a.example", A), 4096, dnssec_ok));
        let decoded = decode(&reply(&client, &stored, 0));
        assert_eq!(decoded.opts().len(), 1);
        assert_eq!(decoded.opts()[0].class, 1232);
        assert_eq!(decoded.opts()[0].ttl, if dnssec_ok { 0x8000 } else { 0 });
    }
}

#[test]
fn a_reply_cuts_the_opt_when_the_client_sent_none() {
    let query = edns_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.additional = vec![a_record(60), opt(1232, false)];
    let decoded = decode(&reply(&a_query("a.example"), &answer(&query, &message), 0));
    assert_eq!(decoded.answers.len(), 1);
    assert_eq!(decoded.additional.len(), 1);
    assert!(decoded.opts().is_empty());
}

#[test]
fn a_reply_cuts_everything_from_an_opt_that_is_not_last() {
    let query = edns_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.additional = vec![opt(1232, false), a_record(60)];
    let decoded = decode(&reply(&a_query("a.example"), &answer(&query, &message), 0));
    assert_eq!(decoded.answers.len(), 1);
    assert!(decoded.additional.is_empty());
}

fn blocked_reply(qtype: u16) -> Decoded {
    let query = parsed(&query_message("Ads.Example", qtype));
    let decoded = decode(&blocked(&query));
    assert_eq!(decoded.id, ID);
    assert_eq!(decoded.question, question("Ads.Example", qtype, IN));
    assert!(decoded.is_response());
    assert_eq!(decoded.rcode(), u16::from(NOERROR));
    decoded
}

#[test]
fn a_blocked_a_question_gets_the_unspecified_address_for_ten_seconds() {
    let decoded = blocked_reply(A);
    assert_eq!(decoded.answers.len(), 1);
    let record = &decoded.answers[0];
    assert_eq!((record.rtype, record.class, record.ttl), (A, IN, 10));
    assert_eq!(record.rdata, [0; 4]);
}

#[test]
fn a_blocked_aaaa_question_gets_the_unspecified_address_for_ten_seconds() {
    let decoded = blocked_reply(AAAA);
    assert_eq!(decoded.answers.len(), 1);
    let record = &decoded.answers[0];
    assert_eq!((record.rtype, record.class, record.ttl), (AAAA, IN, 10));
    assert_eq!(record.rdata, [0; 16]);
}

#[test]
fn a_blocked_question_of_another_type_gets_no_records() {
    for qtype in [NS, CNAME, HTTPS, 16, 255] {
        let decoded = blocked_reply(qtype);
        assert!(decoded.answers.is_empty());
        assert!(decoded.authority.is_empty());
        assert!(decoded.additional.is_empty());
    }
}

fn assert_own_opt(decoded: &Decoded, flags: u32) {
    let opts = decoded.opts();
    assert_eq!(opts.len(), 1);
    assert_eq!((opts[0].class, opts[0].ttl), (1232, flags));
    assert!(opts[0].rdata.is_empty());
}

#[test]
fn a_blocked_reply_to_a_query_with_opt_has_one_opt() {
    let query = parsed(&with_opt(query_message("a.example", A), 4096, true));
    assert_own_opt(&decode(&blocked(&query)), 0x8000);
}

#[test]
fn a_reply_without_records_keeps_id_question_and_rcode() {
    let query = a_query("A.example");
    let decoded = decode(&without_records(&query, SERVFAIL));
    assert_eq!(decoded.id, ID);
    assert_eq!(decoded.question, query.question);
    assert!(decoded.is_response());
    assert_eq!(decoded.rcode(), u16::from(SERVFAIL));
    assert!(decoded.answers.is_empty() && decoded.additional.is_empty());
}

#[test]
fn a_reply_without_records_to_a_query_with_opt_has_one_opt() {
    let query = edns_query("a.example");
    assert_own_opt(&decode(&without_records(&query, SERVFAIL)), 0);
}

fn reply_of_length(query: &Query, length: usize) -> Vec<u8> {
    let mut message = response_to(query);
    message.id = query.id;
    if query.edns.is_some() {
        message.additional.push(opt(1232, false));
    }
    let padding = length - message.bytes().len() - record(16, 60, &[]).len();
    message.answers.push(record(16, 60, &vec![0; padding]));
    let bytes = message.bytes();
    assert_eq!(bytes.len(), length);
    bytes
}

fn assert_udp_limit(udp_size: Option<u16>, limit: usize) {
    let mut message = query_message("a.example", A);
    if let Some(udp_size) = udp_size {
        message = with_opt(message, udp_size, false);
    }
    let query = parsed(&message);
    let fits = reply_of_length(&query, limit);
    assert_eq!(fit_udp(&query, fits.clone()), fits);
    let cut = decode(&fit_udp(&query, reply_of_length(&query, limit + 1)));
    assert!(cut.is_truncated() && cut.is_response());
    assert_eq!(cut.id, ID);
    assert_eq!(cut.question, query.question);
    assert!(cut.answers.is_empty() && cut.authority.is_empty());
    assert_eq!(cut.opts().len(), usize::from(udp_size.is_some()));
    assert_eq!(cut.additional.len(), cut.opts().len());
}

#[test]
fn a_udp_reply_without_edns_is_truncated_above_512_bytes() {
    assert_udp_limit(None, 512);
}

#[test]
fn a_udp_reply_is_truncated_above_the_edns_size_of_the_client() {
    assert_udp_limit(Some(1000), 1000);
}

#[test]
fn the_edns_size_of_a_client_is_capped_at_1232() {
    assert_udp_limit(Some(4096), 1232);
}
