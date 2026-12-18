use crate::pages::articles::{self as pages, Detail, Listing, Row};
use crate::sanitize::sanitize_article;
use crate::state::AppState;
use crate::store::articles::{self, Article, ArticleSummary, Cursor};
use crate::store::{favicons, subscriptions};
use crate::url_input::absolute_http_url;
use auth::CurrentUser;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap};

const PAGE_SIZE: i64 = 50;
const BEFORE: &str = "before";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/articles/{id}", get(show))
}

async fn index(
    current: CurrentUser,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let before = params.get(BEFORE).and_then(|raw| parse_cursor(raw));
    let listing = load_listing(&state, current.id, before)?;
    Ok(pages::list_page(current.can_log_out, &listing))
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Path(article_id): Path<i64>,
) -> Result<Html<String>, StatusCode> {
    let article = load_article(&state, current.id, article_id)?.ok_or(StatusCode::NOT_FOUND)?;
    let detail = into_detail(article);
    Ok(pages::article_page(current.can_log_out, &detail))
}

fn parse_cursor(raw: &str) -> Option<Cursor> {
    let (published_at, id) = raw.split_once('.')?;
    Some(Cursor {
        published_at: published_at.parse().ok()?,
        id: id.parse().ok()?,
    })
}

fn load_listing(
    state: &AppState,
    user_id: i64,
    before: Option<Cursor>,
) -> Result<Listing, StatusCode> {
    let conn = state.lock_db();
    if !subscriptions::has_any(&conn, user_id).map_err(internal)? {
        return Ok(Listing {
            rows: Vec::new(),
            older: None,
            subscribed: false,
        });
    }
    let summaries = articles::list_for_user(&conn, user_id, before, PAGE_SIZE).map_err(internal)?;
    let icons = icon_versions(&conn, user_id, &summaries).map_err(internal)?;
    drop(conn);
    let older = next_cursor(&summaries);
    let rows = summaries
        .into_iter()
        .map(|summary| to_row(summary, &icons))
        .collect();
    Ok(Listing {
        rows,
        older,
        subscribed: true,
    })
}

fn next_cursor(summaries: &[ArticleSummary]) -> Option<Cursor> {
    if (summaries.len() as i64) < PAGE_SIZE {
        return None;
    }
    summaries.last().map(|last| Cursor {
        published_at: last.published_at,
        id: last.id,
    })
}

fn icon_versions(
    conn: &Connection,
    user_id: i64,
    summaries: &[ArticleSummary],
) -> rusqlite::Result<HashMap<i64, i64>> {
    let feed_ids: BTreeSet<i64> = summaries.iter().map(|summary| summary.feed_id).collect();
    let mut versions = HashMap::new();
    for feed_id in feed_ids {
        if let Some(icon) = favicons::find_for_user(conn, user_id, feed_id)? {
            versions.insert(feed_id, icon.version);
        }
    }
    Ok(versions)
}

fn to_row(summary: ArticleSummary, icons: &HashMap<i64, i64>) -> Row {
    let icon_version = icons.get(&summary.feed_id).copied();
    Row {
        summary,
        icon_version,
    }
}

fn load_article(
    state: &AppState,
    user_id: i64,
    article_id: i64,
) -> Result<Option<(Article, Option<i64>)>, StatusCode> {
    let conn = state.lock_db();
    let Some(article) = articles::find_for_user(&conn, user_id, article_id).map_err(internal)?
    else {
        return Ok(None);
    };
    let icon =
        favicons::find_for_user(&conn, user_id, article.summary.feed_id).map_err(internal)?;
    Ok(Some((article, icon.map(|icon| icon.version))))
}

fn into_detail((article, icon_version): (Article, Option<i64>)) -> Detail {
    let original_url = article
        .summary
        .url
        .as_deref()
        .and_then(|raw| absolute_http_url(raw, None));
    let body = sanitize_article(&article.content, original_url.as_ref(), article.summary.id);
    Detail {
        row: Row {
            summary: article.summary,
            icon_version,
        },
        body,
        original_url,
    }
}

