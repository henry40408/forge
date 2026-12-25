use super::parse::{Action, MAX_RULES, ParseError, Parsed, Reach, Rule, parse};
use crate::dns::name::Name;

fn rule(action: Action, reach: Reach, text: &str) -> Rule {
    Rule {
        name: Name::from_text(text).unwrap(),
        reach,
        action,
    }
}

fn exact(text: &str) -> Rule {
    rule(Action::Block, Reach::Exact, text)
}

fn subtree(text: &str) -> Rule {
    rule(Action::Block, Reach::Subtree, text)
}

fn allowed(text: &str) -> Rule {
    rule(Action::Allow, Reach::Subtree, text)
}

fn assert_line(line: &str, rules: &[Rule]) {
    let parsed = parse(line.as_bytes()).expect(line);
    assert_eq!(parsed.rules, rules, "{line}");
    assert_eq!(parsed.skipped, 0, "{line}");
}

fn assert_with_marker(body: &[u8], skipped: usize) {
    let mut whole = body.to_vec();
    whole.extend_from_slice(b"\nmarker.example\n");
    let expected = Parsed {
        rules: vec![exact("marker.example")],
        skipped,
    };
    assert_eq!(
        parse(&whole),
        Ok(expected),
        "{}",
        String::from_utf8_lossy(body)
    );
}

fn assert_skipped(lines: &[&str]) {
    for line in lines {
        assert_with_marker(line.as_bytes(), 1);
    }
}

#[test]
fn a_hosts_line_blocks_that_name_only() {
    for address in ["0.0.0.0", "127.0.0.1", "::", "::1"] {
        assert_line(&format!("{address} a.example"), &[exact("a.example")]);
    }
}

#[test]
fn a_hosts_line_with_several_names_gives_several_rules() {
    let expected = [exact("a.example"), exact("b.example"), exact("c.example")];
    assert_line("0.0.0.0 a.example\tb.example   c.example", &expected);
}

#[test]
fn a_hosts_name_without_a_dot_is_skipped_and_counted() {
    assert_skipped(&["127.0.0.1 localhost"]);
}

#[test]
fn a_hosts_line_with_another_address_is_skipped() {
    assert_skipped(&["192.168.1.1 a.example"]);
}

#[test]
fn a_plain_domain_blocks_that_name_only() {
    assert_line("a.example", &[exact("a.example")]);
}

#[test]
fn a_wildcard_blocks_the_name_and_everything_under_it() {
    assert_line("*.a.example", &[subtree("a.example")]);
}

#[test]
fn adblock_forms_block_the_name_and_everything_under_it() {
    for line in ["||a.example^", "||*.a.example^", "||a.example^|"] {
        assert_line(line, &[subtree("a.example")]);
    }
}

#[test]
fn an_adblock_rule_may_name_a_top_level_domain() {
    assert_line("||zip^", &[subtree("zip")]);
}

#[test]
fn two_at_signs_before_an_adblock_form_allow_with_the_same_reach() {
    for line in ["@@||a.example^", "@@||*.a.example^", "@@||a.example^|"] {
        assert_line(line, &[allowed("a.example")]);
    }
}

#[test]
fn two_at_signs_before_another_form_are_skipped() {
    assert_skipped(&["@@a.example", "@@*.a.example", "@@0.0.0.0 a.example"]);
}

#[test]
fn comments_headers_and_blank_lines_are_ignored_and_not_counted() {
    for line in [
        "# comment",
        "! Title: a list",
        "[Adblock Plus 2.0]",
        "",
        "   ",
    ] {
        assert_with_marker(line.as_bytes(), 0);
    }
}

#[test]
fn text_after_a_space_and_hash_is_ignored() {
    assert_line("a.example # tracker", &[exact("a.example")]);
    assert_line("0.0.0.0 a.example #b.example", &[exact("a.example")]);
    assert_line("||a.example^ # tracker", &[subtree("a.example")]);
}

#[test]
fn a_rule_with_a_modifier_is_skipped() {
    assert_skipped(&[
        "||a.example^$important",
        "||a.example^$third-party",
        "@@||a.example^$document",
        "a.example$dnstype=A",
    ]);
}

