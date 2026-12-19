use crate::frequency::{self, Group};
use crate::pages::articles::{self as pages, Detail, Row};
use crate::pages::home::home_page;
use crate::sanitize::sanitize_article;
use crate::state::{AppState, lock_db, now};
use crate::store::articles::{self, Article};
use crate::store::{favicons, read_marks, sites};
use crate::url_input::absolute_http_url;
use auth::CurrentUser;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::header::{HeaderMap, HeaderName, HeaderValue};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::response::Html;
use axum::routing::get;
use rusqlite::Connection;
use std::sync::Mutex;

const SEC_PURPOSE: HeaderName = HeaderName::from_static("sec-purpose");
const PURPOSE: HeaderName = HeaderName::from_static("purpose");
const PREFETCH: &[u8] = b"prefetch";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/articles/{id}", get(show))
}

async fn index(
    current: CurrentUser,
    State(state): State<AppState>,
) -> Result<Html<String>, StatusCode> {
    let groups = load_groups(&state.db, current.id, now()).map_err(internal)?;
    Ok(home_page(current.can_log_out, &groups))
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    Path(article_id): Path<i64>,
    request: Parts,
) -> Result<Html<String>, StatusCode> {
    let mark_read = is_reading(&request);
    let article =
        load_article(&state, current.id, article_id, mark_read)?.ok_or(StatusCode::NOT_FOUND)?;
    let detail = into_detail(article);
    Ok(pages::article_page(current.can_log_out, &detail))
}

fn is_reading(request: &Parts) -> bool {
    request.method == Method::GET && !is_speculative(&request.headers)
}

fn is_speculative(headers: &HeaderMap) -> bool {
    let sec_purpose = headers.get_all(SEC_PURPOSE).iter().any(has_prefetch_token);
    let purpose = headers
        .get_all(PURPOSE)
        .iter()
        .any(|value| is_prefetch(value.as_bytes()));
    sec_purpose || purpose
}

fn has_prefetch_token(value: &HeaderValue) -> bool {
    value
        .as_bytes()
        .split(|byte| matches!(byte, b';' | b','))
        .any(is_prefetch)
}

fn is_prefetch(token: &[u8]) -> bool {
    token.trim_ascii().eq_ignore_ascii_case(PREFETCH)
}

fn load_groups(db: &Mutex<Connection>, user_id: i64, now: i64) -> rusqlite::Result<Vec<Group>> {
    let conn = lock_db(db);
    sites::refresh_frequencies(&conn, user_id, &frequency::today(now))?;
    let listed = sites::list_for_user(&conn, user_id)?;
    let latest = articles::latest_for_user(&conn, user_id)?;
    drop(conn);
    Ok(frequency::group(listed, latest))
}

