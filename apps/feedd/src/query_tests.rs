use crate::query::{Candidate, Condition, Field, Query, QueryError, Term};
use crate::query::{collapse, fold, parse, parse_utc_offset, site_condition};
use ui::Lang;

const DEC_1: i64 = 1_796_083_200;
const DEC_2: i64 = 1_796_169_600;
const HOUR: i64 = 3_600;

fn term(condition: Condition) -> Term {
    Term {
        excluded: false,
        condition,
    }
}

fn not(term: Term) -> Term {
    Term {
        excluded: true,
        ..term
    }
}

fn text_in(field: Option<Field>, value: &str) -> Term {
    term(Condition::Text {
        field,
        value: value.to_owned(),
    })
}

fn word(value: &str) -> Term {
    text_in(None, value)
}

fn title(value: &str) -> Term {
    text_in(Some(Field::Title), value)
}

fn site(value: &str) -> Term {
    text_in(Some(Field::Site), value)
}

fn content(value: &str) -> Term {
    text_in(Some(Field::Content), value)
}

fn published(from: Option<i64>, until: Option<i64>) -> Term {
    term(Condition::Published { from, until })
}

fn is_read(value: bool) -> Term {
    term(Condition::IsRead(value))
}

fn parsed(raw: &str) -> Query {
    parse(raw, 0).unwrap_or_else(|error| panic!("{raw:?}: {error:?}"))
}

fn assert_parses(cases: Vec<(&str, Vec<Vec<Term>>)>) {
    for (raw, groups) in cases {
        assert_eq!(parse(raw, 0), Ok(Query { groups }), "{raw:?}");
    }
}

#[test]
fn words_split_at_whitespace_and_must_all_match() {
    assert_parses(vec![
        ("grafana", vec![vec![word("grafana")]]),
        (
            "  grafana \t beta\n",
            vec![vec![word("grafana")], vec![word("beta")]],
        ),
        (
            "grafana\u{3000}beta",
            vec![vec![word("grafana")], vec![word("beta")]],
        ),
        ("a AND b", vec![vec![word("a")], vec![word("b")]]),
    ]);
}

#[test]
fn or_joins_its_two_neighbours_before_and_does() {
    assert_parses(vec![
        ("a OR b", vec![vec![word("a"), word("b")]]),
        (
            "a OR b c",
            vec![vec![word("a"), word("b")], vec![word("c")]],
        ),
        (
            "a b OR c",
            vec![vec![word("a")], vec![word("b"), word("c")]],
        ),
        ("a OR b OR c", vec![vec![word("a"), word("b"), word("c")]]),
        (
            "a AND b OR c",
            vec![vec![word("a")], vec![word("b"), word("c")]],
        ),
        (
            "a OR b AND c OR d",
            vec![vec![word("a"), word("b")], vec![word("c"), word("d")]],
        ),
    ]);
}

#[test]
fn operators_are_only_the_bare_capital_words() {
    assert_parses(vec![
        (
            "a or b",
            vec![vec![word("a")], vec![word("or")], vec![word("b")]],
        ),
        (
            "a and b",
            vec![vec![word("a")], vec![word("and")], vec![word("b")]],
        ),
        (
            "a not b",
            vec![vec![word("a")], vec![word("not")], vec![word("b")]],
        ),
        ("\"OR\"", vec![vec![word("or")]]),
        ("\"AND\"", vec![vec![word("and")]]),
        ("\"NOT\"", vec![vec![word("not")]]),
        ("title:OR", vec![vec![title("or")]]),
        ("title:NOT", vec![vec![title("not")]]),
        ("ORDER", vec![vec![word("order")]]),
    ]);
}

#[test]
fn a_known_prefix_names_the_field_in_any_ascii_case() {
    assert_parses(vec![
        ("title:beta", vec![vec![title("beta")]]),
        ("site:beta", vec![vec![site("beta")]]),
        ("content:beta", vec![vec![content("beta")]]),
        ("TiTlE:beta", vec![vec![title("beta")]]),
        ("SITE:beta", vec![vec![site("beta")]]),
        ("Content:beta", vec![vec![content("beta")]]),
        (
            "Date:2026-12-01",
            vec![vec![published(Some(DEC_1), Some(DEC_2))]],
        ),
        ("IS:Unread", vec![vec![is_read(false)]]),
        ("is:read", vec![vec![is_read(true)]]),
    ]);
}

