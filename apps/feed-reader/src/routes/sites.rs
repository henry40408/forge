use crate::pages::site::{SitePage, site_page};
use crate::state::AppState;
use crate::store::articles::{self, Cursor, FeedArticle, FeedPage};
use crate::store::sites;
use auth::CurrentUser;
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use std::collections::HashMap;

const PAGE_SIZE: usize = 50;
const BEFORE: &str = "before";

pub fn router() -> Router<AppState> {
    Router::new().route("/sites/{feed_id}", get(show))
}

async fn show(
    current: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, StatusCode> {
    let Ok(Path(feed_id)) = path else {
        return Err(StatusCode::NOT_FOUND);
    };
    let before = params.get(BEFORE).and_then(|raw| parse_cursor(raw));
    let page = load_page(&state, current.id, feed_id, before)?.ok_or(StatusCode::NOT_FOUND)?;
    Ok(site_page(current.can_log_out, &page))
}

fn parse_cursor(raw: &str) -> Option<Cursor> {
    let (published_at, id) = raw.split_once('.')?;
    Some(Cursor {
        published_at: published_at.parse().ok()?,
        id: id.parse().ok()?,
    })
}

fn load_page(
    state: &AppState,
    user_id: i64,
    feed_id: i64,
    before: Option<Cursor>,
) -> Result<Option<SitePage>, StatusCode> {
    let conn = state.lock_db();
    let Some(site) = sites::find_for_user(&conn, user_id, feed_id).map_err(internal)? else {
        return Ok(None);
    };
    let request = FeedPage {
        user_id,
        feed_id,
        before,
        limit: PAGE_SIZE as i64 + 1,
    };
    let fetched = articles::list_for_feed(&conn, &request).map_err(internal)?;
    drop(conn);
    let (articles, older) = split_page(fetched);
    Ok(Some(SitePage {
        site,
        articles,
        older,
    }))
}

fn split_page(mut fetched: Vec<FeedArticle>) -> (Vec<FeedArticle>, Option<Cursor>) {
    if fetched.len() <= PAGE_SIZE {
        return (fetched, None);
    }
    fetched.truncate(PAGE_SIZE);
    let older = fetched.last().map(|last| Cursor {
        published_at: last.published_at,
        id: last.id,
    });
    (fetched, older)
}

fn internal(error: rusqlite::Error) -> StatusCode {
    eprintln!("database error: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

#[cfg(test)]
mod tests {
    use super::super::subscriptions::test_support::{App, anonymous, get, text};
    use super::*;
    use crate::state::now;
    use crate::store::articles::{NewArticle, insert_new};
    use crate::store::favicons::{self, Icon};
    use crate::store::read_marks;
    use crate::store::test_support::add_feed;
    use axum::http::header::CONTENT_SECURITY_POLICY;
    use ui::PAGE_CSP;

    fn subscribed_feed(app: &App, user: i64) -> i64 {
        let conn = app.state.lock_db();
        add_feed(&conn, user, "https://example.com/feed.xml")
    }

    fn add_article(app: &App, feed: i64, title: &str, published_at: i64) -> i64 {
        let conn = app.state.lock_db();
        let article = NewArticle {
            dedup_key: title,
            title,
            url: None,
            published_at,
            fetched_at: published_at,
            content: "<p>x</p>",
        };
        insert_new(&conn, feed, &article).unwrap();
        conn.last_insert_rowid()
    }

    fn position(html: &str, needle: &str) -> usize {
        html.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[tokio::test]
    async fn articles_are_newest_first_and_the_second_page_holds_the_rest() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        for number in 1..=51 {
            add_article(&app, feed, &format!("post-{number:02}"), number);
        }
        let uri = format!("/sites/{feed}");
        let first = text(app.send(get("alice", &uri)).await).await;
        assert!(position(&first, "post-51") < position(&first, "post-50"));
        assert!(!first.contains("post-01"));
        assert_eq!(first.matches(r#"<a href="/articles/"#).count(), 50);
        assert!(first.contains(&format!(r#"href="/sites/{feed}?before=2.2""#)));
        let second_uri = format!("/sites/{feed}?before=2.2");
        let second = text(app.send(get("alice", &second_uri)).await).await;
        assert!(second.contains("post-01"));
        assert!(!second.contains("post-02"));
        assert!(!second.contains("較舊的文章"));
    }

    fn set_level(app: &App, feed: i64, level: &str) {
        app.state
            .lock_db()
            .execute(
                "UPDATE feeds SET level = ?2, level_is_manual = 1 WHERE id = ?1",
                rusqlite::params![feed, level],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn the_site_page_lists_articles_the_home_page_holds_back() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        set_level(&app, feed, "weekly");
        add_article(&app, feed, "held-this-week", now());
        let home = text(app.send(get("alice", "/")).await).await;
        assert!(!home.contains("held-this-week"));
        let page = text(app.send(get("alice", &format!("/sites/{feed}"))).await).await;
        assert!(page.contains("held-this-week"));
        assert!(!page.contains("下週一顯示新文章"));
    }

    #[tokio::test]
    async fn the_site_page_of_a_saved_site_lists_its_articles() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        set_level(&app, feed, "saved");
        add_article(&app, feed, "saved-old", 10);
        add_article(&app, feed, "saved-new", now());
        let home = text(app.send(get("alice", "/")).await).await;
        assert!(!home.contains("saved-old") && !home.contains("saved-new"));
        let response = app.send(get("alice", &format!("/sites/{feed}"))).await;
        assert_eq!(response.status(), StatusCode::OK);
        let page = text(response).await;
        assert!(position(&page, "saved-new") < position(&page, "saved-old"));
    }

    #[tokio::test]
    async fn exactly_one_full_page_has_no_older_link() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        for number in 1..=50 {
            add_article(&app, feed, &format!("post-{number:02}"), number);
        }
        let body = text(app.send(get("alice", &format!("/sites/{feed}"))).await).await;
        assert_eq!(body.matches(r#"<a href="/articles/"#).count(), 50);
        assert!(!body.contains("較舊的文章"));
    }

    #[tokio::test]
    async fn malformed_cursor_is_treated_as_the_first_page() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        add_article(&app, feed, "only", 5);
        for query in ["before=junk", "before=1", "before=x.1", "before="] {
            let uri = format!("/sites/{feed}?{query}");
            let response = app.send(get("alice", &uri)).await;
            assert_eq!(response.status(), StatusCode::OK, "{query}");
            assert!(text(response).await.contains("only"), "{query}");
        }
    }

    #[tokio::test]
    async fn unknown_foreign_and_malformed_ids_are_not_found() {
        let app = App::new();
        let alice = app.add_user("alice");
        app.add_user("bob");
        let feed = subscribed_feed(&app, alice);
        add_article(&app, feed, "secret", 5);
        let before = app.state.lock_db().total_changes();
        let foreign = app.send(get("bob", &format!("/sites/{feed}"))).await;
        assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
        assert!(!text(foreign).await.contains("secret"));
        for path in [
            "/sites/999",
            "/sites/-1",
            "/sites/abc",
            "/sites/1x",
            "/sites/0",
        ] {
            let response = app.send(get("alice", path)).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
        assert_eq!(app.state.lock_db().total_changes(), before);
        let owner = app.send(get("alice", &format!("/sites/{feed}"))).await;
        assert_eq!(owner.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn read_items_are_muted_and_marked_for_screen_readers_and_unread_ones_are_not() {
        let app = App::new();
        let alice = app.add_user("alice");
        let bob = app.add_user("bob");
        let feed = subscribed_feed(&app, alice);
        let bobs_feed = subscribed_feed(&app, bob);
        let unread = add_article(&app, feed, "unread", 20);
        let read = add_article(&app, feed, "read", 10);
        add_article(&app, bobs_feed, "unread", 20);
        add_article(&app, bobs_feed, "read", 10);
        read_marks::mark(&app.state.lock_db(), alice, read).unwrap();
        let uri = format!("/sites/{feed}");
        let for_alice = text(app.send(get("alice", &uri)).await).await;
        assert!(for_alice.contains(&format!(r#"<li><a href="/articles/{unread}">unread</a>"#)));
        assert!(for_alice.contains(&format!(
            r#"<li class="muted"><a href="/articles/{read}">read<span class="visually-hidden">（已讀）</span></a>"#
        )));
        let for_bob = text(app.send(get("bob", &format!("/sites/{bobs_feed}"))).await).await;
        assert!(for_bob.contains(">read</a>"));
        assert!(!for_bob.contains(r#"class="muted""#));
        assert!(!for_bob.contains("已讀"));
    }

    #[tokio::test]
    async fn header_names_the_site_and_escapes_feed_provided_text() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        app.state
            .lock_db()
            .execute(
                "UPDATE feeds SET title = '<i>Site</i>', site_url = 'https://s.example/?a=1&b=2' WHERE id = ?1",
                [feed],
            )
            .unwrap();
        add_article(&app, feed, "<script>alert(1)</script>", 5);
        let body = text(app.send(get("alice", &format!("/sites/{feed}"))).await).await;
        assert!(body.contains("<span>&lt;i&gt;Site&lt;/i&gt;</span></span></h1>"));
        assert!(body.contains(
            r#"href="https://s.example/?a=1&amp;b=2" rel="noopener noreferrer">網站</a>"#
        ));
        assert!(body.contains(&format!(
            r#"<a href="/subscriptions#feed-{feed}">管理訂閱</a></p>"#
        )));
        assert!(body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert_eq!(body.matches("<script").count(), 1);
    }

    #[tokio::test]
    async fn manage_link_fragment_names_the_row_on_the_subscriptions_page() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        let body = text(app.send(get("alice", &format!("/sites/{feed}"))).await).await;
        let fragment = body
            .split_once(r#"<a href="/subscriptions#"#)
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(fragment, _)| fragment)
            .expect("manage link has a fragment");
        assert_eq!(fragment, format!("feed-{feed}"));
        let subscriptions = text(app.send(get("alice", "/subscriptions")).await).await;
        assert!(subscriptions.contains(&format!(r#"id="{fragment}""#)));
    }

    #[tokio::test]
    async fn header_shows_the_stored_favicon() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        let icon = Icon {
            content_type: "image/png",
            body: &[1, 2, 3],
        };
        favicons::store(&app.state.lock_db(), feed, icon, 4).unwrap();
        let body = text(app.send(get("alice", &format!("/sites/{feed}"))).await).await;
        assert!(body.contains(&format!(
            r#"<h1><span><img class="icon" src="/favicons/{feed}?v=4""#
        )));
    }

    #[tokio::test]
    async fn site_without_articles_says_there_are_none_yet() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        let response = app.send(get("alice", &format!("/sites/{feed}"))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(text(response).await.contains("還沒有文章"));
    }

    #[tokio::test]
    async fn viewing_a_site_marks_nothing_and_writes_nothing() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        add_article(&app, feed, "a", 5);
        let before = app.state.lock_db().total_changes();
        app.send(get("alice", &format!("/sites/{feed}"))).await;
        assert_eq!(app.state.lock_db().total_changes(), before);
        assert_eq!(app.count("read_articles"), 0);
    }

    #[tokio::test]
    async fn site_page_carries_page_csp_and_no_inline_code() {
        let app = App::new();
        let alice = app.add_user("alice");
        let feed = subscribed_feed(&app, alice);
        let response = app.send(get("alice", &format!("/sites/{feed}"))).await;
        assert_eq!(response.headers()[CONTENT_SECURITY_POLICY], PAGE_CSP);
        let body = text(response).await;
        assert!(!body.contains("<style"));
        assert!(!body.contains("style="));
    }

    #[tokio::test]
    async fn anonymous_visitor_is_redirected_to_setup() {
        let app = App::new();
        let response = app.send(anonymous("GET", "/sites/1")).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
    }

    #[test]
    fn cursor_parses_published_and_id() {
        let cursor = parse_cursor("12.34").unwrap();
        assert_eq!((cursor.published_at, cursor.id), (12, 34));
        assert!(parse_cursor("12").is_none());
        assert!(parse_cursor("x.1").is_none());
    }
}