fn internal(error: rusqlite::Error) -> StatusCode {
    eprintln!("database error: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Fetcher;
    use crate::sanitize::{clean, scan_images};
    use crate::state::now;
    use crate::store::articles::NewArticle;
    use crate::store::subscriptions::subscribe;
    use crate::store::test_support::{add_feed, add_user, open};
    use crate::worker;
    use auth::Auth;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::header::{CONTENT_SECURITY_POLICY, COOKIE};
    use axum::http::{Request, Response};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;
    use url::Url;

    const PEER: &str = "10.0.0.1:4000";
    const PROXY: &str = "10.0.0.1";
    const PUBLISHED_AT: i64 = 1_700_000_000;

    struct Harness {
        db: Arc<Mutex<Connection>>,
        router: Router,
        feed: i64,
    }

    impl Harness {
        fn new() -> Self {
            let db = Arc::new(Mutex::new(open()));
            let feed = add_feed(&db.lock().unwrap(), "https://example.com/feed.xml");
            let auth = Auth::new(Arc::clone(&db), vec![PROXY.parse().unwrap()]).unwrap();
            let (worker, _receiver) = worker::channel();
            let state = AppState::new(auth, Arc::clone(&db), Fetcher::new(), worker);
            Harness {
                db,
                router: crate::routes::router(state),
                feed,
            }
        }

        fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
            self.db.lock().unwrap()
        }

        fn user_with_session(&self, username: &str) -> (i64, String) {
            let conn = self.conn();
            let user = add_user(&conn, username);
            let token = format!("token-{username}");
            conn.execute(
                "INSERT INTO sessions (token, user_id, created_at, last_seen_at) VALUES (?1, ?2, ?3, ?3)",
                rusqlite::params![token, user, now()],
            )
            .unwrap();
            (user, format!("__Host-session={token}"))
        }

        fn subscribed_user(&self, username: &str) -> (i64, String) {
            let (user, cookie) = self.user_with_session(username);
            subscribe(&self.conn(), user, self.feed, 0).unwrap();
            (user, cookie)
        }

        fn insert_article(&self, title: &str, published_at: i64, content: &str) -> i64 {
            let conn = self.conn();
            let article = NewArticle {
                dedup_key: title,
                title,
                url: Some("https://example.com/post"),
                published_at,
                content,
            };
            articles::insert_new(&conn, self.feed, &article).unwrap();
            conn.last_insert_rowid()
        }

        async fn get(&self, uri: &str, headers: &[(&str, &str)]) -> Response<Body> {
            let mut builder = Request::builder()
                .uri(uri)
                .extension(ConnectInfo::<SocketAddr>(PEER.parse().unwrap()));
            for (name, value) in headers {
                builder = builder.header(*name, *value);
            }
            self.router
                .clone()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap()
        }

        async fn get_with_cookie(&self, uri: &str, cookie: &str) -> Response<Body> {
            self.get(uri, &[(COOKIE.as_str(), cookie)]).await
        }
    }

    async fn text(response: Response<Body>) -> String {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn position(html: &str, needle: &str) -> usize {
        html.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[tokio::test]
    async fn list_is_newest_first_and_paginates() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        for number in 1..=51 {
            harness.insert_article(&format!("post-{number:02}"), number, "<p>x</p>");
        }
        let first = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(position(&first, "post-51") < position(&first, "post-50"));
        assert!(!first.contains("post-01"));
        assert!(first.contains(r#"href="/?before=2.2""#));
        let second = text(harness.get_with_cookie("/?before=2.2", &cookie).await).await;
        assert!(second.contains("post-01"));
        assert!(!second.contains("post-02"));
        assert!(!second.contains("較舊的文章"));
    }

    #[tokio::test]
    async fn malformed_cursor_is_treated_as_first_page() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        harness.insert_article("only", PUBLISHED_AT, "<p>x</p>");
        let body = text(harness.get_with_cookie("/?before=junk", &cookie).await).await;
        assert!(body.contains("only"));
    }

    #[tokio::test]
    async fn other_users_article_is_not_found() {
        let harness = Harness::new();
        let (_, alice) = harness.subscribed_user("alice");
        let (_, bob) = harness.user_with_session("bob");
        let article = harness.insert_article("secret", PUBLISHED_AT, "<p>x</p>");
        let uri = format!("/articles/{article}");
        assert_eq!(
            harness.get_with_cookie(&uri, &alice).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            harness.get_with_cookie(&uri, &bob).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn article_content_is_sanitized_and_images_rewritten() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let content = r#"<p>hi</p><script>alert(1)</script><img src="https://img.example.net/a.png" alt="外部"><img src="/rel.png" alt="相對">"#;
        let article = harness.insert_article("post", PUBLISHED_AT, content);
        let response = harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        let body = text(response).await;
        assert!(!body.contains("alert(1)"));
        assert_eq!(body.matches("<script").count(), 1);
        assert!(body.contains(r#"<script src="/local-time.js" defer></script>"#));
        assert!(!body.contains("img.example.net"));
        assert!(body.contains(&format!(r#"src="/images/{article}/0""#)));
        assert!(body.contains(&format!(r#"src="/images/{article}/1""#)));
        assert!(body.contains(r#"<a href="https://example.com/post""#));
    }

    #[tokio::test]
    async fn rewritten_image_numbers_match_the_image_route() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let content = r#"<img src="data:image/png;base64,AA" alt="skip"><img src="https://img.example.net/a.png" alt="one"><img alt="none"><img src="/rel.png" alt="two">"#;
        let article = harness.insert_article("post", PUBLISHED_AT, content);
        let base = Url::parse("https://example.com/post").unwrap();
        let route_images = scan_images(&clean(content, Some(&base)));
        let body = text(
            harness
                .get_with_cookie(&format!("/articles/{article}"), &cookie)
                .await,
        )
        .await;
        let alts = ["one", "two"];
        assert_eq!(route_images.len(), alts.len());
        for (number, alt) in alts.iter().enumerate() {
            let tag =
                format!(r#"<img src="/images/{article}/{number}" alt="{alt}" loading="lazy">"#);
            assert!(body.contains(&tag), "{tag}");
        }
        assert_eq!(body.matches("/images/").count(), route_images.len());
    }

    #[tokio::test]
    async fn empty_state_points_to_subscriptions_without_any_subscription() {
        let harness = Harness::new();
        let (_, cookie) = harness.user_with_session("alice");
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains("還沒有任何訂閱"));
    }

    #[tokio::test]
    async fn user_without_subscriptions_does_not_query_articles() {
        let harness = Harness::new();
        let (_, cookie) = harness.user_with_session("alice");
        harness.conn().execute_batch("DROP TABLE articles").unwrap();
        let response = harness.get_with_cookie("/", &cookie).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(text(response).await.contains("還沒有任何訂閱"));
    }

    #[tokio::test]
    async fn untitled_feed_is_named_by_its_url_in_list_and_article() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        harness
            .conn()
            .execute(
                "UPDATE feeds SET title = '  ' WHERE id = ?1",
                [harness.feed],
            )
            .unwrap();
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let list = text(harness.get_with_cookie("/", &cookie).await).await;
        let detail_uri = format!("/articles/{article}");
        let detail = text(harness.get_with_cookie(&detail_uri, &cookie).await).await;
        for page in [list, detail] {
            assert!(page.contains(r#"aria-hidden="true">h</span>https://example.com/feed.xml ·"#));
        }
    }

    #[tokio::test]
    async fn logout_is_offered_only_for_password_sessions() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let session_body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(session_body.contains(r#"action="/logout""#));
        let forwarded = harness.get("/", &[("remote-user", "bob")]).await;
        assert_eq!(forwarded.status(), StatusCode::OK);
        let forwarded_body = text(forwarded).await;
        assert!(!forwarded_body.contains("/logout"));
    }

    #[tokio::test]
    async fn article_page_carries_page_csp() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let response = harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        assert_eq!(
            response.headers()[CONTENT_SECURITY_POLICY],
            crate::routes::PAGE_CSP
        );
    }

    #[tokio::test]
    async fn list_shows_favicon_when_feed_has_one() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let icon = crate::store::favicons::Icon {
            content_type: "image/png",
            body: &[1, 2, 3],
        };
        crate::store::favicons::store(&harness.conn(), harness.feed, icon, 0).unwrap();
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains(&format!(r#"src="/favicons/{}?v=0""#, harness.feed)));
        assert!(!body.contains(r#"aria-hidden="true">F<"#));
    }

    #[test]
    fn cursor_parses_published_and_id() {
        let cursor = parse_cursor("12.34").unwrap();
        assert_eq!((cursor.published_at, cursor.id), (12, 34));
        assert!(parse_cursor("12").is_none());
        assert!(parse_cursor("x.1").is_none());
    }
}