#[test]
fn an_unknown_prefix_is_plain_text() {
    assert_parses(vec![
        ("re:zero", vec![vec![word("re:zero")]]),
        ("https://x", vec![vec![word("https://x")]]),
        ("titles:beta", vec![vec![word("titles:beta")]]),
        ("title：beta", vec![vec![word("title：beta")]]),
        ("foo:\"bar\"", vec![vec![word("foo:\"bar\"")]]),
    ]);
}

#[test]
fn quotes_keep_a_value_together_only_where_it_starts() {
    assert_parses(vec![
        ("\"apple developer\"", vec![vec![word("apple developer")]]),
        (
            "site:\"Apple Developer\"",
            vec![vec![site("apple developer")]],
        ),
        ("\"a b\" c", vec![vec![word("a b")], vec![word("c")]]),
        ("5\"", vec![vec![word("5\"")]]),
        ("a\"b", vec![vec![word("a\"b")]]),
        ("5\" 6\"", vec![vec![word("5\"")], vec![word("6\"")]]),
        ("title:5\"", vec![vec![title("5\"")]]),
        ("“a b”", vec![vec![word("“a")], vec![word("b”")]]),
    ]);
}

#[test]
fn values_are_collapsed_trimmed_and_ascii_lowercased() {
    assert_parses(vec![
        ("GraFana", vec![vec![word("grafana")]]),
        ("\"  Apple \t\u{a0} DEV  \"", vec![vec![word("apple dev")]]),
        ("\" go \"", vec![vec![word("go")]]),
        ("title:\"A   B\"", vec![vec![title("a b")]]),
        ("ÉCOLE", vec![vec![word("École")]]),
        ("標題", vec![vec![word("標題")]]),
    ]);
}

#[test]
fn a_leading_dash_or_not_excludes_one_term_of_any_field() {
    assert_parses(vec![
        ("-beta", vec![vec![not(word("beta"))]]),
        ("NOT beta", vec![vec![not(word("beta"))]]),
        ("-title:beta", vec![vec![not(title("beta"))]]),
        ("NOT title:beta", vec![vec![not(title("beta"))]]),
        ("-SITE:beta", vec![vec![not(site("beta"))]]),
        ("NOT site:beta", vec![vec![not(site("beta"))]]),
        ("-content:beta", vec![vec![not(content("beta"))]]),
        ("NOT content:beta", vec![vec![not(content("beta"))]]),
        (
            "-date:2026-12-01",
            vec![vec![not(published(Some(DEC_1), Some(DEC_2)))]],
        ),
        (
            "NOT date:<2026-12-01",
            vec![vec![not(published(None, Some(DEC_1)))]],
        ),
        ("-\"a b\"", vec![vec![not(word("a b"))]]),
        ("NOT \"a b\"", vec![vec![not(word("a b"))]]),
        ("-title:\"a b\"", vec![vec![not(title("a b"))]]),
        ("a -b", vec![vec![word("a")], vec![not(word("b"))]]),
        ("a AND NOT b", vec![vec![word("a")], vec![not(word("b"))]]),
        ("a AND -b", vec![vec![word("a")], vec![not(word("b"))]]),
        ("-a -b", vec![vec![not(word("a"))], vec![not(word("b"))]]),
        (
            "-a b OR c",
            vec![vec![not(word("a"))], vec![word("b"), word("c")]],
        ),
        (
            "a OR b NOT c",
            vec![vec![word("a"), word("b")], vec![not(word("c"))]],
        ),
    ]);
}

#[test]
fn not_before_a_dashed_term_excludes_it_once() {
    assert_parses(vec![
        ("NOT -beta", vec![vec![word("beta")]]),
        ("NOT -site:grafana", vec![vec![site("grafana")]]),
    ]);
}

