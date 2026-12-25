use std::sync::LazyLock;
use ui::Text;

const MIN_PASSWORD_LENGTH: usize = 8;
const MIN_USERNAME_LENGTH_TO_CHECK: usize = 3;

static COMMON_PASSWORDS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| include_str!("common_passwords.txt").lines().collect());

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PasswordProblem {
    TooShort,
    ContainsUsername,
    Common,
}

impl PasswordProblem {
    pub(crate) fn message(&self) -> Text {
        match self {
            Self::TooShort => Text {
                en: "The password needs at least 8 characters",
                zh: "密碼至少需要 8 個字元",
            },
            Self::ContainsUsername => Text {
                en: "The password cannot contain the username",
                zh: "密碼不能包含使用者名稱",
            },
            Self::Common => Text {
                en: "This password is too common. Choose another one.",
                zh: "這個密碼太常見，請換一個",
            },
        }
    }
}

pub(crate) fn check_new_password(password: &str, username: &str) -> Result<(), PasswordProblem> {
    if password.chars().count() < MIN_PASSWORD_LENGTH {
        return Err(PasswordProblem::TooShort);
    }
    let lowercase_password = password.to_lowercase();
    if contains_username(&lowercase_password, username) {
        return Err(PasswordProblem::ContainsUsername);
    }
    if is_common(&lowercase_password) {
        return Err(PasswordProblem::Common);
    }
    Ok(())
}

fn contains_username(lowercase_password: &str, username: &str) -> bool {
    username.chars().count() >= MIN_USERNAME_LENGTH_TO_CHECK
        && lowercase_password.contains(&username.to_lowercase())
}

fn is_common(lowercase_password: &str) -> bool {
    COMMON_PASSWORDS.binary_search(&lowercase_password).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(password: &str, username: &str) -> &'static str {
        match check_new_password(password, username) {
            Ok(()) => "accepted",
            Err(PasswordProblem::TooShort) => "too short",
            Err(PasswordProblem::ContainsUsername) => "contains username",
            Err(PasswordProblem::Common) => "common",
        }
    }

    #[test]
    fn seven_characters_are_too_short_and_eight_are_enough() {
        assert_eq!(verdict("x7Qm!z2", "alice"), "too short");
        assert_eq!(verdict("x7Qm!z2p", "alice"), "accepted");
    }

    #[test]
    fn length_counts_unicode_scalar_values_not_bytes() {
        assert_eq!(verdict("éééééééé", "alice"), "accepted");
        assert_eq!(verdict("🙂🙂🙂🙂", "alice"), "too short");
    }

    #[test]
    fn common_passwords_are_rejected_in_any_letter_case() {
        for password in ["password", "Password", "PASSWORD"] {
            assert_eq!(verdict(password, "alice"), "common", "{password}");
        }
    }

    #[test]
    fn a_phrase_outside_the_list_is_accepted() {
        assert_eq!(verdict("correct-horse-battery", "alice"), "accepted");
    }

    #[test]
    fn username_inside_the_password_is_rejected_in_any_letter_case() {
        assert_eq!(verdict("xALICEx-horse", "alice"), "contains username");
        assert_eq!(verdict("xalicex-horse", "ALICE"), "contains username");
    }

    #[test]
    fn usernames_shorter_than_three_characters_are_not_checked() {
        assert_eq!(verdict("abcdefgh-horse", "ab"), "accepted");
        assert_eq!(verdict("xxabcxxyyy", "abc"), "contains username");
    }

    #[test]
    fn username_length_counts_unicode_scalar_values() {
        assert_eq!(verdict("xxééxxyyyy", "éé"), "accepted");
        assert_eq!(verdict("xxéééxxyyy", "ééé"), "contains username");
    }

    #[test]
    fn username_match_ignores_unicode_case() {
        assert_eq!(verdict("émile-garden", "ÉMILE"), "contains username");
    }

    #[test]
    fn any_composition_is_accepted() {
        let passwords = [
            "correct horse battery",
            "🙂🙂🙂🙂🙂🙂🙂🙂",
            "這是一個很長的密碼",
            "!@#$%^&*()",
        ];
        for password in passwords {
            assert_eq!(verdict(password, "alice"), "accepted", "{password}");
        }
    }

    #[test]
    fn a_200_character_password_is_accepted() {
        assert_eq!(verdict(&"x".repeat(200), "alice"), "accepted");
    }

    #[test]
    fn the_first_failing_rule_wins_in_the_order_length_username_common() {
        assert_eq!(verdict("alice", "alice"), "too short");
        assert_eq!(verdict("password", "pass"), "contains username");
    }

    #[test]
    fn messages_tell_which_rule_failed() {
        assert_eq!(
            PasswordProblem::TooShort.message().zh,
            "密碼至少需要 8 個字元"
        );
        assert_eq!(
            PasswordProblem::ContainsUsername.message().zh,
            "密碼不能包含使用者名稱"
        );
        assert_eq!(
            PasswordProblem::Common.message().zh,
            "這個密碼太常見，請換一個"
        );
    }

    #[test]
    fn list_has_ten_thousand_entries() {
        assert_eq!(COMMON_PASSWORDS.len(), 10_000);
    }

    #[test]
    fn list_is_strictly_ascending() {
        let entries = &*COMMON_PASSWORDS;
        assert!(entries.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn list_entries_are_lowercase_without_whitespace_and_at_least_eight_characters() {
        for &entry in COMMON_PASSWORDS.iter() {
            assert!(entry.chars().count() >= 8, "{entry:?}");
            assert_eq!(entry, entry.to_lowercase());
            assert!(!entry.chars().any(char::is_whitespace), "{entry:?}");
        }
    }

    #[test]
    fn list_contains_well_known_passwords() {
        let entries = &*COMMON_PASSWORDS;
        for known in ["password", "12345678", "qwertyuiop", "iloveyou"] {
            assert!(entries.contains(&known), "{known}");
        }
    }
}
