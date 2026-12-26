use super::cron::{Cron, MAX_LENGTH, zone, zone_names};

const NEW_YEAR_2027: i64 = 1_798_761_600;

fn moments(expression: &str, after: i64, count: usize) -> Vec<i64> {
    let cron = Cron::parse(expression).unwrap();
    let zone = zone("America/New_York").unwrap();
    let mut after = after;
    (0..count)
        .map(|_| {
            after = cron.next(&zone, after).unwrap();
            after
        })
        .collect()
}

#[test]
fn an_expression_longer_than_100_characters_is_refused() {
    let minutes = vec!["1"; 50].join(",");
    let long = format!("{minutes} * * * *");
    assert!(long.len() > MAX_LENGTH);
    assert!(Cron::parse(&long).is_none());
}

#[test]
fn a_date_that_never_comes_has_no_next_moment() {
    let utc = zone("UTC").unwrap();
    let next = Cron::parse("0 0 30 2 *").and_then(|cron| cron.next(&utc, NEW_YEAR_2027));
    assert_eq!(next, None);
}

#[test]
fn zones_are_found_by_name_without_regard_to_case() {
    assert!(zone("Asia/Taipei").is_some());
    assert!(zone("asia/TAIPEI").is_some());
    assert!(zone("Mars/Olympus").is_none());
    assert!(zone("").is_none());
    let names = zone_names();
    assert!(names.iter().any(|name| name == "Asia/Taipei"));
}

#[test]
fn a_skipped_time_becomes_the_next_existing_one() {
    let found = moments("30 2 * * *", 1_804_923_000, 2);
    assert_eq!(found, [1_805_007_600, 1_805_092_200]);
}

#[test]
fn a_repeated_time_counts_only_the_first_time() {
    let found = moments("*/30 * * * *", 1_825_563_600, 2);
    assert_eq!(found, [1_825_565_400, 1_825_570_800]);
}