#[test]
fn excluding_a_state_turns_it_into_the_other_state() {
    assert_parses(vec![
        ("-is:read", vec![vec![is_read(false)]]),
        ("-is:unread", vec![vec![is_read(true)]]),
        ("NOT is:read", vec![vec![is_read(false)]]),
        ("NOT is:unread", vec![vec![is_read(true)]]),
        ("NOT -is:read", vec![vec![is_read(true)]]),
    ]);
}

#[test]
fn a_dash_inside_a_word_or_inside_quotes_is_text() {
    assert_parses(vec![
        ("v1-beta", vec![vec![word("v1-beta")]]),
        ("beta-", vec![vec![word("beta-")]]),
        ("\"-beta\"", vec![vec![word("-beta")]]),
        ("title:-beta", vec![vec![title("-beta")]]),
        ("title:\"-beta\"", vec![vec![title("-beta")]]),
        ("—site:x", vec![vec![word("—site:x")]]),
    ]);
}

#[test]
fn quoted_text_that_looks_mistyped_can_be_excluded() {
    assert_parses(vec![
        ("-\"re:zero\"", vec![vec![not(word("re:zero"))]]),
        ("-\"-x\"", vec![vec![not(word("-x"))]]),
        ("-\"OR\"", vec![vec![not(word("or"))]]),
        ("NOT \"NOT\"", vec![vec![not(word("not"))]]),
        ("NOT \"-sites:x\"", vec![vec![not(word("-sites:x"))]]),
        ("-title:\"a:b\"", vec![vec![not(title("a:b"))]]),
    ]);
}

#[test]
fn a_mistyped_exclusion_is_an_error() {
    for raw in [
        "-sites:x",
        "-site：grafana",
        "--site:grafana",
        "site:grafana --title:beta",
        "-https://x",
        "-re:zero",
        "--x",
        "NOT sites:x",
        "NOT re:zero",
        "NOT site：grafana",
        "-OR",
        "-AND",
        "-NOT x",
    ] {
        let result = parse(raw, 0);
        assert!(
            matches!(result, Err(QueryError::UnknownExclusion(_))),
            "{raw:?}: {result:?}"
        );
    }
}

#[test]
fn an_excluded_term_next_to_or_is_an_error() {
    for raw in [
        "-a OR -b",
        "a OR -b",
        "-a OR b",
        "NOT site:a OR site:b",
        "site:a OR NOT site:b",
        "-site:a OR -site:b",
        "-is:read OR a",
        "a OR -is:unread",
        "NOT is:read OR is:unread",
        "a b OR -c",
        "a OR b OR -c",
    ] {
        assert_eq!(parse(raw, 0), Err(QueryError::ExcludedInOr), "{raw:?}");
    }
}

#[test]
fn and_or_need_a_condition_on_both_sides() {
    for (raw, operator) in [
        ("OR", "OR"),
        ("AND", "AND"),
        ("OR a", "OR"),
        ("a OR", "OR"),
        ("AND a", "AND"),
        ("a AND", "AND"),
    ] {
        assert_eq!(
            parse(raw, 0),
            Err(QueryError::LoneOperator(operator.to_owned())),
            "{raw:?}"
        );
    }
    for raw in ["a OR OR b", "a AND AND b", "a AND OR b", "a OR AND b"] {
        let result = parse(raw, 0);
        assert!(
            matches!(result, Err(QueryError::LoneOperator(_))),
            "{raw:?}: {result:?}"
        );
    }
}

#[test]
fn not_needs_a_condition_after_it() {
    for raw in [
        "NOT",
        "a NOT",
        "NOT NOT a",
        "NOT OR a",
        "NOT AND",
        "a NOT AND b",
        "a NOT OR b",
    ] {
        assert_eq!(parse(raw, 0), Err(QueryError::LoneNot), "{raw:?}");
    }
}

#[test]
fn a_dash_alone_is_an_error() {
    for raw in ["-", "- x", "a -", "a - b"] {
        assert_eq!(parse(raw, 0), Err(QueryError::LoneMinus), "{raw:?}");
    }
}

