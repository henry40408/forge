use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::header::ACCEPT_LANGUAGE;
use axum::http::request::Parts;
use std::convert::Infallible;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    ZhHant,
}

impl Lang {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        headers
            .get_all(ACCEPT_LANGUAGE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .filter_map(preference)
            .reduce(|best, next| if next.1 > best.1 { next } else { best })
            .map_or(Self::En, |(lang, _)| lang)
    }

    pub fn html_value(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHant => "zh-Hant",
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Lang {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::from_headers(&parts.headers))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    pub en: &'static str,
    pub zh: &'static str,
}

impl Text {
    pub fn get(self, lang: Lang) -> &'static str {
        match lang {
            Lang::En => self.en,
            Lang::ZhHant => self.zh,
        }
    }
}

fn preference(entry: &str) -> Option<(Lang, f32)> {
    let mut parts = entry.split(';');
    let lang = language_of(parts.next()?.trim())?;
    let quality = quality_of(parts)?;
    (quality > 0.0 && quality <= 1.0).then_some((lang, quality))
}

fn language_of(tag: &str) -> Option<Lang> {
    let primary = tag.split('-').next()?;
    if primary.eq_ignore_ascii_case("zh") {
        return Some(Lang::ZhHant);
    }
    primary.eq_ignore_ascii_case("en").then_some(Lang::En)
}

fn quality_of<'a>(parameters: impl Iterator<Item = &'a str>) -> Option<f32> {
    let quality = parameters
        .filter_map(|parameter| parameter.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"));
    let Some((_, value)) = quality else {
        return Some(1.0);
    };
    value.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderValue, Request};

    fn headers(values: &[&[u8]]) -> HeaderMap {
        values
            .iter()
            .map(|value| {
                let value = HeaderValue::from_bytes(value).unwrap();
                (ACCEPT_LANGUAGE, value)
            })
            .collect()
    }

    fn chosen(values: &[&str]) -> Lang {
        let values: Vec<&[u8]> = values.iter().map(|value| value.as_bytes()).collect();
        Lang::from_headers(&headers(&values))
    }

    #[test]
    fn the_preferred_supported_language_wins() {
        let table = [
            ("zh-TW", Lang::ZhHant),
            ("en-US,en;q=0.9,zh-TW;q=0.8", Lang::En),
            ("fr,zh-TW;q=0.5,en;q=0.9", Lang::En),
            ("ja", Lang::En),
            ("*", Lang::En),
            ("", Lang::En),
            ("zh;q=0", Lang::En),
            ("ZH-hant", Lang::ZhHant),
            ("zhx", Lang::En),
            ("zh-CN", Lang::ZhHant),
            ("zh-Hans", Lang::ZhHant),
            ("zh-TW ; q=0.8", Lang::ZhHant),
            ("en;q = 0.1, zh;q= 0.2", Lang::ZhHant),
            ("zh,en", Lang::ZhHant),
            ("en,zh", Lang::En),
        ];
        for (header, expected) in table {
            assert_eq!(chosen(&[header]), expected, "{header}");
        }
    }

    #[test]
    fn a_quality_outside_zero_to_one_skips_the_entry() {
        for quality in ["abc", "NaN", "inf", "-1", "2"] {
            let header = format!("zh;q={quality}");
            assert_eq!(chosen(&[&header]), Lang::En, "{header}");
            let header = format!("en;q={quality},zh;q=0.1");
            assert_eq!(chosen(&[&header]), Lang::ZhHant, "{header}");
        }
    }

    #[test]
    fn no_header_is_english() {
        assert_eq!(chosen(&[]), Lang::En);
    }

    #[test]
    fn every_header_counts() {
        assert_eq!(chosen(&["en;q=0.5", "zh-TW"]), Lang::ZhHant);
        assert_eq!(chosen(&["ja", "zh"]), Lang::ZhHant);
    }

    #[test]
    fn a_header_that_is_not_text_is_skipped() {
        let values: [&[u8]; 2] = [b"en\xff", b"zh"];
        assert_eq!(Lang::from_headers(&headers(&values)), Lang::ZhHant);
    }

    #[tokio::test]
    async fn the_extractor_reads_the_request_headers() {
        let request = Request::builder().header(ACCEPT_LANGUAGE, "zh-TW");
        let (mut parts, ()) = request.body(()).unwrap().into_parts();
        let lang = Lang::from_request_parts(&mut parts, &()).await;
        assert_eq!(lang, Ok(Lang::ZhHant));
    }

    #[test]
    fn text_follows_the_language() {
        let text = Text {
            en: "Account",
            zh: "帳號",
        };
        assert_eq!(text.get(Lang::En), "Account");
        assert_eq!(text.get(Lang::ZhHant), "帳號");
        assert_eq!(Lang::En.html_value(), "en");
        assert_eq!(Lang::ZhHant.html_value(), "zh-Hant");
    }
}
