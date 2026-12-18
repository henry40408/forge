use axum::http::header::COOKIE;
use axum::http::{HeaderMap, HeaderValue};

pub const SESSION_COOKIE: &str = "__Host-session";
const MAX_AGE_SECONDS: i64 = 30 * 24 * 60 * 60;
const ATTRIBUTES: &str = "HttpOnly; Secure; SameSite=Lax; Path=/";

pub fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(utf8_value)
        .flat_map(|header| header.split(';'))
        .find_map(session_value)
}

fn utf8_value(value: &HeaderValue) -> Option<&str> {
    std::str::from_utf8(value.as_bytes()).ok()
}

fn session_value(pair: &str) -> Option<String> {
    let (name, value) = pair.trim().split_once('=')?;
    if name != SESSION_COOKIE || value.is_empty() {
        return None;
    }
    Some(value.to_owned())
}

pub fn set_session(token: &str) -> String {
    format!("{SESSION_COOKIE}={token}; {ATTRIBUTES}; Max-Age={MAX_AGE_SECONDS}")
}

pub fn clear_session() -> String {
    format!("{SESSION_COOKIE}=; {ATTRIBUTES}; Max-Age=0")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with(cookie_values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in cookie_values {
            headers.append(COOKIE, HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn finds_token_among_other_cookies() {
        let headers = headers_with(&["theme=dark; __Host-session=abc123; lang=en"]);
        assert_eq!(session_token(&headers), Some("abc123".to_owned()));
    }

    #[test]
    fn finds_token_in_second_cookie_header() {
        let headers = headers_with(&["theme=dark", "__Host-session=abc123"]);
        assert_eq!(session_token(&headers), Some("abc123".to_owned()));
    }

    #[test]
    fn missing_token_is_none() {
        let headers = headers_with(&["theme=dark"]);
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    fn empty_token_is_none() {
        let headers = headers_with(&["__Host-session="]);
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    fn similar_name_is_not_matched() {
        let headers = headers_with(&["x__Host-session=abc123"]);
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    fn set_session_builds_exact_header() {
        assert_eq!(
            set_session("abc123"),
            "__Host-session=abc123; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=2592000"
        );
    }

    #[test]
    fn clear_session_builds_exact_header() {
        assert_eq!(
            clear_session(),
            "__Host-session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0"
        );
    }
}
