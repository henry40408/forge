use crate::devices::{DeviceMap, OPEN_QUESTIONS, new_token};
use std::collections::HashSet;

fn map_of(tokens: &[(&str, i64)]) -> DeviceMap {
    let map = DeviceMap::default();
    map.replace(
        tokens
            .iter()
            .map(|(token, id)| (token.to_string(), *id))
            .collect(),
    );
    map
}

#[test]
fn a_token_finds_its_device() {
    let map = map_of(&[("one", 1), ("two", 2)]);
    assert_eq!(map.find("one"), Some(1));
    assert_eq!(map.find("two"), Some(2));
}

#[test]
fn an_unknown_token_finds_nothing() {
    let map = map_of(&[("one", 1)]);
    for token in ["", "on", "one1", "ONE"] {
        assert_eq!(map.find(token), None, "{token:?}");
    }
}

#[test]
fn replacing_drops_the_tokens_that_are_gone() {
    let map = map_of(&[("one", 1), ("two", 2)]);
    map.replace(vec![("two".to_string(), 2)]);
    assert_eq!(map.find("one"), None);
    assert_eq!(map.find("two"), Some(2));
}

#[test]
fn an_inserted_token_works_at_once() {
    let map = map_of(&[("one", 1)]);
    map.insert("two", 2);
    assert_eq!(map.find("two"), Some(2));
    assert_eq!(map.find("one"), Some(1));
}

#[test]
fn a_removed_device_is_not_found() {
    let map = map_of(&[("one", 1), ("two", 2)]);
    map.remove(1);
    assert_eq!(map.find("one"), None);
    assert_eq!(map.find("two"), Some(2));
}

#[test]
fn a_device_has_64_open_questions_at_most() {
    let map = map_of(&[("one", 1)]);
    assert_eq!(OPEN_QUESTIONS, 64);
    let held: Vec<_> = (0..64).map(|_| map.permit(1).expect("permit")).collect();
    assert!(map.permit(1).is_none());
    drop(held);
}

#[test]
fn a_finished_question_frees_its_place() {
    let map = map_of(&[("one", 1)]);
    let mut held: Vec<_> = (0..64).map(|_| map.permit(1).expect("permit")).collect();
    held.pop();
    assert!(map.permit(1).is_some());
}

#[test]
fn the_limit_is_counted_per_device() {
    let map = map_of(&[("one", 1), ("two", 2)]);
    let _held: Vec<_> = (0..64).map(|_| map.permit(1).expect("permit")).collect();
    assert!(map.permit(2).is_some());
}

#[test]
fn a_token_is_16_bytes_in_base64url_without_padding() {
    for _ in 0..200 {
        let token = new_token();
        assert_eq!(token.len(), 22, "{token}");
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
            "{token}"
        );
        assert!(token.ends_with(['A', 'Q', 'g', 'w']), "{token}");
    }
}

#[test]
fn tokens_are_random() {
    let tokens: HashSet<String> = (0..1000).map(|_| new_token()).collect();
    assert_eq!(tokens.len(), 1000);
}
