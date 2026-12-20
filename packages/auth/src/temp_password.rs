use crate::password_policy::check_new_password;

const LIFETIME_SECONDS: i64 = 24 * 60 * 60;
const LENGTH: usize = 16;
const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

pub(crate) fn generate(username: &str) -> String {
    loop {
        let candidate = random_candidate();
        if check_new_password(&candidate, username).is_ok() {
            return candidate;
        }
    }
}

fn random_candidate() -> String {
    let mut bytes = [0u8; LENGTH];
    getrandom::fill(&mut bytes).expect("random source unavailable");
    bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte % 32)]))
        .collect()
}

pub(crate) fn expires_at(now: i64) -> i64 {
    now + LIFETIME_SECONDS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::password_policy::check_new_password;
    use std::collections::HashSet;

    const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz234567";
    const DAY: i64 = 24 * 60 * 60;

    #[test]
    fn a_temp_password_has_sixteen_characters_from_the_lowercase_base32_alphabet() {
        for _ in 0..200 {
            let temp = generate("alice");
            assert_eq!(temp.chars().count(), 16, "{temp}");
            assert!(temp.chars().all(|c| ALPHABET.contains(c)), "{temp}");
        }
    }

    #[test]
    fn a_thousand_temp_passwords_are_all_different() {
        let all: HashSet<String> = (0..1_000).map(|_| generate("alice")).collect();
        assert_eq!(all.len(), 1_000);
    }

    #[test]
    fn every_character_of_the_alphabet_shows_up() {
        let seen: HashSet<char> = (0..2_000)
            .flat_map(|_| generate("alice").chars().collect::<Vec<_>>())
            .collect();
        let expected: HashSet<char> = ALPHABET.chars().collect();
        assert_eq!(seen, expected);
    }

    #[test]
    fn a_temp_password_passes_the_password_rules_for_the_username() {
        let temp = generate("abc");
        assert_eq!(check_new_password(&temp, "abc"), Ok(()));
    }

    #[test]
    fn a_temp_password_never_contains_the_username() {
        for round in 0..50_000 {
            let temp = generate("abc");
            assert_eq!(
                check_new_password(&temp, "abc"),
                Ok(()),
                "round {round}: {temp}"
            );
        }
    }

    #[test]
    fn the_lifetime_is_24_hours_and_the_length_is_sixteen() {
        assert_eq!(LIFETIME_SECONDS, DAY);
        assert_eq!(LENGTH, 16);
    }

    #[test]
    fn a_temp_password_expires_24_hours_after_it_is_issued() {
        assert_eq!(expires_at(0), 86_400);
        assert_eq!(expires_at(1_000_000), 1_000_000 + DAY);
    }
}