#[test]
fn a_field_needs_its_value_right_after_the_colon() {
    for raw in [
        "title:",
        "title: x",
        "site: x",
        "content:",
        "date: 2026-12-01",
        "is: read",
        "-title:",
        "a title: b",
    ] {
        let result = parse(raw, 0);
        assert!(
            matches!(result, Err(QueryError::SpaceAfterField(_))),
            "{raw:?}: {result:?}"
        );
    }
}

#[test]
fn a_value_that_is_empty_after_collapsing_is_an_error() {
    for raw in [
        "\"\"",
        "\" \"",
        "\"\u{3000}\u{a0}\"",
        "title:\"\"",
        "title:\"  \"",
        "site:\"\"",
        "content:\" \"",
        "-\"\"",
        "-title:\"  \"",
        "NOT \"\"",
        "a \"\"",
    ] {
        assert_eq!(parse(raw, 0), Err(QueryError::EmptyQuotes), "{raw:?}");
    }
}

#[test]
fn only_a_space_or_the_end_may_follow_a_closing_quote() {
    for raw in [
        "\"a\"b",
        "title:\"v1\"-beta",
        "\"a\"OR\"b\"",
        "\"a\"\"b\"",
        "-\"a\"b",
    ] {
        assert_eq!(parse(raw, 0), Err(QueryError::TextAfterQuote), "{raw:?}");
    }
}

#[test]
fn a_quote_that_is_never_closed_is_an_error() {
    for raw in ["\"", "\"a", "a \"b c", "title:\"a b", "-\"a", "NOT \"a"] {
        assert_eq!(parse(raw, 0), Err(QueryError::UnclosedQuote), "{raw:?}");
    }
}

#[test]
fn a_date_must_be_a_real_date_written_in_full() {
    for raw in [
        "date:yesterday",
        "date:2026-13-01",
        "date:2026-00-10",
        "date:2026-12-00",
        "date:2026-12-32",
        "date:2026-04-31",
        "date:2026-02-29",
        "date:1900-02-29",
        "date:2026-2-1",
        "date:26-12-01",
        "date:2026-12-1",
        "date:2026-12-011",
        "date:2026/12/01",
        "date:2026-12",
        "date:2026-12-01x",
        "date:<",
        "date:=2026-12-01",
        "date:<=>2026-12-01",
        "-date:2026-13-01",
    ] {
        let result = parse(raw, 0);
        assert!(
            matches!(result, Err(QueryError::BadDate(_))),
            "{raw:?}: {result:?}"
        );
    }
}

#[test]
fn a_state_is_read_or_unread() {
    for raw in ["is:starred", "is:unreadx", "is:r", "-is:new"] {
        let result = parse(raw, 0);
        assert!(
            matches!(result, Err(QueryError::BadState(_))),
            "{raw:?}: {result:?}"
        );
    }
}

#[test]
fn a_search_has_at_most_200_characters() {
    for (character, length, too_long) in [
        ("a", 200, false),
        ("a", 201, true),
        ("字", 200, false),
        ("字", 201, true),
    ] {
        let result = parse(&character.repeat(length), 0);
        assert_eq!(
            result == Err(QueryError::TooLong),
            too_long,
            "{character} x {length}: {result:?}"
        );
        assert_eq!(result.is_ok(), !too_long, "{character} x {length}");
    }
}

#[test]
fn date_bounds_follow_the_operator_and_the_offset() {
    for (offset, day, next) in [
        (0, DEC_1, DEC_2),
        (480, DEC_1 - 8 * HOUR, DEC_2 - 8 * HOUR),
        (-720, DEC_1 + 12 * HOUR, DEC_2 + 12 * HOUR),
        (840, DEC_1 - 14 * HOUR, DEC_2 - 14 * HOUR),
    ] {
        for (operator, from, until) in [
            ("<", None, Some(day)),
            ("<=", None, Some(next)),
            (">", Some(next), None),
            (">=", Some(day), None),
            ("", Some(day), Some(next)),
        ] {
            let raw = format!("date:{operator}2026-12-01");
            let expected = Query {
                groups: vec![vec![published(from, until)]],
            };
            assert_eq!(parse(&raw, offset), Ok(expected), "{raw} at {offset}");
        }
    }
}

