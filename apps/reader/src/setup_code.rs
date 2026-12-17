const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn generate() -> String {
    let mut bytes = [0u8; 5];
    getrandom::fill(&mut bytes).expect("random source unavailable");
    encode(bytes)
}

fn encode(bytes: [u8; 5]) -> String {
    let number = bytes
        .iter()
        .fold(0u64, |acc, &byte| (acc << 8) | u64::from(byte));
    (0..8)
        .rev()
        .map(|index| ALPHABET[((number >> (index * 5)) & 0x1f) as usize] as char)
        .collect()
}

pub fn matches(expected: &str, input: &str) -> bool {
    let input = input.trim().to_ascii_uppercase();
    if expected.len() != input.len() {
        return false;
    }
    let difference = expected
        .bytes()
        .zip(input.bytes())
        .fold(0u8, |acc, (left, right)| acc | (left ^ right));
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_zero_bytes_is_all_a() {
        assert_eq!(encode([0; 5]), "AAAAAAAA");
    }

    #[test]
    fn encode_max_bytes_is_all_seven() {
        assert_eq!(encode([0xff; 5]), "77777777");
    }

    #[test]
    fn encode_matches_rfc4648_vector() {
        assert_eq!(encode(*b"hello"), "NBSWY3DP");
    }

    #[test]
    fn generate_returns_eight_alphabet_chars() {
        let code = generate();
        assert_eq!(code.len(), 8);
        assert!(code.bytes().all(|byte| ALPHABET.contains(&byte)));
    }

    #[test]
    fn matches_ignores_case_and_surrounding_whitespace() {
        assert!(matches("NBSWY3DP", "  nbswy3dp\n"));
    }

    #[test]
    fn matches_rejects_mismatch() {
        assert!(!matches("NBSWY3DP", "NBSWY3DQ"));
    }

    #[test]
    fn matches_rejects_different_length() {
        assert!(!matches("NBSWY3DP", "NBSWY3D"));
    }
}