fn load_article(
    state: &AppState,
    user_id: i64,
    article_id: i64,
    mark_read: bool,
) -> Result<Option<(Article, Option<i64>)>, StatusCode> {
    let conn = state.lock_db();
    let Some(article) = articles::find_for_user(&conn, user_id, article_id).map_err(internal)?
    else {
        return Ok(None);
    };
    if mark_read && !article.is_read {
        read_marks::mark(&conn, user_id, article_id).map_err(internal)?;
    }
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
    use crate::frequency::Frequency;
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
    const DAY: i64 = 86_400;
    const TODAY_START: i64 = 19_675 * DAY;
    const MORNING: i64 = TODAY_START + 3_600;
    const EVENING: i64 = TODAY_START + 20 * 3_600;
    const TOMORROW: i64 = TODAY_START + DAY + 3_600;
    const LAST_WEEK: i64 = TODAY_START - 7 * DAY;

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
            let state = AppState::new(auth, Arc::clone(&db), Fetcher::without_discovery(), worker);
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

        fn add_ok_feed(&self, url: &str, title: &str) -> i64 {
            let conn = self.conn();
            let feed = add_feed(&conn, url);
            conn.execute(
                "UPDATE feeds SET fetch_status = 'ok', title = ?2 WHERE id = ?1",
                rusqlite::params![feed, title],
            )
            .unwrap();
            feed
        }

        fn add_posts(&self, feed: i64, label: &str, count: i64, newest: i64) {
            let conn = self.conn();
            for number in 0..count {
                let key = format!("{label}-{number}");
                let article = NewArticle {
                    dedup_key: &key,
                    title: &key,
                    url: None,
                    published_at: newest - number,
                    content: "",
                };
                articles::insert_new(&conn, feed, &article).unwrap();
            }
        }

        fn subscribe_to(&self, user: i64, feed: i64) {
            subscribe(&self.conn(), user, feed, 0).unwrap();
        }

        fn store_of(&self, feed: i64) -> (Option<String>, Option<i64>) {
            self.conn()
                .query_row(
                    "SELECT frequency, frequency_day FROM feeds WHERE id = ?1",
                    [feed],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        }

        fn groups_at(&self, user: i64, now: i64) -> Vec<Group> {
            load_groups(&self.db, user, now).unwrap()
        }

        async fn get(&self, uri: &str, headers: &[(&str, &str)]) -> Response<Body> {
            self.send(Method::GET, uri, headers).await
        }

        async fn send(
            &self,
            method: Method,
            uri: &str,
            headers: &[(&str, &str)],
        ) -> Response<Body> {
            let mut builder = Request::builder()
                .method(method)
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

        async fn get_article_with(
            &self,
            article: i64,
            cookie: &str,
            header: (&str, &str),
        ) -> Response<Body> {
            let uri = format!("/articles/{article}");
            self.get(&uri, &[(COOKIE.as_str(), cookie), header]).await
        }

        fn read_marks_of(&self, user: i64) -> i64 {
            self.conn()
                .query_row(
                    "SELECT count(*) FROM read_articles WHERE user_id = ?1",
                    [user],
                    |row| row.get(0),
                )
                .unwrap()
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
        assert!(body.contains(r#"<script src="/local-time.js?v="#));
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
    async fn untitled_feed_is_named_by_its_url_on_home_and_article() {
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
        let home = text(harness.get_with_cookie("/", &cookie).await).await;
        let detail_uri = format!("/articles/{article}");
        let detail = text(harness.get_with_cookie(&detail_uri, &cookie).await).await;
        assert!(home.contains(&format!(
            r#"<h3><a href="/sites/{}"><span class="icon" aria-hidden="true">h</span>https://example.com/feed.xml</a></h3>"#,
            harness.feed
        )));
        assert!(
            detail.contains(r#"aria-hidden="true">h</span>https://example.com/feed.xml</a> ·"#)
        );
    }

    #[tokio::test]
    async fn article_page_links_the_site_name_to_its_site_page() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let uri = format!("/articles/{article}");
        let body = text(harness.get_with_cookie(&uri, &cookie).await).await;
        let link = format!(r#"<p class="meta"><a href="/sites/{}">"#, harness.feed);
        assert!(body.contains(&link));
        assert!(body.contains(r#"Feed</a> · <time"#));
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
    async fn home_shows_favicon_when_feed_has_one() {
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

    fn heading_order(groups: &[Group]) -> Vec<Frequency> {
        groups.iter().map(|group| group.frequency).collect()
    }

    fn site_ids(group: &Group) -> Vec<i64> {
        group.sites.iter().map(|entry| entry.site.id).collect()
    }

    #[tokio::test]
    async fn home_groups_sites_by_frequency_with_their_latest_three_posts() {
        let harness = Harness::new();
        let (user, cookie) = harness.user_with_session("alice");
        let recent = now() - 2 * DAY;
        let quiet = harness.add_ok_feed("https://quiet.example/feed.xml", "Quiet Site");
        let steady = harness.add_ok_feed("https://steady.example/feed.xml", "Steady Site");
        let busy = harness.add_ok_feed("https://busy.example/feed.xml", "Busy Site");
        harness.add_posts(quiet, "quiet", 1, recent);
        harness.add_posts(steady, "steady", 6, recent);
        harness.add_posts(busy, "busy", 31, recent);
        for feed in [busy, quiet, steady] {
            harness.subscribe_to(user, feed);
        }
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        let occasional = position(&body, "<h2>偶爾更新</h2>");
        let regular = position(&body, "<h2>經常更新</h2>");
        let frequent = position(&body, "<h2>頻繁更新</h2>");
        assert!(occasional < position(&body, "Quiet Site"));
        assert!(position(&body, "Quiet Site") < regular);
        assert!(regular < position(&body, "Steady Site"));
        assert!(position(&body, "Steady Site") < frequent);
        assert!(frequent < position(&body, "Busy Site"));
        assert_eq!(body.matches(r#"<a href="/articles/"#).count(), 1 + 3 + 3);
        assert!(body.contains("steady-0"));
        assert!(!body.contains("steady-3"));
    }

    #[tokio::test]
    async fn home_shows_no_unread_counts() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        harness.add_posts(harness.feed, "post", 5, PUBLISHED_AT);
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(!body.contains("未讀"));
        assert!(!body.contains("篇"));
    }

    #[tokio::test]
    async fn home_ignores_the_query_string() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        harness.add_posts(harness.feed, "post", 51, PUBLISHED_AT);
        let plain = text(harness.get_with_cookie("/", &cookie).await).await;
        let queried = text(harness.get_with_cookie("/?before=2.2", &cookie).await).await;
        assert_eq!(plain, queried);
        assert!(!plain.contains("較舊的文章"));
    }

    #[tokio::test]
    async fn home_marks_opened_articles_read_and_keeps_listing_them() {
        let harness = Harness::new();
        let (_, alice) = harness.subscribed_user("alice");
        let (_, bob) = harness.subscribed_user("bob");
        let opened = harness.insert_article("opened", PUBLISHED_AT, "<p>x</p>");
        harness.insert_article("untouched", PUBLISHED_AT - 1, "<p>x</p>");
        harness
            .get_with_cookie(&format!("/articles/{opened}"), &alice)
            .await;
        let for_alice = text(harness.get_with_cookie("/", &alice).await).await;
        let for_bob = text(harness.get_with_cookie("/", &bob).await).await;
        let read_item = format!(r#"<li class="read"><a href="/articles/{opened}">opened</a>"#);
        let unread_item = format!(r#"<li><a href="/articles/{opened}">opened</a>"#);
        assert!(for_alice.contains(&read_item));
        assert!(for_alice.contains(">untouched</a>"));
        assert!(for_bob.contains(&unread_item));
        assert!(!for_bob.contains(r#"class="read""#));
    }

    #[tokio::test]
    async fn home_lists_only_the_users_own_subscriptions() {
        let harness = Harness::new();
        let (alice, alice_cookie) = harness.user_with_session("alice");
        let (bob, bob_cookie) = harness.user_with_session("bob");
        let alices = harness.add_ok_feed("https://alice.example/feed.xml", "Alice Site");
        let bobs = harness.add_ok_feed("https://bob.example/feed.xml", "Bob Site");
        harness.add_posts(alices, "alice-post", 1, PUBLISHED_AT);
        harness.add_posts(bobs, "bob-post", 1, PUBLISHED_AT);
        harness.subscribe_to(alice, alices);
        harness.subscribe_to(bob, bobs);
        let for_bob = text(harness.get_with_cookie("/", &bob_cookie).await).await;
        assert!(for_bob.contains("Bob Site") && for_bob.contains("bob-post-0"));
        assert!(!for_bob.contains("Alice Site") && !for_bob.contains("alice-post-0"));
        let for_alice = text(harness.get_with_cookie("/", &alice_cookie).await).await;
        assert!(!for_alice.contains("Bob Site") && !for_alice.contains("bob-post-0"));
    }

    #[tokio::test]
    async fn home_carries_page_csp() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let response = harness.get_with_cookie("/", &cookie).await;
        assert_eq!(
            response.headers()[CONTENT_SECURITY_POLICY],
            crate::routes::PAGE_CSP
        );
    }

    #[test]
    fn groups_are_fixed_for_the_day_when_a_late_backdated_article_arrives() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        harness
            .conn()
            .execute("UPDATE feeds SET fetch_status = 'ok'", [])
            .unwrap();
        harness.add_posts(harness.feed, "early", 4, TODAY_START - 2 * DAY);
        assert_eq!(
            heading_order(&harness.groups_at(user, MORNING)),
            [Frequency::Occasional]
        );
        harness.add_posts(harness.feed, "late", 1, TODAY_START - DAY);
        assert_eq!(
            heading_order(&harness.groups_at(user, EVENING)),
            [Frequency::Occasional]
        );
        assert_eq!(
            heading_order(&harness.groups_at(user, TOMORROW)),
            [Frequency::Regular]
        );
    }

    #[test]
    fn groups_are_fixed_for_the_day_when_an_old_backlog_is_inserted() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        harness
            .conn()
            .execute("UPDATE feeds SET fetch_status = 'ok'", [])
            .unwrap();
        harness.add_posts(harness.feed, "early", 2, LAST_WEEK);
        harness.groups_at(user, MORNING);
        harness.add_posts(harness.feed, "regenerated", 40, LAST_WEEK - DAY);
        assert_eq!(
            heading_order(&harness.groups_at(user, EVENING)),
            [Frequency::Occasional]
        );
        assert_eq!(
            heading_order(&harness.groups_at(user, TOMORROW)),
            [Frequency::Frequent]
        );
    }

    #[test]
    fn pending_feed_is_shown_as_occasional_without_writing_until_fetched() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        let before = harness.conn().total_changes();
        let groups = harness.groups_at(user, MORNING);
        assert_eq!(harness.conn().total_changes(), before);
        assert_eq!(heading_order(&groups), [Frequency::Occasional]);
        assert_eq!(site_ids(&groups[0]), [harness.feed]);
        assert!(groups[0].sites[0].posts.is_empty());
        assert_eq!(harness.store_of(harness.feed), (None, None));
        harness.add_posts(harness.feed, "first-fetch", 40, LAST_WEEK);
        harness
            .conn()
            .execute("UPDATE feeds SET fetch_status = 'ok'", [])
            .unwrap();
        let groups = harness.groups_at(user, EVENING);
        assert_eq!(heading_order(&groups), [Frequency::Frequent]);
        let stored_day = Some(TODAY_START / DAY);
        assert_eq!(
            harness.store_of(harness.feed),
            (Some("frequent".to_owned()), stored_day)
        );
    }

    #[test]
    fn a_second_load_on_the_same_day_writes_nothing() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        harness
            .conn()
            .execute("UPDATE feeds SET fetch_status = 'ok'", [])
            .unwrap();
        harness.add_posts(harness.feed, "post", 7, LAST_WEEK);
        let first = harness.groups_at(user, MORNING);
        assert_ne!(harness.store_of(harness.feed), (None, None));
        let settled = harness.conn().total_changes();
        let second = harness.groups_at(user, EVENING);
        assert_eq!(site_ids(&second[0]), site_ids(&first[0]));
        assert_eq!(harness.conn().total_changes(), settled);
    }

    #[test]
    fn sites_in_a_group_are_ordered_by_newest_post_with_empty_sites_last() {
        let harness = Harness::new();
        let (user, _) = harness.user_with_session("alice");
        let older = harness.add_ok_feed("https://older.example/feed.xml", "Older");
        let newer = harness.add_ok_feed("https://newer.example/feed.xml", "Newer");
        let empty = harness.add_ok_feed("https://empty.example/feed.xml", "Empty");
        harness.add_posts(older, "older", 1, LAST_WEEK);
        harness.add_posts(newer, "newer", 1, LAST_WEEK + DAY);
        for feed in [empty, older, newer] {
            harness.subscribe_to(user, feed);
        }
        let groups = harness.groups_at(user, MORNING);
        assert_eq!(heading_order(&groups), [Frequency::Occasional]);
        assert_eq!(site_ids(&groups[0]), [newer, older, empty]);
    }

    #[tokio::test]
    async fn opening_an_article_marks_it_read_for_that_user_only() {
        let harness = Harness::new();
        let (alice, alice_cookie) = harness.subscribed_user("alice");
        let (bob, bob_cookie) = harness.subscribed_user("bob");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let uri = format!("/articles/{article}");
        harness.get_with_cookie(&uri, &alice_cookie).await;
        assert_eq!(
            (harness.read_marks_of(alice), harness.read_marks_of(bob)),
            (1, 0)
        );
        harness.get_with_cookie(&uri, &bob_cookie).await;
        assert_eq!(
            (harness.read_marks_of(alice), harness.read_marks_of(bob)),
            (1, 1)
        );
    }

    #[tokio::test]
    async fn reopening_a_read_article_writes_nothing() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let uri = format!("/articles/{article}");
        harness.get_with_cookie(&uri, &cookie).await;
        let before = harness.conn().total_changes();
        let response = harness.get_with_cookie(&uri, &cookie).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(harness.conn().total_changes(), before);
        assert_eq!(harness.read_marks_of(user), 1);
    }

    #[tokio::test]
    async fn head_requests_are_served_without_marking() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let before = harness.conn().total_changes();
        let uri = format!("/articles/{article}");
        let response = harness
            .send(Method::HEAD, &uri, &[(COOKIE.as_str(), &cookie)])
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(harness.conn().total_changes(), before);
        assert_eq!(harness.read_marks_of(user), 0);
    }

    #[tokio::test]
    async fn prefetch_requests_are_served_without_marking() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let article = harness.insert_article("post", PUBLISHED_AT, "<p>x</p>");
        let speculative = [
            ("sec-purpose", "prefetch"),
            ("sec-purpose", "prefetch;prerender"),
            ("sec-purpose", "Prefetch"),
            ("purpose", "prefetch"),
        ];
        for header in speculative {
            let before = harness.conn().total_changes();
            let response = harness.get_article_with(article, &cookie, header).await;
            assert_eq!(response.status(), StatusCode::OK, "{header:?}");
            assert!(text(response).await.contains("post"), "{header:?}");
            assert_eq!(harness.conn().total_changes(), before, "{header:?}");
            assert_eq!(harness.read_marks_of(user), 0, "{header:?}");
        }
        harness
            .get_article_with(article, &cookie, ("purpose", "preview"))
            .await;
        assert_eq!(harness.read_marks_of(user), 1);
    }

    #[tokio::test]
    async fn articles_the_user_cannot_see_are_not_found_and_never_marked() {
        let harness = Harness::new();
        let (alice, _) = harness.subscribed_user("alice");
        let (bob, bob_cookie) = harness.user_with_session("bob");
        let article = harness.insert_article("secret", PUBLISHED_AT, "<p>x</p>");
        let before = harness.conn().total_changes();
        for id in [article, article + 1] {
            let response = harness
                .get_with_cookie(&format!("/articles/{id}"), &bob_cookie)
                .await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }
        assert_eq!(harness.conn().total_changes(), before);
        assert_eq!(
            (harness.read_marks_of(alice), harness.read_marks_of(bob)),
            (0, 0)
        );
    }

    #[test]
    fn speculative_means_a_prefetch_token_in_sec_purpose_or_purpose_prefetch() {
        let speculative = [
            ("sec-purpose", "prefetch"),
            ("sec-purpose", "prefetch;prerender"),
            ("sec-purpose", "prerender; PREFETCH"),
            ("purpose", " prefetch "),
        ];
        let ordinary = [
            ("sec-purpose", "prefetches"),
            ("sec-purpose", "prerender"),
            ("purpose", "preview"),
            ("purpose", "prefetch;prerender"),
            ("x-purpose", "prefetch"),
        ];
        for (name, value) in speculative {
            assert!(
                is_speculative(&headers_with(name, value)),
                "{name}: {value}"
            );
        }
        for (name, value) in ordinary {
            assert!(
                !is_speculative(&headers_with(name, value)),
                "{name}: {value}"
            );
        }
        assert!(!is_speculative(&HeaderMap::new()));
    }

    fn headers_with(name: &'static str, value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
        headers
    }
}