#[test]
fn leap_days_are_real_dates() {
    for (raw, from, until) in [
        ("date:2028-02-29", 1_835_395_200, 1_835_481_600),
        ("date:2000-02-29", 951_782_400, 951_868_800),
    ] {
        let expected = Query {
            groups: vec![vec![published(Some(from), Some(until))]],
        };
        assert_eq!(parse(raw, 0), Ok(expected), "{raw}");
    }
}

#[test]
fn a_utc_offset_outside_the_range_or_unreadable_is_utc() {
    for (raw, minutes) in [
        ("", 0),
        ("abc", 0),
        ("4.5", 0),
        ("99999999999999999999", 0),
        ("0", 0),
        ("480", 480),
        ("-300", -300),
        ("-720", -720),
        ("840", 840),
        ("-721", 0),
        ("841", 0),
    ] {
        assert_eq!(parse_utc_offset(raw), minutes, "{raw:?}");
    }
}

#[test]
fn collapse_and_fold_normalise_text() {
    let raw = "  ÉCOLE \t\n Of\u{a0}\u{3000}RUST  ";
    assert_eq!(collapse(raw), "ÉCOLE Of RUST");
    assert_eq!(fold(raw), "École of rust");
    assert_eq!(collapse(" \n "), "");
}

#[test]
fn only_whitespace_is_an_empty_query_and_not_an_error() {
    for raw in ["", "   ", "\n\t", "\u{3000}"] {
        assert!(parsed(raw).is_empty(), "{raw:?}");
    }
    for raw in ["a", "-a", "is:read", "date:2026-12-01"] {
        assert!(!parsed(raw).is_empty(), "{raw:?}");
    }
}

fn candidate(published_at: i64, read: bool) -> Candidate<'static> {
    Candidate {
        title: "rust 1.0 released",
        site: "official blog",
        text: "we ship cargo today",
        published_at,
        is_read: read,
    }
}

#[test]
fn text_is_looked_for_in_the_fields_the_term_names() {
    for (raw, expected) in [
        ("rust", true),
        ("RUST", true),
        ("released", true),
        ("blog", true),
        ("cargo", true),
        ("python", false),
        ("title:rust", true),
        ("title:blog", false),
        ("title:cargo", false),
        ("site:blog", true),
        ("site:rust", false),
        ("site:cargo", false),
        ("content:cargo", true),
        ("content:rust", false),
        ("content:blog", false),
        ("\"ship cargo\"", true),
        ("\"released official\"", false),
        ("\"blog we\"", false),
        ("rust cargo", true),
        ("rust python", false),
        ("python OR cargo", true),
        ("python OR perl", false),
        ("-python", true),
        ("-cargo", false),
        ("-title:cargo", true),
        ("-title:rust", false),
        ("-site:blog", false),
        ("-content:rust", true),
        ("rust -cargo", false),
        ("-python -perl", true),
        ("-python -cargo", false),
    ] {
        assert_eq!(
            parsed(raw).matches(&candidate(DEC_1, false)),
            expected,
            "{raw}"
        );
    }
}

#[test]
fn a_date_matches_from_its_start_until_just_before_its_end() {
    for (published_at, inside) in [
        (DEC_1 - 1, false),
        (DEC_1, true),
        (DEC_2 - 1, true),
        (DEC_2, false),
    ] {
        let article = candidate(published_at, false);
        assert_eq!(
            parsed("date:2026-12-01").matches(&article),
            inside,
            "{published_at}"
        );
        assert_eq!(
            parsed("-date:2026-12-01").matches(&article),
            !inside,
            "{published_at}"
        );
    }
}

#[test]
fn a_state_matches_the_read_state() {
    for (raw, read, expected) in [
        ("is:read", true, true),
        ("is:read", false, false),
        ("is:unread", true, false),
        ("is:unread", false, true),
        ("-is:read", false, true),
        ("-is:read", true, false),
        ("is:read OR is:unread", true, true),
        ("is:read OR is:unread", false, true),
        ("is:read is:unread", true, false),
    ] {
        assert_eq!(
            parsed(raw).matches(&candidate(DEC_1, read)),
            expected,
            "{raw} on read={read}"
        );
    }
}

