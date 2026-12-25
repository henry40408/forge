use super::cache::{CAPACITY, Cache, MAX_LIFETIME, MAX_MESSAGE};
use super::message_tests::*;
use super::wire::{Answer, Query};
use std::time::{Duration, Instant};

fn answer_with_ttl(query: &Query, ttl: u32) -> Answer {
    let mut message = response_to(query);
    message.answers.push(a_record(ttl));
    answer(query, &message)
}

fn after(start: Instant, seconds: u64) -> Instant {
    start + Duration::from_secs(seconds)
}

fn stored(cache: &Cache, name: &str, ttl: u32, now: Instant) -> Query {
    let query = a_query(name);
    cache.store(
        &query,
        &answer_with_ttl(&query, ttl),
        now,
        cache.generation(),
    );
    query
}

#[test]
fn a_stored_answer_is_returned_with_the_remaining_ttl() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = stored(&cache, "a.example", 100, now);
    let reply = cache.reply(&query, after(now, 30)).expect("cached");
    assert_eq!(decode(&reply).answers[0].ttl, 70);
}

#[test]
fn an_answer_is_gone_when_its_lifetime_ends() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = stored(&cache, "a.example", 100, now);
    assert!(cache.reply(&query, after(now, 99)).is_some());
    assert!(cache.reply(&query, after(now, 101)).is_none());
}

#[test]
fn an_answer_is_kept_at_most_one_day() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = stored(&cache, "a.example", 1_000_000, now);
    let day = u64::from(MAX_LIFETIME);
    assert!(cache.reply(&query, after(now, day - 1)).is_some());
    assert!(cache.reply(&query, after(now, day + 1)).is_none());
}

#[test]
fn the_lifetime_of_the_answer_sets_the_expiry() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = a_query("a.example");
    let mut answer = answer_with_ttl(&query, 100);
    answer.lifetime = Some(20);
    cache.store(&query, &answer, now, cache.generation());
    assert!(cache.reply(&query, after(now, 19)).is_some());
    assert!(cache.reply(&query, after(now, 21)).is_none());
}

#[test]
fn an_answer_without_lifetime_is_not_stored() {
    let cache = Cache::new(CAPACITY);
    let query = a_query("a.example");
    let mut answer = answer_with_ttl(&query, 100);
    answer.lifetime = None;
    cache.store(&query, &answer, Instant::now(), cache.generation());
    assert!(cache.reply(&query, Instant::now()).is_none());
    assert_eq!(cache.size(), 0);
}

#[test]
fn a_message_over_the_limit_is_not_stored() {
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    let fixed = message.bytes().len() + record(16, 60, &[]).len();
    for (length, kept) in [(MAX_MESSAGE, true), (MAX_MESSAGE + 1, false)] {
        let mut padded = message.clone();
        padded
            .answers
            .push(record(16, 60, &vec![0; length - fixed]));
        let cache = Cache::new(CAPACITY);
        let generation = cache.generation();
        cache.store(&query, &answer(&query, &padded), Instant::now(), generation);
        assert_eq!(cache.reply(&query, Instant::now()).is_some(), kept);
    }
}

#[test]
fn the_name_is_looked_up_without_case_and_echoed_as_asked() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    stored(&cache, "a.example", 60, now);
    let mut message = query_message("A.Example", A);
    message.id = 0x0707;
    let reply = cache.reply(&parsed(&message), now).expect("cached");
    let decoded = decode(&reply);
    assert_eq!(decoded.id, 0x0707);
    assert_eq!(decoded.question, question("A.Example", A, IN));
}

fn assert_miss_after_storing(other: Message) {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    stored(&cache, "a.example", 60, now);
    assert!(cache.reply(&parsed(&other), now).is_none());
}

#[test]
fn the_name_is_part_of_the_key() {
    assert_miss_after_storing(query_message("b.example", A));
}

#[test]
fn the_type_is_part_of_the_key() {
    assert_miss_after_storing(query_message("a.example", AAAA));
}

#[test]
fn the_class_is_part_of_the_key() {
    let mut message = query_message("a.example", A);
    message.questions = vec![question("a.example", A, 3)];
    assert_miss_after_storing(message);
}

#[test]
fn the_do_bit_is_part_of_the_key() {
    assert_miss_after_storing(with_opt(query_message("a.example", A), 1232, true));
}

#[test]
fn the_cd_bit_is_part_of_the_key() {
    let mut message = query_message("a.example", A);
    message.flags |= CD;
    assert_miss_after_storing(message);
}

