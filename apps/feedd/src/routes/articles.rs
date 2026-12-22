use crate::level;
use crate::pages::articles::{self as pages, Detail, Row};
use crate::pages::home::{HomeView, home_page};
use crate::sanitize::sanitize_article;
use crate::state::{AppState, lock_db, now};
use crate::store::articles::{self, Article};
use crate::store::{favicons, levels, read_marks, sites};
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
    let view = load_home(&state.db, current.id, now()).map_err(internal)?;
    Ok(home_page(current.viewer, &view))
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
    Ok(pages::article_page(current.viewer, &detail))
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

fn load_home(db: &Mutex<Connection>, user_id: i64, now: i64) -> rusqlite::Result<HomeView> {
    let conn = lock_db(db);
    let week_start = levels::week_start(&conn, now)?;
    let listed = sites::list_for_user(&conn, user_id, week_start)?;
    let latest = articles::latest_for_user(&conn, user_id, week_start)?;
    let has_saved = sites::has_saved(&conn, user_id)?;
    drop(conn);
    Ok(HomeView {
        groups: level::group(listed, latest),
        has_saved,
    })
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
        read_marks::mark(&conn, user_id, article_id, now()).map_err(internal)?;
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
    forge_log::log!("database error: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

#[cfg(test)]
mod tests {
    use super::super::subscriptions::test_support::text;
    use super::*;
    use crate::level::{Group, Level};
    use crate::net::Fetcher;
    use crate::sanitize::{clean, scan_images};
    use crate::state::now;
    use crate::store::articles::NewArticle;
    use crate::store::test_support::{add_feed, add_user, open};
    use crate::worker;
    use auth::Auth;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::header::{CONTENT_SECURITY_POLICY, COOKIE};
    use axum::http::{Request, Response};
    use std::net::{IpAddr, SocketAddr};
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;
    use url::Url;

    const FEED_URL: &str = "https://example.com/feed.xml";
    const PEER: &str = "10.0.0.1:4000";
    const PROXY: &str = "10.0.0.1";
    const PUBLISHED_AT: i64 = 1_700_000_000;
    const DAY: i64 = 86_400;
    const LAST_WEEK: i64 = PUBLISHED_AT - 7 * DAY;

    struct Harness {
        db: Arc<Mutex<Connection>>,
        router: Router,
    }

    impl Harness {
        fn new() -> Self {
            Self::trusting(Vec::new())
        }

        fn forward_auth() -> Self {
            Self::trusting(vec![PROXY.parse().unwrap()])
        }

        fn trusting(trusted_proxies: Vec<IpAddr>) -> Self {
            let db = Arc::new(Mutex::new(open()));
            let auth = Auth::new(Arc::clone(&db), trusted_proxies, crate::html::page).unwrap();
            let (worker, _receiver) = worker::channel();
            let state = AppState::new(auth, Arc::clone(&db), Fetcher::without_discovery(), worker);
            Harness {
                db,
                router: crate::routes::router(state),
            }
        }

        fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
            self.db.lock().unwrap()
        }

        fn user_with_session(&self, username: &str) -> (i64, String) {
            let conn = self.conn();
            let user = add_user(&conn, username);
            let token = format!("token-{username}");
            let public_id = format!("public-{username}");
            conn.execute(
                "INSERT INTO sessions (token, public_id, user_id, created_at, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                rusqlite::params![token, public_id, user, now()],
            )
            .unwrap();
            (user, format!("__Host-session={token}"))
        }

        fn subscribed_user(&self, username: &str) -> (i64, String) {
            let (user, cookie) = self.user_with_session(username);
            add_feed(&self.conn(), user, FEED_URL);
            (user, cookie)
        }

        fn feed_of(&self, user: i64) -> i64 {
            self.conn()
                .query_row(
                    "SELECT id FROM feeds WHERE user_id = ?1 ORDER BY id LIMIT 1",
                    [user],
                    |row| row.get(0),
                )
                .unwrap()
        }

        fn insert_article(&self, feed: i64, title: &str, published_at: i64, content: &str) -> i64 {
            let conn = self.conn();
            let article = NewArticle {
                dedup_key: title,
                title,
                url: Some("https://example.com/post"),
                published_at,
                fetched_at: published_at,
                content,
            };
            articles::insert_new(&conn, feed, &article).unwrap();
            conn.last_insert_rowid()
        }

        fn add_ok_feed(&self, user: i64, url: &str, title: &str) -> i64 {
            let conn = self.conn();
            let feed = add_feed(&conn, user, url);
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
                    fetched_at: newest - number,
                    content: "",
                };
                articles::insert_new(&conn, feed, &article).unwrap();
            }
        }

        fn set_level(&self, feed: i64, level: &str) {
            self.conn()
                .execute(
                    "UPDATE feeds SET level = ?2, level_is_manual = 1 WHERE id = ?1",
                    rusqlite::params![feed, level],
                )
                .unwrap();
        }

        fn groups_at(&self, user: i64, now: i64) -> Vec<Group> {
            load_home(&self.db, user, now).unwrap().groups
        }

        fn groups_of(&self, user: i64) -> Vec<Group> {
            self.groups_at(user, now())
        }

        fn week_start(&self) -> i64 {
            levels::week_start(&self.conn(), now()).unwrap()
        }

        fn add_post_fetched_at(&self, feed: i64, key: &str, fetched_at: i64) {
            let article = NewArticle {
                dedup_key: key,
                title: key,
                url: None,
                published_at: fetched_at,
                fetched_at,
                content: "",
            };
            articles::insert_new(&self.conn(), feed, &article).unwrap();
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
                    "SELECT count(*) FROM read_articles r JOIN articles a ON a.id = r.article_id JOIN feeds f ON f.id = a.feed_id WHERE f.user_id = ?1",
                    [user],
                    |row| row.get(0),
                )
                .unwrap()
        }
    }

    fn position(html: &str, needle: &str) -> usize {
        html.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[tokio::test]
    async fn other_users_article_is_not_found() {
        let harness = Harness::new();
        let (alice_id, alice) = harness.subscribed_user("alice");
        let (_, bob) = harness.user_with_session("bob");
        let feed = harness.feed_of(alice_id);
        let article = harness.insert_article(feed, "secret", PUBLISHED_AT, "<p>x</p>");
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
        let (user, cookie) = harness.subscribed_user("alice");
        let content = r#"<p>hi</p><script>alert(1)</script><img src="https://img.example.net/a.png" alt="外部"><img src="/rel.png" alt="相對">"#;
        let feed = harness.feed_of(user);
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, content);
        let response = harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        let body = text(response).await;
        assert!(!body.contains("alert(1)"));
        assert_eq!(body.matches("<script").count(), 2);
        assert!(body.contains(r#"<script src="/ui/local-time.js?v="#));
        assert!(body.contains(r#"<script src="/ui/reading-position.js?v="#));
        assert_eq!(body.matches("<article data-remember-position>").count(), 1);
        assert!(!body.contains("img.example.net"));
        assert!(body.contains(&format!(r#"src="/images/{article}/0""#)));
        assert!(body.contains(&format!(r#"src="/images/{article}/1""#)));
        assert!(body.contains(r#"<a href="https://example.com/post""#));
    }

    const FOOTNOTED_CONTENT: &str = r##"<p>A quick search using a term that's only found at Bell Labs<sup class="footnote-ref" id="fnref:A"><a rel="footnote" href="#fn:A">1</a></sup>, e.g., “This is a start at making available some of the material from the Tenth Edition Research Unix manual.”, reveals that bing indexes the page.</p>

<p>We don't need to make it even harder, nor do we need to accidentally<sup class="footnote-ref" id="fnref:2"><a rel="footnote" href="#fn:2">2</a></sup> ban the Internet Archive bot.</p>
<div class="footnotes">

<hr />

<ol>
<li id="fn:A">At least until this page gets indexed. Google has a turnaround time of minutes to hours on updates to this page, which I find pretty amazing.
 <a class="footnote-return" href="#fnref:A"><sup>[return]</sup></a></li>
<li id="fn:2">I don't object, in principle, to a robots.txt that prevents archive.org from archiving sites. But it should be an informed decision, not an accident.
 <a class="footnote-return" href="#fnref:2"><sup>[return]</sup></a></li>
</ol>
</div>"##;

    #[tokio::test]
    async fn article_footnotes_become_popovers_and_the_end_list_stays() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, FOOTNOTED_CONTENT);
        let response = harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        let body = text(response).await;
        let first = format!("note-{article}-1");
        let second = format!("note-{article}-2");
        let button = |target: &str, label: &str| {
            format!(
                r#"<sup><button type="button" popovertarget="{target}"><span class="visually-hidden">註腳 </span>{label}</button></sup>"#
            )
        };
        assert!(body.contains(&format!("Bell Labs{}, e.g.", button(&first, "1"))));
        assert!(body.contains(&format!("accidentally{} ban", button(&second, "2"))));
        let (list, popovers) = body.split_at(position(&body, r#"<div popover"#));
        assert_eq!(list.matches("[return]").count(), 2);
        assert!(!popovers.contains("[return]"));
        assert!(popovers.starts_with(&format!(
            r#"<div popover="" id="{first}"><p>At least until this page gets indexed."#
        )));
        assert!(popovers.contains(&format!(
            r#"<div popover="" id="{second}"><p>I don't object"#
        )));
        assert!(!body.contains(r#"id="fn"#));
    }

    #[tokio::test]
    async fn rewritten_image_numbers_match_the_image_route() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let content = r#"<img src="data:image/png;base64,AA" alt="skip"><img src="https://img.example.net/a.png" alt="one"><img alt="none"><img src="/rel.png" alt="two">"#;
        let feed = harness.feed_of(user);
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, content);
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
        let (user, cookie) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        harness
            .conn()
            .execute("UPDATE feeds SET title = '  ' WHERE id = ?1", [feed])
            .unwrap();
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, "<p>x</p>");
        let home = text(harness.get_with_cookie("/", &cookie).await).await;
        let detail_uri = format!("/articles/{article}");
        let detail = text(harness.get_with_cookie(&detail_uri, &cookie).await).await;
        assert!(home.contains(&format!(
            r#"<h3><a href="/sites/{}"><span><span class="icon" aria-hidden="true">h</span><span>https://example.com/feed.xml</span></span></a></h3>"#,
            feed
        )));
        assert!(detail.contains(
            r#"aria-hidden="true">h</span><span>https://example.com/feed.xml</span></span></a> ·"#
        ));
    }

    #[tokio::test]
    async fn article_page_links_the_site_name_to_its_site_page() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, "<p>x</p>");
        let uri = format!("/articles/{article}");
        let body = text(harness.get_with_cookie(&uri, &cookie).await).await;
        let link = format!(r#"<p class="meta"><a href="/sites/{feed}">"#);
        assert!(body.contains(&link));
        assert!(body.contains(r#"<span>Feed</span></span></a> · <time"#));
    }

    #[tokio::test]
    async fn logout_is_offered_only_for_password_sessions() {
        let password = Harness::new();
        let (_, cookie) = password.subscribed_user("alice");
        let session_body = text(password.get_with_cookie("/", &cookie).await).await;
        assert!(session_body.contains(r#"action="/logout""#));
        let forwarded = Harness::forward_auth()
            .get("/", &[("remote-user", "bob")])
            .await;
        assert_eq!(forwarded.status(), StatusCode::OK);
        let forwarded_body = text(forwarded).await;
        assert!(!forwarded_body.contains("/logout"));
    }

    #[tokio::test]
    async fn article_page_carries_page_csp() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        let article = harness.insert_article(feed, "post", PUBLISHED_AT, "<p>x</p>");
        let response = harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        assert_eq!(response.headers()[CONTENT_SECURITY_POLICY], ui::PAGE_CSP);
    }

    #[tokio::test]
    async fn home_shows_favicon_when_feed_has_one() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        harness.insert_article(feed, "post", PUBLISHED_AT, "<p>x</p>");
        let icon = crate::store::favicons::Icon {
            content_type: "image/png",
            body: &[1, 2, 3],
        };
        crate::store::favicons::store(&harness.conn(), feed, icon, 0).unwrap();
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains(&format!(r#"src="/favicons/{feed}?v=0""#)));
        assert!(!body.contains(r#"aria-hidden="true">F<"#));
    }

    fn heading_order(groups: &[Group]) -> Vec<Level> {
        groups.iter().map(|group| group.level).collect()
    }

    fn site_ids(group: &Group) -> Vec<i64> {
        group.sites.iter().map(|entry| entry.site.id).collect()
    }

    #[tokio::test]
    async fn home_groups_sites_by_level_with_their_latest_three_posts() {
        let harness = Harness::new();
        let (user, cookie) = harness.user_with_session("alice");
        let recent = now() - 2 * DAY;
        let prompt = harness.add_ok_feed(user, "https://prompt.example/feed.xml", "Prompt Site");
        let weekly = harness.add_ok_feed(user, "https://weekly.example/feed.xml", "Weekly Site");
        let saved = harness.add_ok_feed(user, "https://saved.example/feed.xml", "Saved Site");
        harness.set_level(weekly, "weekly");
        harness.set_level(saved, "saved");
        harness.add_posts(prompt, "prompt", 1, recent);
        harness.add_posts(weekly, "weekly", 6, harness.week_start() - DAY);
        harness.add_posts(saved, "saved", 2, recent);
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        let now_heading = position(&body, "<h2>立刻顯示</h2>");
        let weekly_heading = position(&body, "<h2>每週顯示</h2>");
        assert!(now_heading < position(&body, "Prompt Site"));
        assert!(position(&body, "Prompt Site") < weekly_heading);
        assert!(weekly_heading < position(&body, "Weekly Site"));
        assert_eq!(body.matches(r#"<a href="/articles/"#).count(), 1 + 3);
        assert!(body.contains("weekly-0"));
        assert!(!body.contains("weekly-3"));
        assert!(!body.contains("只收藏"));
        assert!(!body.contains("Saved Site"));
        assert!(!body.contains("saved-0"));
    }

    #[tokio::test]
    async fn home_shows_no_unread_counts() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        harness.add_posts(harness.feed_of(user), "post", 5, PUBLISHED_AT);
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(!body.contains("未讀"));
        assert!(!body.contains("篇"));
    }

    #[tokio::test]
    async fn home_ignores_the_query_string() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        harness.add_posts(harness.feed_of(user), "post", 51, PUBLISHED_AT);
        let plain = text(harness.get_with_cookie("/", &cookie).await).await;
        let queried = text(harness.get_with_cookie("/?before=2.2", &cookie).await).await;
        assert_eq!(plain, queried);
        assert!(!plain.contains("較舊的文章"));
    }

    #[tokio::test]
    async fn home_marks_opened_articles_read_and_keeps_listing_them() {
        let harness = Harness::new();
        let (alice_id, alice) = harness.subscribed_user("alice");
        let (bob_id, bob) = harness.subscribed_user("bob");
        let alices_feed = harness.feed_of(alice_id);
        let bobs_feed = harness.feed_of(bob_id);
        let alices_opened = harness.insert_article(alices_feed, "opened", PUBLISHED_AT, "<p>x</p>");
        harness.insert_article(alices_feed, "untouched", PUBLISHED_AT - 1, "<p>x</p>");
        let bobs_opened = harness.insert_article(bobs_feed, "opened", PUBLISHED_AT, "<p>x</p>");
        harness
            .get_with_cookie(&format!("/articles/{alices_opened}"), &alice)
            .await;
        let for_alice = text(harness.get_with_cookie("/", &alice).await).await;
        let for_bob = text(harness.get_with_cookie("/", &bob).await).await;
        let read_item = format!(
            r#"<li class="muted"><a href="/articles/{alices_opened}">opened<span class="visually-hidden">（已讀）</span></a>"#
        );
        let unread_item = format!(r#"<li><a href="/articles/{bobs_opened}">opened</a>"#);
        assert!(for_alice.contains(&read_item));
        assert!(for_alice.contains(">untouched</a>"));
        assert!(for_bob.contains(&unread_item));
        assert!(!for_bob.contains(r#"class="muted""#));
        assert!(!for_bob.contains("已讀"));
    }

    #[tokio::test]
    async fn home_lists_only_the_users_own_subscriptions() {
        let harness = Harness::new();
        let (alice, alice_cookie) = harness.user_with_session("alice");
        let (bob, bob_cookie) = harness.user_with_session("bob");
        let alices = harness.add_ok_feed(alice, "https://alice.example/feed.xml", "Alice Site");
        let bobs = harness.add_ok_feed(bob, "https://bob.example/feed.xml", "Bob Site");
        harness.add_posts(alices, "alice-post", 1, PUBLISHED_AT);
        harness.add_posts(bobs, "bob-post", 1, PUBLISHED_AT);
        let for_bob = text(harness.get_with_cookie("/", &bob_cookie).await).await;
        assert!(for_bob.contains("Bob Site") && for_bob.contains("bob-post-0"));
        assert!(!for_bob.contains("Alice Site") && !for_bob.contains("alice-post-0"));
        let for_alice = text(harness.get_with_cookie("/", &alice_cookie).await).await;
        assert!(for_alice.contains("Alice Site") && for_alice.contains("alice-post-0"));
        assert!(!for_alice.contains("Bob Site") && !for_alice.contains("bob-post-0"));
    }

    #[tokio::test]
    async fn home_carries_page_csp() {
        let harness = Harness::new();
        let (_, cookie) = harness.subscribed_user("alice");
        let response = harness.get_with_cookie("/", &cookie).await;
        assert_eq!(response.headers()[CONTENT_SECURITY_POLICY], ui::PAGE_CSP);
    }

    #[test]
    fn a_new_subscription_is_listed_at_now_without_posts() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        let groups = harness.groups_of(user);
        assert_eq!(heading_order(&groups), [Level::Now]);
        assert_eq!(site_ids(&groups[0]), [feed]);
        assert!(groups[0].sites[0].posts.is_empty());
    }

    #[test]
    fn home_load_writes_nothing() {
        let harness = Harness::new();
        let (user, _) = harness.subscribed_user("alice");
        let feed = harness.feed_of(user);
        harness.add_posts(feed, "post", 7, LAST_WEEK);
        let settled = harness.conn().total_changes();
        harness.groups_of(user);
        assert_eq!(harness.conn().total_changes(), settled);
    }

    fn shown_titles(group: &Group) -> Vec<String> {
        let posts = group.sites.iter().flat_map(|entry| &entry.posts);
        posts.map(|post| post.title.clone()).collect()
    }

    fn weekly_feed_with_held_and_released(harness: &Harness) -> (i64, i64) {
        let (user, _) = harness.user_with_session("alice");
        let feed = harness.add_ok_feed(user, "https://weekly.example/feed.xml", "Weekly Site");
        harness.set_level(feed, "weekly");
        let monday = harness.week_start();
        harness.add_post_fetched_at(feed, "released-1", monday - 2 * DAY);
        harness.add_post_fetched_at(feed, "released-2", monday - 1);
        harness.add_post_fetched_at(feed, "held-1", monday);
        harness.add_post_fetched_at(feed, "held-2", now());
        (user, feed)
    }

    #[test]
    fn a_weekly_site_shows_what_was_fetched_before_this_monday_and_holds_the_rest() {
        let harness = Harness::new();
        let (user, _) = weekly_feed_with_held_and_released(&harness);
        let groups = harness.groups_of(user);
        assert_eq!(heading_order(&groups), [Level::Weekly]);
        assert_eq!(shown_titles(&groups[0]), ["released-2", "released-1"]);
        assert!(groups[0].sites[0].site.has_held);
    }

    #[test]
    fn the_held_articles_are_shown_once_the_next_week_starts() {
        let harness = Harness::new();
        let (user, _) = weekly_feed_with_held_and_released(&harness);
        let next_monday = harness.week_start() + 7 * DAY;
        let groups = harness.groups_at(user, next_monday);
        let expected = ["held-2", "held-1", "released-2"];
        assert_eq!(shown_titles(&groups[0]), expected);
        assert!(!groups[0].sites[0].site.has_held);
    }

    #[test]
    fn switching_a_weekly_site_to_now_shows_its_held_articles_at_once() {
        let harness = Harness::new();
        let (user, feed) = weekly_feed_with_held_and_released(&harness);
        harness.set_level(feed, "now");
        let groups = harness.groups_of(user);
        assert_eq!(heading_order(&groups), [Level::Now]);
        let expected = ["held-2", "held-1", "released-2"];
        assert_eq!(shown_titles(&groups[0]), expected);
    }

    #[test]
    fn switching_a_now_site_to_weekly_holds_the_articles_fetched_this_week() {
        let harness = Harness::new();
        let (user, feed) = weekly_feed_with_held_and_released(&harness);
        harness.set_level(feed, "now");
        assert_eq!(shown_titles(&harness.groups_of(user)[0]).len(), 3);
        harness.set_level(feed, "weekly");
        let groups = harness.groups_of(user);
        assert_eq!(shown_titles(&groups[0]), ["released-2", "released-1"]);
    }

    #[tokio::test]
    async fn the_home_page_tells_a_weekly_site_with_only_held_articles_when_they_come() {
        let harness = Harness::new();
        let (user, cookie) = harness.user_with_session("alice");
        let held = harness.add_ok_feed(user, "https://held.example/feed.xml", "Held Site");
        let empty = harness.add_ok_feed(user, "https://empty.example/feed.xml", "Empty Site");
        harness.set_level(held, "weekly");
        harness.set_level(empty, "weekly");
        harness.add_post_fetched_at(held, "this-week", now());
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains(
            "<h2>每週顯示</h2><p class=\"meta\">每週一 00:00 顯示上一週抓到的新文章。</p>"
        ));
        assert!(!body.contains("this-week"));
        assert!(body.contains(
            r#"<span>Held Site</span></span></a></h3><p class="meta">下週一顯示新文章</p>"#
        ));
        assert!(
            body.contains(
                r#"<span>Empty Site</span></span></a></h3><p class="meta">還沒有文章</p>"#
            )
        );
        assert_eq!(body.matches("還沒有文章").count(), 1);
    }

    #[tokio::test]
    async fn when_every_subscription_is_saved_the_home_page_says_so() {
        let harness = Harness::new();
        let (user, cookie) = harness.user_with_session("alice");
        let feed = harness.add_ok_feed(user, "https://saved.example/feed.xml", "Saved Site");
        harness.set_level(feed, "saved");
        harness.add_posts(feed, "saved", 2, PUBLISHED_AT);
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains("所有訂閱都設為只收藏。"));
        assert!(!body.contains("Saved Site"));
        assert!(!body.contains("還沒有任何訂閱"));
        assert!(!body.contains("<h2>"));
    }

    #[tokio::test]
    async fn without_any_subscription_the_home_page_points_to_subscribing() {
        let harness = Harness::new();
        let (_, cookie) = harness.user_with_session("alice");
        let body = text(harness.get_with_cookie("/", &cookie).await).await;
        assert!(body.contains("還沒有任何訂閱"));
        assert!(!body.contains("所有訂閱都設為只收藏"));
    }

    #[test]
    fn the_home_load_with_held_and_saved_sites_writes_nothing() {
        let harness = Harness::new();
        let (user, _) = weekly_feed_with_held_and_released(&harness);
        let saved = harness.add_ok_feed(user, "https://saved.example/feed.xml", "Saved");
        harness.set_level(saved, "saved");
        let settled = harness.conn().total_changes();
        harness.groups_of(user);
        assert_eq!(harness.conn().total_changes(), settled);
    }

    #[test]
    fn sites_in_a_group_are_ordered_by_newest_post_with_empty_sites_last() {
        let harness = Harness::new();
        let (user, _) = harness.user_with_session("alice");
        let older = harness.add_ok_feed(user, "https://older.example/feed.xml", "Older");
        let newer = harness.add_ok_feed(user, "https://newer.example/feed.xml", "Newer");
        let empty = harness.add_ok_feed(user, "https://empty.example/feed.xml", "Empty");
        harness.add_posts(older, "older", 1, LAST_WEEK);
        harness.add_posts(newer, "newer", 1, LAST_WEEK + DAY);
        let groups = harness.groups_of(user);
        assert_eq!(heading_order(&groups), [Level::Now]);
        assert_eq!(site_ids(&groups[0]), [newer, older, empty]);
    }

    #[tokio::test]
    async fn opening_an_article_marks_it_read_for_that_user_only() {
        let harness = Harness::new();
        let (alice, alice_cookie) = harness.subscribed_user("alice");
        let (bob, bob_cookie) = harness.subscribed_user("bob");
        let alices_article =
            harness.insert_article(harness.feed_of(alice), "post", PUBLISHED_AT, "<p>x</p>");
        let bobs_article =
            harness.insert_article(harness.feed_of(bob), "post", PUBLISHED_AT, "<p>x</p>");
        harness
            .get_with_cookie(&format!("/articles/{alices_article}"), &alice_cookie)
            .await;
        assert_eq!(
            (harness.read_marks_of(alice), harness.read_marks_of(bob)),
            (1, 0)
        );
        harness
            .get_with_cookie(&format!("/articles/{bobs_article}"), &bob_cookie)
            .await;
        assert_eq!(
            (harness.read_marks_of(alice), harness.read_marks_of(bob)),
            (1, 1)
        );
    }

    #[tokio::test]
    async fn opening_an_article_records_the_current_time() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let article =
            harness.insert_article(harness.feed_of(user), "post", PUBLISHED_AT, "<p>x</p>");
        let before = now();
        harness
            .get_with_cookie(&format!("/articles/{article}"), &cookie)
            .await;
        let after = now();
        let read_at: i64 = harness
            .conn()
            .query_row("SELECT read_at FROM read_articles", [], |row| row.get(0))
            .unwrap();
        assert!((before..=after).contains(&read_at));
    }

    #[tokio::test]
    async fn reopening_a_read_article_writes_nothing() {
        let harness = Harness::new();
        let (user, cookie) = harness.subscribed_user("alice");
        let article =
            harness.insert_article(harness.feed_of(user), "post", PUBLISHED_AT, "<p>x</p>");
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
        let article =
            harness.insert_article(harness.feed_of(user), "post", PUBLISHED_AT, "<p>x</p>");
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
        let article =
            harness.insert_article(harness.feed_of(user), "post", PUBLISHED_AT, "<p>x</p>");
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
    async fn another_users_open_attempt_leaves_the_owners_article_unread() {
        let harness = Harness::new();
        let (alice_id, alice) = harness.subscribed_user("alice");
        let (_, bob) = harness.subscribed_user("bob");
        let article = harness.insert_article(
            harness.feed_of(alice_id),
            "shared",
            PUBLISHED_AT,
            "<p>x</p>",
        );
        let unread_item = format!(r#"<li><a href="/articles/{article}">shared</a>"#);
        let read_item = format!(
            r#"<li class="muted"><a href="/articles/{article}">shared<span class="visually-hidden">（已讀）</span></a>"#
        );
        assert_eq!(
            harness
                .get_with_cookie(&format!("/articles/{article}"), &bob)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let after_bob = text(harness.get_with_cookie("/", &alice).await).await;
        assert!(after_bob.contains(&unread_item));
        assert_eq!(harness.read_marks_of(alice_id), 0);
        assert_eq!(
            harness
                .get_with_cookie(&format!("/articles/{article}"), &alice)
                .await
                .status(),
            StatusCode::OK
        );
        let after_alice = text(harness.get_with_cookie("/", &alice).await).await;
        assert!(after_alice.contains(&read_item));
    }

    #[tokio::test]
    async fn articles_the_user_cannot_see_are_not_found_and_never_marked() {
        let harness = Harness::new();
        let (alice, _) = harness.subscribed_user("alice");
        let (bob, bob_cookie) = harness.user_with_session("bob");
        let article =
            harness.insert_article(harness.feed_of(alice), "secret", PUBLISHED_AT, "<p>x</p>");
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