#[test]
fn a_regular_expression_is_skipped() {
    assert_skipped(&["/ads[0-9]+/", "/a.example/"]);
}

#[test]
fn other_lines_are_skipped_and_counted() {
    assert_skipped(&[
        "||a.example",
        "||a.example/path^",
        "a.example/path",
        "https://a.example",
        "example.com##.banner",
        "a.*.example",
        "<!DOCTYPE html>",
    ]);
}

#[test]
fn non_ascii_names_are_skipped() {
    assert_skipped(&["bücher.example", "||bücher.example^"]);
}

#[test]
fn invalid_utf8_lines_are_skipped_and_counted() {
    assert_with_marker(b"a\xff.example", 1);
}

#[test]
fn names_are_lowercased() {
    assert_line("||Ads.Example^", &[subtree("ads.example")]);
}

#[test]
fn windows_line_ends_are_accepted() {
    assert_line(
        "0.0.0.0 a.example\r\n||b.example^\r\n",
        &[exact("a.example"), subtree("b.example")],
    );
}

#[test]
fn rules_keep_the_order_of_the_file() {
    assert_line(
        "c.example\n@@||a.example^\n*.b.example",
        &[
            exact("c.example"),
            allowed("a.example"),
            subtree("b.example"),
        ],
    );
}

#[test]
fn a_list_without_a_usable_rule_fails() {
    for body in [
        "",
        "# only a comment\n",
        "<html>\n<body>Log in</body>\n</html>\n",
    ] {
        assert_eq!(parse(body.as_bytes()), Err(ParseError::NoRules), "{body}");
    }
}

fn numbered_lines(count: usize) -> Vec<u8> {
    let lines: String = (0..count)
        .map(|number| format!("n{number}.example\n"))
        .collect();
    lines.into_bytes()
}

#[test]
fn a_list_may_hold_exactly_the_limit_of_rules() {
    let parsed = parse(&numbered_lines(MAX_RULES)).unwrap();
    assert_eq!(MAX_RULES, 1_000_000);
    assert_eq!(parsed.rules.len(), MAX_RULES);
}

#[test]
fn a_list_above_the_limit_of_rules_fails() {
    let body = numbered_lines(MAX_RULES + 1);
    assert_eq!(parse(&body), Err(ParseError::TooManyRules));
}

#[test]
fn random_bytes_do_not_panic() {
    let pieces: [&[u8]; 12] = [
        b"0.0.0.0", b" ", b"a", b".", b"||", b"^", b"@@", b"*.", b"#", b"\n", b"$", b"\xff",
    ];
    let mut seed = 0x5eed_u64;
    for _ in 0..5_000 {
        let mut body = Vec::new();
        for _ in 0..40 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            match pieces.get((seed % 14) as usize) {
                Some(piece) => body.extend_from_slice(piece),
                None => body.push((seed >> 8) as u8),
            }
        }
        let _ = parse(&body);
    }
}

#[test]
fn a_plain_name_without_a_dot_is_skipped_and_counted() {
    assert_skipped(&["Unauthorized", "OK", "else", "localhost", "zip."]);
}

#[test]
fn a_top_level_domain_is_blocked_only_by_an_explicit_form() {
    assert_line("*.zip", &[subtree("zip")]);
    assert_line("||zip^", &[subtree("zip")]);
}

#[test]
fn a_login_page_and_a_bare_error_text_are_not_a_list() {
    let page = "<!DOCTYPE html>\n<html>\n<head><title>Log in</title></head>\n<body>\n\
        <script>\nif (ready) {\n}\nelse\n{\n}\n</script>\nUnauthorized\n</body>\n</html>\n";
    for body in [page, "Unauthorized", "OK\n"] {
        assert_eq!(parse(body.as_bytes()), Err(ParseError::NoRules), "{body}");
    }
}

#[test]
fn an_ip_address_is_not_a_domain() {
    assert_skipped(&["192.168.1.1", "||192.168.1.1^", "*.192.168.1.1"]);
}