#[test]
fn an_answer_stored_with_opt_is_returned_without_to_a_client_without() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = edns_query("a.example");
    let mut message = response_to(&query);
    message.answers.push(a_record(60));
    message.additional.push(opt(1232, false));
    cache.store(&query, &answer(&query, &message), now, cache.generation());
    let reply = cache.reply(&a_query("a.example"), now).expect("cached");
    assert!(decode(&reply).opts().is_empty());
}

#[test]
fn an_answer_stored_without_opt_gets_one_for_a_client_with_opt() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    stored(&cache, "a.example", 60, now);
    let reply = cache.reply(&edns_query("a.example"), now).expect("cached");
    assert_eq!(decode(&reply).opts().len(), 1);
}

#[test]
fn clearing_empties_the_cache() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = stored(&cache, "a.example", 60, now);
    cache.clear();
    assert!(cache.reply(&query, now).is_none());
    assert_eq!(cache.size(), 0);
}

#[test]
fn an_entry_counts_as_key_plus_message_plus_128_bytes() {
    let cache = Cache::new(CAPACITY);
    let query = a_query("a.example");
    let answer = answer_with_ttl(&query, 60);
    cache.store(&query, &answer, Instant::now(), cache.generation());
    let least = answer.message.len() + query.name.as_wire().len() + 128;
    assert!(cache.size() >= least, "size {}", cache.size());
    assert!(cache.size() <= least + 64, "size {}", cache.size());
}

#[test]
fn storing_the_same_question_again_counts_it_once() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    stored(&cache, "a.example", 60, now);
    let once = cache.size();
    stored(&cache, "a.example", 60, now);
    assert_eq!(cache.size(), once);
}

fn numbered(prefix: char, number: usize) -> String {
    format!("{prefix}{number:03}.example")
}

fn size_of_one_entry() -> usize {
    let cache = Cache::new(CAPACITY);
    stored(&cache, &numbered('a', 0), 60, Instant::now());
    cache.size()
}

#[test]
fn a_full_cache_stays_within_its_capacity_and_frees_a_tenth() {
    let entry = size_of_one_entry();
    let capacity = entry * 40;
    let cache = Cache::new(capacity);
    let now = Instant::now();
    let mut evictions = 0;
    for number in 0..200 {
        let before = cache.size();
        stored(&cache, &numbered('a', number), 60, now);
        assert!(cache.size() <= capacity);
        if cache.size() < before {
            evictions += 1;
            assert!(cache.size() <= capacity * 9 / 10 + entry);
        }
    }
    assert!(evictions > 0);
}

#[test]
fn expired_entries_are_dropped_before_live_ones() {
    let entry = size_of_one_entry();
    let cache = Cache::new(entry * 20);
    let now = Instant::now();
    let long: Vec<Query> = (0..10)
        .map(|number| stored(&cache, &numbered('l', number), 1000, now))
        .collect();
    for number in 0..10 {
        stored(&cache, &numbered('s', number), 1, now);
    }
    let later = after(now, 10);
    stored(&cache, &numbered('n', 0), 1000, later);
    for query in long {
        assert!(cache.reply(&query, later).is_some(), "{}", query.name);
    }
}

#[test]
fn an_answer_asked_before_clearing_is_not_stored() {
    let cache = Cache::new(CAPACITY);
    let now = Instant::now();
    let query = a_query("a.example");
    let asked = cache.generation();
    cache.clear();
    cache.store(&query, &answer_with_ttl(&query, 60), now, asked);
    assert!(cache.reply(&query, now).is_none());
    assert_eq!(cache.size(), 0);
}

#[test]
fn an_entry_counts_the_place_of_every_ttl() {
    let cache = Cache::new(CAPACITY);
    let query = a_query("a.example");
    let mut message = response_to(&query);
    message.answers = vec![a_record(60); 100];
    let answer = answer(&query, &message);
    cache.store(&query, &answer, Instant::now(), cache.generation());
    let offsets = 100 * size_of::<usize>();
    let least = answer.message.len() + query.name.as_wire().len() + offsets + 128;
    assert!(cache.size() >= least, "size {}", cache.size());
}

#[test]
fn names_in_use_push_out_old_answers_and_then_stay() {
    let cache = Cache::new(1000 * size_of_one_entry());
    let start = Instant::now();
    for number in 0..1000 {
        stored(&cache, &numbered('o', number), 3600, start);
    }
    let in_use: Vec<String> = (0..300).map(|number| numbered('u', number)).collect();
    for name in &in_use {
        stored(&cache, name, 3600, after(start, 1));
    }
    for name in &in_use {
        let query = a_query(name);
        assert!(cache.reply(&query, after(start, 2)).is_some(), "{name}");
    }
}
