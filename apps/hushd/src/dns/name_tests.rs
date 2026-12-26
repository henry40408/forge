use super::message_tests::wire_name;
use super::name::{Name, NameError};

fn name(text: &str) -> Name {
    Name::from_text(text).expect("valid name")
}

fn labels_of(lengths: &[usize]) -> String {
    let labels: Vec<String> = lengths.iter().map(|length| "a".repeat(*length)).collect();
    labels.join(".")
}

#[test]
fn a_name_from_the_wire_is_lowercased() {
    let parsed = Name::from_wire(&wire_name("WwW.Example.COM")).unwrap();
    assert_eq!(parsed.as_wire(), wire_name("www.example.com"));
}

#[test]
fn the_root_is_a_name_on_the_wire() {
    assert_eq!(Name::from_wire(&[0]).unwrap().as_wire(), [0]);
}

#[test]
fn a_wire_name_cut_at_any_byte_is_refused() {
    let wire = wire_name("www.example.com");
    for length in 0..wire.len() {
        assert_eq!(Name::from_wire(&wire[..length]), None, "length {length}");
    }
}

#[test]
fn a_wire_name_with_a_compression_pointer_is_refused() {
    assert_eq!(Name::from_wire(&[0xc0, 0x00]), None);
    assert_eq!(Name::from_wire(&[1, b'a', 0xc0, 0x00, 0]), None);
}

#[test]
fn a_wire_label_longer_than_63_bytes_is_refused() {
    assert!(Name::from_wire(&wire_name(&labels_of(&[63]))).is_some());
    assert_eq!(Name::from_wire(&wire_name(&labels_of(&[64]))), None);
}

#[test]
fn a_wire_name_longer_than_255_bytes_is_refused() {
    let longest = wire_name(&labels_of(&[63, 63, 63, 61]));
    let too_long = wire_name(&labels_of(&[63, 63, 63, 62]));
    assert_eq!(longest.len(), 255);
    assert!(Name::from_wire(&longest).is_some());
    assert_eq!(Name::from_wire(&too_long), None);
}

#[test]
fn text_becomes_lowercase_wire_form_with_the_root_byte() {
    assert_eq!(name("Ads.Example").as_wire(), wire_name("ads.example"));
}

#[test]
fn a_trailing_dot_is_removed_from_text() {
    assert_eq!(name("a.example."), name("a.example"));
}

#[test]
fn a_single_label_is_a_name() {
    assert_eq!(name("zip").as_wire(), wire_name("zip"));
}

#[test]
fn underscore_hyphen_and_digits_are_allowed() {
    assert!(Name::from_text("_sip._tcp.a-1.example").is_ok());
}

#[test]
fn text_with_other_characters_is_refused() {
    for text in [
        "a b.example",
        "a/b.example",
        "*.example",
        "ä.example",
        "a\\.example",
    ] {
        assert!(Name::from_text(text).is_err(), "{text}");
    }
}

#[test]
fn text_with_an_empty_label_is_refused() {
    for text in ["", ".", "a..example", ".example", "a.example.."] {
        assert!(Name::from_text(text).is_err(), "{text}");
    }
}

#[test]
fn text_beyond_the_length_limits_is_refused() {
    assert!(Name::from_text(&labels_of(&[64])).is_err());
    assert!(Name::from_text(&labels_of(&[63, 63, 63, 61])).is_ok());
    assert_eq!(
        Name::from_text(&labels_of(&[63, 63, 63, 62])),
        Err(NameError::TooLong)
    );
}

#[test]
fn an_own_domain_is_trimmed_lowercased_and_without_trailing_dot() {
    assert_eq!(
        Name::own_domain("  Ads.Example.COM. "),
        Ok(name("ads.example.com"))
    );
}

#[test]
fn an_own_domain_needs_a_dot() {
    assert_eq!(Name::own_domain("nas"), Err(NameError::NoDot));
    assert_eq!(Name::own_domain("nas."), Err(NameError::NoDot));
}

#[test]
fn an_own_domain_with_non_ascii_is_reported_as_such() {
    assert_eq!(Name::own_domain("bücher.example"), Err(NameError::NotAscii));
}

#[test]
fn an_own_domain_may_hold_an_underscore() {
    assert!(Name::own_domain("_dmarc.example.com").is_ok());
}

#[test]
fn an_own_domain_with_invalid_labels_is_refused() {
    for typed in ["", "   ", "a b.example", "a..example", "http://a.example"] {
        assert!(Name::own_domain(typed).is_err(), "{typed:?}");
    }
}

#[test]
fn self_and_parents_runs_from_the_name_up_to_the_top_label() {
    let found: Vec<Vec<u8>> = name("a.b.example")
        .self_and_parents()
        .map(<[u8]>::to_vec)
        .collect();
    assert_eq!(
        found,
        [
            wire_name("a.b.example"),
            wire_name("b.example"),
            wire_name("example")
        ]
    );
}

#[test]
fn the_root_has_no_self_or_parents() {
    let root = Name::from_wire(&[0]).unwrap();
    assert_eq!(root.self_and_parents().count(), 0);
}

#[test]
fn a_name_is_under_its_parents_at_any_depth() {
    assert!(name("a.b.example").is_under(&name("b.example")));
    assert!(name("a.b.example").is_under(&name("example")));
}

#[test]
fn a_name_is_under_another_only_at_a_label_boundary() {
    assert!(!name("badexample.com").is_under(&name("example.com")));
    assert!(!name("example.com").is_under(&name("a.example.com")));
    assert!(!name("a.example.org").is_under(&name("example.com")));
}

#[test]
fn display_joins_labels_without_a_trailing_dot() {
    assert_eq!(name("A.Example.").to_string(), "a.example");
}

#[test]
fn display_shows_the_root_as_a_dot() {
    assert_eq!(Name::from_wire(&[0]).unwrap().to_string(), ".");
}

#[test]
fn display_escapes_odd_bytes_dots_and_backslashes_as_decimals() {
    let wire = [7, b'a', b' ', b'.', b'\\', 0, 0xff, b'~', 1, b'!', 0];
    let shown = Name::from_wire(&wire).unwrap().to_string();
    assert_eq!(shown, "a\\032\\046\\092\\000\\255~.!");
}