#[test]
fn the_article_text_is_needed_only_by_conditions_that_look_at_it() {
    for (raw, needed) in [
        ("x", true),
        ("-x", true),
        ("content:x", true),
        ("-content:x", true),
        ("title:a -content:b", true),
        ("title:a OR content:b", true),
        ("title:x", false),
        ("site:x is:read date:2026-12-01", false),
        ("-title:x", false),
    ] {
        assert_eq!(parsed(raw).needs_text(), needed, "{raw}");
    }
}

#[test]
fn a_query_is_limited_to_one_state_when_a_group_allows_no_other() {
    for (raw, only_read, only_unread) in [
        ("is:read", true, false),
        ("is:unread", false, true),
        ("x is:read", true, false),
        ("is:read OR is:read", true, false),
        ("is:read OR is:unread", false, false),
        ("is:read OR x", false, false),
        ("is:unread OR x", false, false),
        ("x", false, false),
        ("-is:read", false, true),
        ("NOT -is:read", true, false),
    ] {
        let query = parsed(raw);
        assert_eq!(query.only_read(), only_read, "{raw}");
        assert_eq!(query.only_unread(), only_unread, "{raw}");
    }
}

#[test]
fn highlighted_terms_are_the_included_ones_of_that_field_or_of_no_field() {
    let query = parsed(
        "Rust title:beta OR site:blog content:cargo -x -title:y -site:z -content:w date:2026-12-01 is:read",
    );
    for (field, expected) in [
        (Field::Title, ["beta", "rust"]),
        (Field::Site, ["blog", "rust"]),
        (Field::Content, ["cargo", "rust"]),
    ] {
        let mut terms = query.marked_terms(field);
        terms.sort();
        assert_eq!(terms, expected, "{field:?}");
    }
    let excluded_only = parsed("-a -title:b");
    assert!(excluded_only.marked_terms(Field::Title).is_empty());
}

#[test]
fn the_site_condition_quotes_the_collapsed_name() {
    for (name, expected) in [
        ("Grafana", "site:\"Grafana\""),
        ("  Apple \n  Developer ", "site:\"Apple Developer\""),
        ("re:zero OR -x", "site:\"re:zero OR -x\""),
    ] {
        assert_eq!(site_condition(name).as_deref(), Some(expected), "{name:?}");
    }
}

#[test]
fn the_site_condition_finds_its_own_site() {
    for (name, searched) in [
        ("Grafana Labs", "grafana labs"),
        ("Say \"hello wonderful world\" now", "hello wonderful world"),
        ("The 5\" Screen Review", "screen review"),
        ("\"Quoted\"", "quoted"),
        ("“Curly” Blog", "“curly” blog"),
        ("-dash", "-dash"),
        ("OR", "or"),
    ] {
        let condition = site_condition(name).unwrap_or_else(|| panic!("{name:?}"));
        let query = parsed(&condition);
        assert_eq!(query.groups, vec![vec![site(searched)]], "{name:?}");
        let folded = fold(name);
        let article = Candidate {
            title: "",
            site: &folded,
            text: "",
            published_at: 0,
            is_read: false,
        };
        assert!(query.matches(&article), "{name:?}");
    }
}

#[test]
fn a_long_site_name_is_cut_to_190_characters() {
    for character in ["a", "字"] {
        let condition = site_condition(&character.repeat(300)).unwrap();
        assert_eq!(
            condition,
            format!("site:\"{}\"", character.repeat(190)),
            "{character}"
        );
        assert!(parse(&condition, 0).is_ok(), "{character}");
    }
}

#[test]
fn a_name_with_nothing_left_has_no_site_condition() {
    for name in ["", "   ", "\"", "\"\"\"", "\" \""] {
        assert_eq!(site_condition(name), None, "{name:?}");
    }
}

