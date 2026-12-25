use crate::query::parse;
use crate::store::articles::{NewArticle, insert_new};
use crate::store::favicons::{self, Icon};
use crate::store::read_marks;
use crate::store::search::{FoundRow, found, rows};
use crate::store::test_support::{add_feed, add_user, open};
use rusqlite::{Connection, params};

const URL: &str = "https://example.com/feed.xml";
const OTHER_URL: &str = "https://forgejo.example/releases.xml";

fn name_feed(conn: &Connection, feed_id: i64, title: &str) {
    conn.execute(
        "UPDATE feeds SET title = ?2 WHERE id = ?1",
        params![feed_id, title],
    )
    .unwrap();
}

fn named_feed(conn: &Connection, user_id: i64, url: &str, title: &str) -> i64 {
    let feed = add_feed(conn, user_id, url);
    name_feed(conn, feed, title);
    feed
}

struct Seed<'a> {
    key: &'a str,
    title: &'a str,
    content: &'a str,
    published_at: i64,
}

fn seed<'a>(key: &'a str, title: &'a str, content: &'a str) -> Seed<'a> {
    Seed {
        key,
        title,
        content,
        published_at: 100,
    }
}

fn add(conn: &Connection, feed_id: i64, article: Seed) -> i64 {
    let new = NewArticle {
        dedup_key: article.key,
        title: article.title,
        url: None,
        published_at: article.published_at,
        fetched_at: article.published_at,
        content: article.content,
    };
    assert!(insert_new(conn, feed_id, &new).unwrap());
    conn.query_row(
        "SELECT id FROM articles WHERE feed_id = ?1 AND dedup_key = ?2",
        params![feed_id, article.key],
        |row| row.get(0),
    )
    .unwrap()
}

fn found_ids(conn: &Connection, user_id: i64, raw: &str) -> Vec<i64> {
    let query = parse(raw, 0).unwrap();
    found(conn, user_id, &query)
        .unwrap()
        .iter()
        .map(|item| item.id)
        .collect()
}

fn sorted_ids(conn: &Connection, user_id: i64, raw: &str) -> Vec<i64> {
    let mut ids = found_ids(conn, user_id, raw);
    ids.sort_unstable();
    ids
}

fn row(conn: &Connection, user_id: i64, article_id: i64) -> FoundRow {
    let mut shown = rows(conn, user_id, &[article_id]).unwrap();
    assert_eq!(shown.len(), 1);
    shown.remove(0)
}

#[test]
fn each_field_looks_at_its_own_part_of_the_article() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let grafana = named_feed(&conn, user, URL, "Grafana Labs");
    let forgejo = named_feed(&conn, user, OTHER_URL, "Forge News");
    let release = add(
        &conn,
        grafana,
        seed("a", "Release notes", "<p>Dashboards and alerts</p>"),
    );
    let runner = add(
        &conn,
        forgejo,
        seed("b", "Runner update", "<p>Faster builds</p>"),
    );
    for (raw, expected) in [
        ("release", vec![release]),
        ("labs", vec![release]),
        ("dashboards", vec![release]),
        ("builds", vec![runner]),
        ("title:runner", vec![runner]),
        ("title:labs", vec![]),
        ("title:dashboards", vec![]),
        ("site:GRAFANA", vec![release]),
        ("site:runner", vec![]),
        ("content:faster", vec![runner]),
        ("content:release", vec![]),
        ("content:grafana", vec![]),
        ("-content:faster", vec![release]),
        ("-site:grafana", vec![runner]),
        ("site:grafana OR site:forge", vec![release, runner]),
        ("nowhere", vec![]),
    ] {
        assert_eq!(sorted_ids(&conn, user, raw), expected, "{raw}");
    }
}

#[test]
fn the_text_is_what_a_reader_sees() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = add_feed(&conn, user, URL);
    let content = "<p class=\"hidden-class\">al<b>pha</b></p>\n<p>beta</p><pre>gamma</pre><table><tr><td>delta</td></tr></table><figure><figcaption>epsilon</figcaption></figure><script>zeta()</script><style>.eta{}</style><noscript>theta</noscript><iframe>iota</iframe><svg><text>kappa</text></svg><a href=\"https://lambda.example\">link</a>";
    let article = add(&conn, feed, seed("a", "title", content));
    for (raw, expected) in [
        ("content:alpha", true),
        ("content:\"alpha beta\"", true),
        ("content:gamma", true),
        ("content:delta", true),
        ("content:epsilon", true),
        ("content:link", true),
        ("content:hidden-class", false),
        ("content:zeta", false),
        ("content:eta{}", false),
        ("content:theta", false),
        ("content:iota", false),
        ("content:kappa", false),
        ("content:lambda", false),
    ] {
        assert_eq!(found_ids(&conn, user, raw) == [article], expected, "{raw}");
    }
}

#[test]
fn titles_and_site_names_are_matched_and_shown_with_single_spaces() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = named_feed(&conn, user, URL, "Rust \u{a0} Weekly\nDigest");
    let article = add(
        &conn,
        feed,
        seed("a", "Big  News\u{a0}\u{a0}Today\n Here", ""),
    );
    for raw in [
        "title:\"big news today here\"",
        "site:\"rust weekly digest\"",
    ] {
        assert_eq!(found_ids(&conn, user, raw), [article], "{raw}");
    }
    let shown = row(&conn, user, article);
    assert_eq!(shown.title, "Big News Today Here");
    assert_eq!(shown.site, "Rust Weekly Digest");
}

