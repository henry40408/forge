use super::articles::{Detail, FullTextState, Row, article_page};
use crate::full_text::FullTextError;
use crate::net::FetchError;
use crate::store::articles::ArticleSummary;
use auth::Viewer;
use ui::Lang;
use url::Url;

const LANGS: [Lang; 2] = [Lang::ZhHant, Lang::En];
const BODY: &str = "<p>body text</p>";
const ORIGINAL: &str = "https://example.com/post";

fn render(full_text: FullTextState, lang: Lang) -> String {
    let viewer = Viewer {
        can_log_out: true,
        is_admin: false,
        lang,
    };
    let detail = Detail {
        row: Row {
            summary: ArticleSummary {
                id: 7,
                feed_id: 3,
                feed_title: "Feed".into(),
                feed_url: "https://example.com/feed.xml".into(),
                title: "Post".into(),
                url: Some(ORIGINAL.into()),
                published_at: 1_700_000_000,
            },
            icon_version: None,
        },
        body: BODY.into(),
        original_url: Some(Url::parse(ORIGINAL).unwrap()),
        full_text,
    };
    let html = article_page(viewer, &detail).0;
    ui::assert_contract(&html);
    html
}

fn offered(error: Option<FullTextError>) -> FullTextState {
    FullTextState::Offered { error }
}

fn between_body_and_original_link(html: &str) -> &str {
    let (_, rest) = html.split_once(BODY).unwrap();
    let link = format!(r#"<p><a href="{ORIGINAL}""#);
    let (between, _) = rest.split_once(&link).unwrap();
    between
}

fn fetch_form(lang: Lang) -> String {
    let label = match lang {
        Lang::ZhHant => "抓取全文",
        Lang::En => "Get the full text",
    };
    format!(
        r#"<form method="post" action="/articles/7/full-text" data-replace-page="full-text"><button type="submit">{label}</button></form>"#
    )
}

#[test]
fn unavailable_full_text_adds_nothing_between_the_body_and_the_original_link() {
    for lang in LANGS {
        let html = render(FullTextState::Unavailable, lang);
        assert_eq!(between_body_and_original_link(&html), "");
    }
}

#[test]
fn offered_full_text_is_one_button_between_the_body_and_the_original_link() {
    for lang in LANGS {
        let html = render(offered(None), lang);
        assert_eq!(between_body_and_original_link(&html), fetch_form(lang));
    }
}

#[test]
fn shown_full_text_is_a_note_and_the_way_back() {
    let cases = [
        (
            Lang::ZhHant,
            "這是從原網頁抓取的全文，可能不完整。",
            "改回 feed 的內容",
        ),
        (
            Lang::En,
            "Full text taken from the original page. It may be incomplete.",
            "Show the feed version",
        ),
    ];
    for (lang, note, label) in cases {
        let html = render(FullTextState::Shown, lang);
        let expected = format!(
            r#"<p class="meta">{note}</p><form method="post" action="/articles/7/full-text/delete" data-replace-page="full-text"><button type="submit">{label}</button></form>"#
        );
        assert_eq!(between_body_and_original_link(&html), expected);
    }
}

#[test]
fn a_failure_is_an_alert_directly_above_the_button() {
    let cases = [
        (Lang::ZhHant, "抓不到全文：連線逾時"),
        (
            Lang::En,
            "Could not get the full text: Connection timed out",
        ),
    ];
    for (lang, message) in cases {
        let error = FullTextError::Fetch(FetchError::Timeout);
        let html = render(offered(Some(error)), lang);
        let expected = format!(
            r#"<p role="alert" id="full-text">{message}</p>{}"#,
            fetch_form(lang)
        );
        assert_eq!(between_body_and_original_link(&html), expected);
    }
}

#[test]
fn every_failure_keeps_the_page_contract_in_both_languages() {
    let errors = || {
        [
            FullTextError::Fetch(FetchError::Status(503)),
            FullTextError::NotPage,
            FullTextError::TooComplex,
            FullTextError::NoText,
            FullTextError::Internal,
        ]
    };
    for lang in LANGS {
        for error in errors() {
            let message = error.message(lang);
            let html = render(offered(Some(error)), lang);
            assert!(html.contains(&message), "{message}");
            assert_eq!(html.matches(r#"role="alert""#).count(), 1);
        }
    }
}
