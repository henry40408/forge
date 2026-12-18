use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};

pub fn hash(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("password hashing failed")
        .to_string()
}

pub fn verify(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::{hash, verify};

    #[test]
    fn hash_is_argon2id_phc_string() {
        assert!(hash("correct horse").starts_with("$argon2id$"));
    }

    #[test]
    fn verify_accepts_correct_password() {
        let stored = hash("correct horse");
        assert!(verify("correct horse", &stored));
    }

    #[test]
    fn verify_rejects_wrong_password() {
        let stored = hash("correct horse");
        assert!(!verify("battery staple", &stored));
    }

    #[test]
    fn verify_rejects_garbage_hash() {
        assert!(!verify("correct horse", "not-a-phc-string"));
    }

    #[test]
    fn hashes_of_same_password_differ() {
        assert_ne!(hash("correct horse"), hash("correct horse"));
    }
}