#[test]
fn every_error_has_its_message_in_both_languages() {
    let too_long = "a".repeat(201);
    for (raw, zh, en) in [
        (
            too_long.as_str(),
            "搜尋條件最多 200 個字。",
            "A search can have at most 200 characters.",
        ),
        (
            "a OR",
            "「OR」前後都要有條件。",
            "\"OR\" needs a condition on both sides.",
        ),
        (
            "AND a",
            "「AND」前後都要有條件。",
            "\"AND\" needs a condition on both sides.",
        ),
        (
            "title: x",
            "「title:」後面要直接接內容，不要空格。",
            "Put the text right after \"title:\", without a space.",
        ),
        (
            "\"\"",
            "引號裡要有內容。",
            "Put some text inside the quotes.",
        ),
        (
            "NOT",
            "「NOT」後面要有條件。",
            "\"NOT\" needs a condition after it.",
        ),
        (
            "-",
            "「-」後面要直接接條件，不要空格。",
            "Put the condition right after \"-\", without a space.",
        ),
        (
            "-a OR b",
            "「OR」的兩邊不能排除。要排除多個，請用空格分開：-site:a -site:b。",
            "Neither side of \"OR\" can be excluded. Leave out several with spaces: -site:a -site:b.",
        ),
        (
            "-sites:x",
            "看不懂「-sites:x」。可用的欄位是 title、site、content、date、is；要排除這段文字，請加引號。",
            "Cannot read \"-sites:x\". The fields are title, site, content, date and is; to leave out this text, put it in quotes.",
        ),
        (
            "\"a\"b",
            "引號後面要空格。",
            "Put a space after the closing quote.",
        ),
        ("\"a", "引號要成對。", "A quote is not closed."),
        (
            "date:2026-13-01",
            "看不懂「date:2026-13-01」。日期請寫成 date:<2026-12-01。",
            "Cannot read \"date:2026-13-01\". Write dates like date:<2026-12-01.",
        ),
        (
            "is:starred",
            "看不懂「is:starred」。請寫成 is:unread 或 is:read。",
            "Cannot read \"is:starred\". Write is:unread or is:read.",
        ),
    ] {
        let error = parse(raw, 0).expect_err(raw);
        assert_eq!(error.message(Lang::ZhHant), zh, "{raw}");
        assert_eq!(error.message(Lang::En), en, "{raw}");
    }
}

#[test]
fn text_conditions_can_be_a_rule_also_when_excluded_or_joined_by_or() {
    for raw in [
        "beta",
        "title:beta",
        "site:grafana content:alerts",
        "-site:grafana",
        "-beta -title:nightly",
        "NOT beta",
        "beta OR nightly",
        "title:\"is is:read\"",
        "\"date:2026-12-01\"",
    ] {
        assert!(parsed(raw).is_rule(), "{raw:?}");
    }
}

#[test]
fn an_empty_query_or_one_with_a_date_or_state_cannot_be_a_rule() {
    for raw in [
        "",
        "   ",
        "date:2026-12-01",
        "-date:<2026-12-01",
        "NOT date:>2026-12-01",
        "is:read",
        "is:unread",
        "-is:read",
        "beta is:unread",
        "beta OR is:read",
        "beta OR date:2026-12-01",
    ] {
        assert!(!parsed(raw).is_rule(), "{raw:?}");
    }
}

#[test]
fn a_rename_matters_to_a_term_that_only_one_of_the_names_contains() {
    for raw in [
        "site:alpha",
        "site:BETA",
        "alpha",
        "-site:alpha",
        "-beta",
        "title:x site:alpha",
        "content:x OR site:beta",
    ] {
        let query = parsed(raw);
        assert!(query.depends_on_site("alpha news", "beta news"), "{raw:?}");
        assert!(query.depends_on_site("beta news", "alpha news"), "{raw:?}");
    }
}

#[test]
fn a_rename_does_not_matter_to_terms_that_answer_the_same_for_both_names() {
    for raw in [
        "site:news",
        "-news",
        "site:gamma",
        "gamma",
        "title:alpha",
        "content:beta",
        "-title:alpha content:beta",
    ] {
        let query = parsed(raw);
        assert!(!query.depends_on_site("alpha news", "beta news"), "{raw:?}");
    }
}