#[test]
fn a_feed_without_a_title_is_found_by_its_address() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = named_feed(&conn, user, OTHER_URL, "");
    let article = add(&conn, feed, seed("a", "title", ""));
    assert_eq!(found_ids(&conn, user, "site:forgejo.example"), [article]);
    let query = parse("title:title", 0).unwrap();
    assert_eq!(found(&conn, user, &query).unwrap()[0].site, OTHER_URL);
    assert_eq!(row(&conn, user, article).site, OTHER_URL);
}

#[test]
fn another_users_articles_are_never_found_or_shown() {
    let conn = open();
    let alice = add_user(&conn, "alice");
    let bob = add_user(&conn, "bob");
    let alices = add(
        &conn,
        add_feed(&conn, alice, URL),
        seed("a", "shared words", ""),
    );
    let bobs = add(
        &conn,
        add_feed(&conn, bob, URL),
        seed("a", "shared words", ""),
    );
    for raw in ["shared", "-absent", "is:unread", "site:feed"] {
        assert_eq!(found_ids(&conn, alice, raw), [alices], "{raw}");
        assert_eq!(found_ids(&conn, bob, raw), [bobs], "{raw}");
    }
    let shown = rows(&conn, alice, &[alices, bobs]).unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].id, alices);
}

#[test]
fn results_are_newest_first_with_ties_by_id() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let first = add_feed(&conn, user, URL);
    let second = add_feed(&conn, user, OTHER_URL);
    let dated = |feed, key, published_at| {
        let article = Seed {
            published_at,
            ..seed(key, "story", "")
        };
        add(&conn, feed, article)
    };
    let middle = dated(first, "middle", 20);
    let newest = dated(second, "newest", 30);
    let tie = dated(second, "tie", 20);
    let oldest = dated(first, "oldest", 10);
    let expected = [newest, tie, middle, oldest];
    assert_eq!(found_ids(&conn, user, "story"), expected);
    let shown: Vec<i64> = rows(&conn, user, &[oldest, middle, newest, tie])
        .unwrap()
        .iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(shown, expected);
}

#[test]
fn results_say_where_when_and_whether_read() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = named_feed(&conn, user, URL, "Grafana");
    let unread = add(&conn, feed, seed("a", "one", "<p>Body <b>Text</b></p>"));
    let marked = add(
        &conn,
        feed,
        Seed {
            published_at: 50,
            ..seed("b", "two", "")
        },
    );
    read_marks::mark(&conn, user, &[marked], true).unwrap();
    let list = found(&conn, user, &parse("grafana", 0).unwrap()).unwrap();
    let summary: Vec<_> = list
        .iter()
        .map(|item| {
            (
                item.id,
                item.feed_id,
                item.site.as_str(),
                item.published_at,
                item.is_read,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (unread, feed, "Grafana", 100, false),
            (marked, feed, "Grafana", 50, true)
        ]
    );
    let shown = row(&conn, user, unread);
    assert_eq!(shown.feed_id, feed);
    assert_eq!(shown.published_at, 100);
    assert_eq!(shown.text, "Body Text");
    assert_eq!(shown.icon_version, None);
    assert!(!shown.is_read);
    assert!(row(&conn, user, marked).is_read);
    let icon = Icon {
        content_type: "image/png",
        body: &[1],
    };
    favicons::store(&conn, feed, icon, 9).unwrap();
    assert_eq!(row(&conn, user, unread).icon_version, Some(9));
}

#[test]
fn state_and_date_conditions_use_the_stored_values() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = add_feed(&conn, user, URL);
    let december = add(
        &conn,
        feed,
        Seed {
            published_at: 1_796_083_200,
            ..seed("a", "one", "")
        },
    );
    let november = add(
        &conn,
        feed,
        Seed {
            published_at: 1_796_083_199,
            ..seed("b", "two", "")
        },
    );
    read_marks::open(&conn, user, november, 7).unwrap();
    for (raw, expected) in [
        ("is:read", november),
        ("is:unread", december),
        ("date:2026-12-01", december),
        ("date:<2026-12-01", november),
    ] {
        assert_eq!(found_ids(&conn, user, raw), [expected], "{raw}");
    }
}

#[test]
fn no_ids_give_no_rows() {
    let conn = open();
    let user = add_user(&conn, "alice");
    add(&conn, add_feed(&conn, user, URL), seed("a", "one", ""));
    assert!(rows(&conn, user, &[]).unwrap().is_empty());
}

#[test]
fn a_refetched_article_keeps_the_text_it_first_had() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = add_feed(&conn, user, URL);
    let article = add(&conn, feed, seed("a", "one", "<p>first</p>"));
    let again = NewArticle {
        dedup_key: "a",
        title: "one",
        url: None,
        published_at: 100,
        fetched_at: 200,
        content: "<p>second</p>",
    };
    assert!(!insert_new(&conn, feed, &again).unwrap());
    assert_eq!(found_ids(&conn, user, "content:first"), [article]);
    assert!(found_ids(&conn, user, "content:second").is_empty());
    let texts: i64 = conn
        .query_row("SELECT count(*) FROM article_texts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(texts, 1);
}

#[test]
fn articles_fetched_later_have_higher_ids_than_any_found_before() {
    let conn = open();
    let user = add_user(&conn, "alice");
    let feed = add_feed(&conn, user, URL);
    add(&conn, feed, seed("a", "story", ""));
    let highest = add(&conn, feed, seed("b", "story", ""));
    conn.execute("DELETE FROM articles WHERE id = ?1", [highest])
        .unwrap();
    let later = add(
        &conn,
        feed,
        Seed {
            published_at: 1,
            ..seed("c", "story", "")
        },
    );
    assert!(later > highest);
}
