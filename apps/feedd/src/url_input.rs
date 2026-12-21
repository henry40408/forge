use url::Url;

pub fn normalize_user_url(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let mut url = Url::parse(&candidate).ok()?;
    if !is_http(&url) || url.host_str().is_none() || has_credentials(&url) {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

pub fn absolute_http_url(raw: &str, base: Option<&Url>) -> Option<Url> {
    let url = match base {
        Some(base) => base.join(raw).ok()?,
        None => Url::parse(raw).ok()?,
    };
    is_http(&url).then_some(url)
}

fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn has_credentials(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(raw: &str) -> Option<String> {
        normalize_user_url(raw).map(String::from)
    }

    fn absolute(raw: &str, base: Option<&str>) -> Option<String> {
        let base = base.map(|text| Url::parse(text).unwrap());
        absolute_http_url(raw, base.as_ref()).map(String::from)
    }

    #[test]
    fn normalize_adds_https_without_scheme() {
        assert_eq!(
            normalized("example.com/feed.xml").as_deref(),
            Some("https://example.com/feed.xml")
        );
    }

    #[test]
    fn normalize_trims_whitespace() {
        assert_eq!(
            normalized("  https://example.com/a  ").as_deref(),
            Some("https://example.com/a")
        );
    }

    #[test]
    fn normalize_keeps_http_scheme() {
        assert_eq!(
            normalized("http://example.com").as_deref(),
            Some("http://example.com/")
        );
    }

    #[test]
    fn normalize_removes_fragment() {
        assert_eq!(
            normalized("https://example.com/feed#top").as_deref(),
            Some("https://example.com/feed")
        );
    }

    #[test]
    fn normalize_rejects_non_http_schemes() {
        for raw in [
            "ftp://example.com/x",
            "file:///etc/passwd",
            "javascript://example.com/%0Aalert(1)",
        ] {
            assert_eq!(normalized(raw), None, "{raw}");
        }
    }

    #[test]
    fn normalize_rejects_javascript_data_and_mailto() {
        for raw in [
            "javascript:alert(1)",
            "data:text/html,x",
            "mailto:a@example.com",
        ] {
            assert_eq!(normalized(raw), None, "{raw}");
        }
    }

    #[test]
    fn normalize_rejects_credentials() {
        for raw in ["https://user:pass@example.com", "https://user@example.com"] {
            assert_eq!(normalized(raw), None, "{raw}");
        }
    }

    #[test]
    fn normalize_rejects_missing_host_and_empty_input() {
        for raw in ["https://", "", "   "] {
            assert_eq!(normalized(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn absolute_resolves_relative_against_base() {
        assert_eq!(
            absolute("/a/b", Some("https://example.com/x/")).as_deref(),
            Some("https://example.com/a/b")
        );
        assert_eq!(
            absolute("rel", Some("https://example.com/x/")).as_deref(),
            Some("https://example.com/x/rel")
        );
    }

    #[test]
    fn absolute_keeps_absolute_http_urls() {
        assert_eq!(
            absolute("http://other.test/p", None).as_deref(),
            Some("http://other.test/p")
        );
        assert_eq!(
            absolute("https://other.test", Some("https://example.com/")).as_deref(),
            Some("https://other.test/")
        );
    }

    #[test]
    fn absolute_rejects_relative_without_base() {
        assert_eq!(absolute("/a/b", None), None);
    }

    #[test]
    fn absolute_rejects_javascript_data_file_and_mailto() {
        let base = Some("https://example.com/");
        for raw in [
            "javascript:alert(1)",
            "data:text/plain,x",
            "file:///etc/passwd",
            "mailto:a@example.com",
            "ftp://example.com/x",
        ] {
            assert_eq!(absolute(raw, base), None, "{raw}");
        }
    }
}
