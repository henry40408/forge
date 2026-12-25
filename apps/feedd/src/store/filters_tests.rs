use crate::excerpt::searchable_text;
use crate::ingest::{SaveOutcome, parse_body, save_outcome};
use crate::query::parse;
use crate::store::feeds::{self, FeedFields};
use crate::store::filters::{
    AddOutcome, CountedRule, MAX_RULES, Rule, add, by_article, count, delete, find, list,
};
use crate::store::full_texts::{self, NewFullText};
use crate::store::read_marks;
use crate::store::search::found;
use crate::store::subscriptions::unsubscribe;
use crate::store::test_support::{add_feed, add_user, open};
use rusqlite::{Connection, params};
use url::Url;

const NOW: i64 = 1_700_000_000;
const URL: &str = "https://example.com/feed.xml";
const OTHER_URL: &str = "https://other.example/feed.xml";

#[derive(Clone, Copy)]
struct Feed<'a> {
    id: i64,
    url: &'a str,
}

struct Item<'a> {
    key: &'a str,
    title: &'a str,
    body: &'a str,
}

fn item<'a>(key: &'a str, title: &'a str) -> Item<'a> {
    Item {
        key,
        title,
        body: "",
    }
}

struct Fetch<'a> {
    channel: &'a str,
    etag: Option<&'a str>,
    items: &'a [Item<'a>],
}

fn fetched<'a>(channel: &'a str, items: &'a [Item<'a>]) -> Fetch<'a> {
    Fetch {
        channel,
        etag: None,
        items,
    }
}

fn rss(fetch: &Fetch) -> String {
    let items: String = fetch
        .items
        .iter()
        .map(|item| {
            format!(
                "<item><guid>{}</guid><title>{}</title><description><![CDATA[{}]]></description></item>",
                item.key, item.title, item.body
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>{}</title><link>https://example.com/</link>{items}</channel></rss>",
        fetch.channel
    )
}

fn ingest(conn: &mut Connection, feed: Feed, fetch: &Fetch) {
    let base = Url::parse(feed.url).unwrap();
    let etag = fetch.etag.map(str::to_owned);
    let outcome = parse_body(rss(fetch).as_bytes(), &base, etag, None);
    let save = SaveOutcome {
        feed_id: feed.id,
        feed_url: feed.url,
        outcome: &outcome,
        now: NOW,
    };
    let tx = conn.transaction().unwrap();
    save_outcome(&tx, &save).unwrap();
    tx.commit().unwrap();
}

fn id_of(conn: &Connection, feed: Feed, key: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM articles WHERE feed_id = ?1 AND title = ?2",
        params![feed.id, key],
        |row| row.get(0),
    )
    .unwrap()
}

fn new_feed(conn: &Connection, user_id: i64, url: &'static str) -> Feed<'static> {
    Feed {
        id: add_feed(conn, user_id, url),
        url,
    }
}

fn opml_feed(conn: &Connection, user_id: i64, name: &str) -> Feed<'static> {
    let fields = FeedFields {
        url: OTHER_URL,
        title: name,
        site_url: "https://other.example/",
        icon_url: None,
        etag: None,
        last_modified: None,
        title_from_opml: true,
    };
    let id = feeds::insert_for_user(conn, user_id, &fields)
        .unwrap()
        .unwrap();
    Feed { id, url: OTHER_URL }
}

struct World {
    conn: Connection,
    alice: i64,
    bob: i64,
    feed: Feed<'static>,
}

impl World {
    fn alice_adds(&mut self, raw: &str) -> AddOutcome {
        add(&mut self.conn, self.alice, raw).unwrap()
    }

    fn rule(&mut self, raw: &str) -> i64 {
        assert_eq!(self.alice_adds(raw), AddOutcome::Added, "{raw}");
        find(&self.conn, self.alice, raw).unwrap().unwrap().id
    }

    fn fetch(&mut self, channel: &str, items: &[Item]) {
        ingest(&mut self.conn, self.feed, &fetched(channel, items));
    }

    fn article(&self, title: &str) -> i64 {
        id_of(&self.conn, self.feed, title)
    }
}

fn world() -> World {
    let conn = open();
    let alice = add_user(&conn, "alice");
    let bob = add_user(&conn, "bob");
    let feed = new_feed(&conn, alice, URL);
    World {
        conn,
        alice,
        bob,
        feed,
    }
}

fn filtered(conn: &Connection, rule_id: i64) -> Vec<i64> {
    let mut statement = conn
        .prepare("SELECT article_id FROM filtered_articles WHERE rule_id = ?1 ORDER BY article_id")
        .unwrap();
    statement
        .query_map([rule_id], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn number(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn match_count(conn: &Connection) -> i64 {
    number(conn, "SELECT count(*) FROM filtered_articles")
}

fn queries(rules: &[CountedRule]) -> Vec<(&str, usize)> {
    rules
        .iter()
        .map(|rule| (rule.query.as_str(), rule.count))
        .collect()
}

fn texts(rules: &[Rule]) -> Vec<&str> {
    rules.iter().map(|rule| rule.query.as_str()).collect()
}

fn fill(world: &mut World) {
    for index in 0..MAX_RULES {
        world.rule(&format!("word{index}"));
    }
}

fn releases() -> World {
    let mut world = world();
    let items = [
        Item {
            key: "a",
            title: "Grafana Beta",
            body: "<p>dashboards <b>and</b> alerts</p>",
        },
        Item {
            key: "b",
            title: "Stable",
            body: "<p>faster builds</p>",
        },
    ];
    world.fetch("Release Notes", &items);
    world
}

#[test]
fn an_added_rule_filters_the_matching_articles_already_stored() {
    for (raw, expected) in [
        ("beta", vec!["Grafana Beta"]),
        ("title:BETA", vec!["Grafana Beta"]),
        ("dashboards", vec!["Grafana Beta"]),
        ("content:builds", vec!["Stable"]),
        ("content:\"and alerts\"", vec!["Grafana Beta"]),
        ("site:release", vec!["Grafana Beta", "Stable"]),
        ("notes", vec!["Grafana Beta", "Stable"]),
        ("-title:beta", vec!["Stable"]),
        ("title:beta OR title:stable", vec!["Grafana Beta", "Stable"]),
        ("site:release title:stable", vec!["Stable"]),
        ("title:dashboards", vec![]),
        ("nowhere", vec![]),
    ] {
        let mut world = releases();
        let rule = world.rule(raw);
        let expected: Vec<i64> = expected.iter().map(|title| world.article(title)).collect();
        assert_eq!(filtered(&world.conn, rule), expected, "{raw}");
    }
}

#[test]
fn a_site_without_a_title_is_matched_by_its_url() {
    let mut world = releases();
    world
        .conn
        .execute("UPDATE feeds SET title = ''", [])
        .unwrap();
    let rule = world.rule("site:example.com/feed");
    assert_eq!(filtered(&world.conn, rule).len(), 2);
}

#[test]
fn text_that_cannot_be_a_rule_is_refused_and_not_stored() {
    let mut world = releases();
    let too_long = "a".repeat(201);
    for raw in [
        "",
        "   ",
        "\"open",
        "OR beta",
        "date:2026-12-01",
        "beta -date:<2026-12-01",
        "is:read",
        "-is:unread",
        "beta OR is:read",
        too_long.as_str(),
    ] {
        assert_eq!(world.alice_adds(raw), AddOutcome::NotARule, "{raw:?}");
    }
    assert_eq!(count(&world.conn, world.alice).unwrap(), 0);
    assert_eq!(match_count(&world.conn), 0);
}

#[test]
fn a_rule_can_have_200_characters() {
    let mut world = world();
    assert_eq!(world.alice_adds(&"字".repeat(200)), AddOutcome::Added);
}

#[test]
fn a_rule_is_stored_with_whitespace_collapsed_and_case_kept() {
    let mut world = releases();
    assert_eq!(
        world.alice_adds("  Grafana \t\u{3000} Beta\n"),
        AddOutcome::Added
    );
    let listed = list(&world.conn, world.alice).unwrap();
    assert_eq!(queries(&listed), [("Grafana Beta", 1)]);
}

#[test]
fn the_same_rule_with_other_spacing_already_exists_and_changes_nothing() {
    let mut world = releases();
    world.rule("grafana beta");
    let before = world.conn.total_changes();
    assert_eq!(world.alice_adds(" grafana   beta "), AddOutcome::Exists);
    assert_eq!(world.conn.total_changes(), before);
}

#[test]
fn rules_that_differ_only_in_case_are_two_rules() {
    let mut world = world();
    world.rule("title:beta");
    assert_eq!(world.alice_adds("Title:BETA"), AddOutcome::Added);
}

#[test]
fn a_user_can_have_100_rules_and_no_more() {
    let mut world = world();
    fill(&mut world);
    let before = world.conn.total_changes();
    assert_eq!(world.alice_adds("one more"), AddOutcome::Full);
    assert_eq!(world.conn.total_changes(), before);
    assert_eq!(count(&world.conn, world.alice).unwrap(), 100);
}

#[test]
fn the_limit_counts_each_users_rules_separately() {
    let mut world = world();
    fill(&mut world);
    let added = add(&mut world.conn, world.bob, "one more").unwrap();
    assert_eq!(added, AddOutcome::Added);
}

#[test]
fn an_existing_rule_is_reported_as_existing_even_when_the_list_is_full() {
    let mut world = world();
    fill(&mut world);
    assert_eq!(world.alice_adds("word0"), AddOutcome::Exists);
}

#[test]
fn text_that_cannot_be_a_rule_is_reported_before_a_full_list() {
    let mut world = world();
    fill(&mut world);
    assert_eq!(world.alice_adds("is:read"), AddOutcome::NotARule);
}

#[test]
fn deleting_a_rule_makes_room_in_a_full_list() {
    let mut world = world();
    fill(&mut world);
    let rule = find(&world.conn, world.alice, "word0").unwrap().unwrap();
    delete(&mut world.conn, world.alice, rule.id).unwrap();
    assert_eq!(world.alice_adds("one more"), AddOutcome::Added);
}

#[test]
fn a_rule_never_matches_another_users_articles() {
    let mut world = releases();
    let bobs = new_feed(&world.conn, world.bob, URL);
    let items = [item("a", "Grafana Beta")];
    ingest(&mut world.conn, bobs, &fetched("Release Notes", &items));
    let rule = world.rule("beta");
    assert_eq!(filtered(&world.conn, rule), [world.article("Grafana Beta")]);
}

#[test]
fn another_users_rule_does_not_filter_new_articles() {
    let mut world = world();
    add(&mut world.conn, world.bob, "beta").unwrap();
    world.fetch("Notes", &[item("a", "Beta")]);
    assert_eq!(match_count(&world.conn), 0);
}

#[test]
fn two_users_can_add_the_same_rule() {
    let mut world = world();
    world.rule("beta");
    let added = add(&mut world.conn, world.bob, "beta").unwrap();
    assert_eq!(added, AddOutcome::Added);
}

fn refuse_matches(conn: &Connection) {
    conn.execute_batch("CREATE TRIGGER refused_match BEFORE INSERT ON filtered_articles BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
}

fn refuse_commit_after(conn: &Connection, change: &str) {
    conn.execute_batch(&format!("CREATE TABLE refused (user_id INTEGER REFERENCES users(id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER refused_commit AFTER {change} ON filter_rules BEGIN INSERT INTO refused VALUES (-1); END"))
        .unwrap();
}

#[test]
fn a_rule_is_not_stored_when_its_matches_cannot_be() {
    let mut world = releases();
    refuse_matches(&world.conn);
    assert!(add(&mut world.conn, world.alice, "beta").is_err());
    assert_eq!(count(&world.conn, world.alice).unwrap(), 0);
}

#[test]
fn adding_a_rule_reports_a_failed_commit() {
    let mut world = releases();
    refuse_commit_after(&world.conn, "INSERT");
    assert!(add(&mut world.conn, world.alice, "beta").is_err());
    assert_eq!(count(&world.conn, world.alice).unwrap(), 0);
}

#[test]
fn deleting_a_rule_reports_a_failed_commit() {
    let mut world = releases();
    let rule = world.rule("beta");
    refuse_commit_after(&world.conn, "DELETE");
    assert!(delete(&mut world.conn, world.alice, rule).is_err());
    assert_eq!(count(&world.conn, world.alice).unwrap(), 1);
}

#[test]
fn a_rule_is_found_by_its_text_with_its_count_only_by_its_owner() {
    let mut world = releases();
    let id = world.rule("grafana beta");
    let found = find(&world.conn, world.alice, "  grafana  beta ")
        .unwrap()
        .unwrap();
    assert_eq!(
        (found.id, found.query.as_str(), found.count),
        (id, "grafana beta", 1)
    );
    assert!(
        find(&world.conn, world.bob, "grafana beta")
            .unwrap()
            .is_none()
    );
    assert!(find(&world.conn, world.alice, "grafana").unwrap().is_none());
}

#[test]
fn the_list_has_the_users_rules_newest_first_with_their_counts() {
    let mut world = releases();
    world.rule("site:release");
    world.rule("nowhere");
    world.rule("beta");
    add(&mut world.conn, world.bob, "stable").unwrap();
    let listed = list(&world.conn, world.alice).unwrap();
    assert_eq!(
        queries(&listed),
        [("beta", 1), ("nowhere", 0), ("site:release", 2)]
    );
    assert_eq!(count(&world.conn, world.alice).unwrap(), 3);
    assert_eq!(count(&world.conn, world.bob).unwrap(), 1);
}

#[test]
fn deleting_a_rule_returns_its_text_and_removes_its_matches() {
    let mut world = releases();
    let rule = world.rule("site:release");
    let deleted = delete(&mut world.conn, world.alice, rule).unwrap();
    assert_eq!(deleted.as_deref(), Some("site:release"));
    assert_eq!(count(&world.conn, world.alice).unwrap(), 0);
    assert_eq!(match_count(&world.conn), 0);
}

#[test]
fn a_user_cannot_delete_another_users_rule() {
    let mut world = releases();
    let rule = world.rule("beta");
    assert_eq!(delete(&mut world.conn, world.bob, rule).unwrap(), None);
    assert_eq!(
        delete(&mut world.conn, world.alice, rule + 1).unwrap(),
        None
    );
    assert_eq!(count(&world.conn, world.alice).unwrap(), 1);
    assert_eq!(filtered(&world.conn, rule).len(), 1);
}

#[test]
fn an_article_with_a_second_rule_stays_filtered_after_one_is_deleted() {
    let mut world = releases();
    let beta = world.rule("beta");
    let grafana = world.rule("grafana");
    delete(&mut world.conn, world.alice, beta).unwrap();
    assert_eq!(
        filtered(&world.conn, grafana),
        [world.article("Grafana Beta")]
    );
}

fn read_marks_stored(conn: &Connection) -> Vec<(i64, Option<i64>)> {
    let mut statement = conn
        .prepare("SELECT article_id, opened_at FROM read_articles ORDER BY article_id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn adding_and_deleting_a_rule_leave_the_read_marks_unchanged() {
    let mut world = releases();
    let article = world.article("Grafana Beta");
    read_marks::open(&world.conn, world.alice, article, NOW).unwrap();
    let before = read_marks_stored(&world.conn);
    let rule = world.rule("site:release");
    assert_eq!(read_marks_stored(&world.conn), before);
    delete(&mut world.conn, world.alice, rule).unwrap();
    assert_eq!(read_marks_stored(&world.conn), before);
}

#[test]
fn each_filtered_article_lists_its_rules_oldest_first() {
    let mut world = releases();
    world.rule("title:grafana");
    world.rule("beta");
    world.rule("dashboards");
    let beta = world.article("Grafana Beta");
    let stable = world.article("Stable");
    let rules = by_article(&world.conn, world.alice, &[beta, stable]).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(
        texts(&rules[&beta]),
        ["title:grafana", "beta", "dashboards"]
    );
}

#[test]
fn rules_are_listed_only_for_the_asked_articles_and_their_owner() {
    let mut world = releases();
    let rule = world.rule("site:release");
    let beta = world.article("Grafana Beta");
    let asked = by_article(&world.conn, world.alice, &[beta]).unwrap();
    assert_eq!(asked.keys().copied().collect::<Vec<_>>(), [beta]);
    assert_eq!(asked[&beta][0].id, rule);
    assert!(
        by_article(&world.conn, world.bob, &[beta])
            .unwrap()
            .is_empty()
    );
    assert!(
        by_article(&world.conn, world.alice, &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_new_article_is_filtered_when_it_is_stored() {
    let mut world = world();
    let title = world.rule("title:beta");
    let text = world.rule("content:alerts");
    let items = [
        item("a", "Beta"),
        Item {
            key: "b",
            title: "Other",
            body: "<p>al<b>ert</b>s</p>",
        },
        item("c", "Stable"),
    ];
    world.fetch("Notes", &items);
    assert_eq!(filtered(&world.conn, title), [world.article("Beta")]);
    assert_eq!(filtered(&world.conn, text), [world.article("Other")]);
}

#[test]
fn a_new_article_listed_before_a_stored_one_is_filtered() {
    let mut world = world();
    let rule = world.rule("beta");
    world.fetch("Notes", &[item("a", "Stable")]);
    world.fetch("Notes", &[item("b", "Beta"), item("a", "Stable")]);
    assert_eq!(filtered(&world.conn, rule), [world.article("Beta")]);
}

#[test]
fn a_new_article_is_matched_with_the_name_its_first_fetch_stored() {
    let mut world = world();
    let rule = world.rule("site:grafana");
    world.fetch("Grafana Labs", &[item("a", "One")]);
    assert_eq!(filtered(&world.conn, rule), [world.article("One")]);
}

#[test]
fn a_new_article_is_matched_with_the_opml_name_not_the_feeds_title() {
    let mut world = world();
    world.feed = opml_feed(&world.conn, world.alice, "My Forge");
    let fixed = world.rule("site:\"my forge\"");
    let fetched_title = world.rule("site:upstream");
    world.fetch("Upstream", &[item("a", "One")]);
    assert_eq!(filtered(&world.conn, fixed), [world.article("One")]);
    assert!(filtered(&world.conn, fetched_title).is_empty());
}

#[test]
fn a_fetch_does_not_match_the_articles_stored_before_it_again() {
    let mut world = world();
    let rule = world.rule("beta");
    world.fetch("Notes", &[item("a", "Beta one")]);
    world
        .conn
        .execute("DELETE FROM filtered_articles", [])
        .unwrap();
    world.fetch("Notes", &[item("a", "Beta one"), item("b", "Beta two")]);
    assert_eq!(filtered(&world.conn, rule), [world.article("Beta two")]);
}

#[test]
fn a_renamed_site_is_matched_again_by_its_new_name() {
    let mut world = world();
    world.fetch("Alpha", &[item("a", "One"), item("b", "Two")]);
    let alpha = world.rule("site:alpha");
    let beta = world.rule("site:beta");
    let not_alpha = world.rule("-site:alpha");
    let field_less = world.rule("beta");
    let both = vec![world.article("One"), world.article("Two")];
    world.fetch("Beta", &[]);
    assert!(filtered(&world.conn, alpha).is_empty());
    assert_eq!(filtered(&world.conn, beta), both);
    assert_eq!(filtered(&world.conn, not_alpha), both);
    assert_eq!(filtered(&world.conn, field_less), both);
}

#[test]
fn a_rename_keeps_the_matches_that_come_from_the_title() {
    let mut world = world();
    world.fetch("Alpha", &[item("a", "About alpha")]);
    let rule = world.rule("alpha");
    world.fetch("Gamma", &[]);
    assert_eq!(filtered(&world.conn, rule), [world.article("About alpha")]);
}

#[test]
fn a_rename_matches_only_that_sites_articles_again() {
    let mut world = world();
    world.fetch("Alpha", &[item("a", "One")]);
    let other = opml_feed(&world.conn, world.alice, "Alpha mirror");
    let items = [item("a", "Two")];
    ingest(&mut world.conn, other, &fetched("Alpha", &items));
    let rule = world.rule("site:alpha");
    world.fetch("Gamma", &[]);
    assert_eq!(
        filtered(&world.conn, rule),
        [id_of(&world.conn, other, "Two")]
    );
}

#[test]
fn a_rename_and_new_articles_in_one_fetch_leave_exactly_the_right_matches() {
    let mut world = world();
    world.fetch("Alpha", &[item("a", "One")]);
    let alpha = world.rule("site:alpha");
    let beta = world.rule("site:beta");
    let not_alpha = world.rule("-site:alpha");
    world.fetch("Beta", &[item("a", "One"), item("b", "Two")]);
    let both = vec![world.article("One"), world.article("Two")];
    assert!(filtered(&world.conn, alpha).is_empty());
    assert_eq!(filtered(&world.conn, beta), both);
    assert_eq!(filtered(&world.conn, not_alpha), both);
}

fn changes_of_a_new_etag(rules: &[&str]) -> u64 {
    let mut world = world();
    let items = [item("a", "One")];
    world.fetch("Alpha", &items);
    for raw in rules {
        world.rule(raw);
    }
    let before = world.conn.total_changes();
    let again = Fetch {
        etag: Some("\"v2\""),
        ..fetched("Alpha", &items)
    };
    ingest(&mut world.conn, world.feed, &again);
    world.conn.total_changes() - before
}

#[test]
fn a_fetch_that_changes_only_the_etag_writes_no_matches() {
    let with_rules = changes_of_a_new_etag(&["site:alpha", "one", "-site:beta"]);
    assert_eq!(with_rules, changes_of_a_new_etag(&[]));
}

#[test]
fn a_stored_rule_that_no_longer_parses_is_skipped_and_can_be_deleted() {
    let mut world = world();
    world
        .conn
        .execute(
            "INSERT INTO filter_rules (user_id, query) VALUES (?1, '\"open')",
            [world.alice],
        )
        .unwrap();
    let beta = world.rule("beta");
    world.fetch("Notes", &[item("a", "Beta")]);
    assert_eq!(filtered(&world.conn, beta), [world.article("Beta")]);
    let listed = list(&world.conn, world.alice).unwrap();
    assert_eq!(queries(&listed), [("beta", 1), ("\"open", 0)]);
    let deleted = delete(&mut world.conn, world.alice, listed[1].id).unwrap();
    assert_eq!(deleted.as_deref(), Some("\"open"));
}

fn try_save_full_text(world: &mut World, article_id: i64, content: &str) -> rusqlite::Result<bool> {
    let new = NewFullText {
        user_id: world.alice,
        article_id,
        content,
        text: &searchable_text(content),
        fetched_at: NOW,
    };
    full_texts::save(&mut world.conn, &new)
}

fn save_full_text(world: &mut World, article_id: i64, content: &str) {
    assert!(try_save_full_text(world, article_id, content).unwrap());
}

fn has_full_text(world: &World, article_id: i64) -> bool {
    full_texts::find(&world.conn, world.alice, article_id)
        .unwrap()
        .is_some()
}

struct FullTextCase {
    world: World,
    feed_word: i64,
    page_word: i64,
    edited: i64,
    other: i64,
}

fn full_text_case() -> FullTextCase {
    let mut world = world();
    let items = [
        Item {
            key: "a",
            title: "One",
            body: "<p>summary</p>",
        },
        Item {
            key: "b",
            title: "Two",
            body: "<p>summary</p>",
        },
    ];
    world.fetch("Notes", &items);
    let feed_word = world.rule("content:summary");
    let page_word = world.rule("content:sponsored");
    let edited = world.article("One");
    let other = world.article("Two");
    FullTextCase {
        world,
        feed_word,
        page_word,
        edited,
        other,
    }
}

#[test]
fn a_saved_full_text_replaces_the_matches_of_that_article_only() {
    let mut case = full_text_case();
    save_full_text(&mut case.world, case.edited, "<p>sponsored story</p>");
    let conn = &case.world.conn;
    assert_eq!(filtered(conn, case.feed_word), [case.other]);
    assert_eq!(filtered(conn, case.page_word), [case.edited]);
}

#[test]
fn a_removed_full_text_brings_back_the_matches_of_the_feeds_content() {
    let mut case = full_text_case();
    save_full_text(&mut case.world, case.edited, "<p>sponsored story</p>");
    assert!(full_texts::delete(&mut case.world.conn, case.world.alice, case.edited).unwrap());
    let conn = &case.world.conn;
    assert_eq!(filtered(conn, case.feed_word), [case.edited, case.other]);
    assert!(filtered(conn, case.page_word).is_empty());
}

#[test]
fn a_full_text_is_not_saved_when_its_matches_cannot_be() {
    let mut case = full_text_case();
    refuse_matches(&case.world.conn);
    let saved = try_save_full_text(&mut case.world, case.edited, "<p>sponsored story</p>");
    assert!(saved.is_err());
    assert!(!has_full_text(&case.world, case.edited));
}

#[test]
fn a_full_text_is_not_removed_when_its_matches_cannot_be_rebuilt() {
    let mut case = full_text_case();
    save_full_text(&mut case.world, case.edited, "<p>sponsored story</p>");
    refuse_matches(&case.world.conn);
    let removed = full_texts::delete(&mut case.world.conn, case.world.alice, case.edited);
    assert!(removed.is_err());
    assert!(has_full_text(&case.world, case.edited));
}

#[test]
fn unsubscribing_removes_the_matches_and_keeps_the_rules() {
    let mut world = releases();
    world.rule("beta");
    assert!(unsubscribe(&world.conn, world.alice, world.feed.id).unwrap());
    assert_eq!(match_count(&world.conn), 0);
    let listed = list(&world.conn, world.alice).unwrap();
    assert_eq!(queries(&listed), [("beta", 0)]);
}

#[test]
fn a_site_subscribed_again_is_filtered_again() {
    let mut world = releases();
    let rule = world.rule("beta");
    unsubscribe(&world.conn, world.alice, world.feed.id).unwrap();
    world.feed = new_feed(&world.conn, world.alice, URL);
    world.fetch("Release Notes", &[item("a", "Grafana Beta")]);
    assert_eq!(filtered(&world.conn, rule), [world.article("Grafana Beta")]);
}

#[test]
fn deleting_a_user_removes_their_rules_and_matches() {
    let mut world = releases();
    world.rule("beta");
    world
        .conn
        .execute("DELETE FROM users WHERE id = ?1", [world.alice])
        .unwrap();
    assert_eq!(number(&world.conn, "SELECT count(*) FROM filter_rules"), 0);
    assert_eq!(match_count(&world.conn), 0);
}

const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const STEPS: usize = 250;
const WORDS: [&str; 5] = ["alpha", "beta", "gamma", "delta", "feed"];
const RULES: [&str; 12] = [
    "alpha",
    "title:beta",
    "site:gamma",
    "content:delta",
    "-site:alpha",
    "-beta",
    "alpha beta",
    "gamma OR title:delta",
    "site:alpha -content:beta",
    "\"alpha beta\"",
    "site:feed OR content:gamma",
    "-title:alpha -content:delta",
];

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }

    fn word(&mut self) -> &'static str {
        WORDS[self.below(WORDS.len())]
    }

    fn words(&mut self) -> String {
        format!("{} {}", self.word(), self.word())
    }
}

struct Model {
    world: World,
    feeds: Vec<(i64, Feed<'static>)>,
    random: Random,
    keys: usize,
}

impl Model {
    fn new() -> Model {
        let world = world();
        let fixed = opml_feed(&world.conn, world.alice, "alpha mirror");
        let bobs = new_feed(&world.conn, world.bob, URL);
        let feeds = vec![
            (world.alice, world.feed),
            (world.alice, fixed),
            (world.bob, bobs),
        ];
        Model {
            world,
            feeds,
            random: Random(SEED),
            keys: 0,
        }
    }

    fn user(&mut self) -> i64 {
        [self.world.alice, self.world.bob][self.random.below(2)]
    }

    fn step(&mut self) {
        match self.random.below(6) {
            0 => self.add_rule(),
            1 => self.delete_rule(),
            2 => self.fetch(1),
            3 => self.fetch(0),
            4 => self.save_full_text(),
            _ => self.remove_full_text(),
        }
    }

    fn add_rule(&mut self) {
        let user = self.user();
        let raw = RULES[self.random.below(RULES.len())];
        add(&mut self.world.conn, user, raw).unwrap();
    }

    fn delete_rule(&mut self) {
        let user = self.user();
        let rules = list(&self.world.conn, user).unwrap();
        if let Some(rule) = rules.get(self.random.below(rules.len().max(1))) {
            delete(&mut self.world.conn, user, rule.id).unwrap();
        }
    }

    fn fetch(&mut self, at_least: usize) {
        let feed = self.feeds[self.random.below(self.feeds.len())].1;
        let channel = self.random.words();
        let new = at_least + self.random.below(3) * at_least;
        let written: Vec<(String, String, String)> = (0..new)
            .map(|_| {
                self.keys += 1;
                let title = format!("{} {}", self.keys, self.random.word());
                (self.keys.to_string(), title, self.random.words())
            })
            .collect();
        let items: Vec<Item> = written
            .iter()
            .map(|(key, title, body)| Item { key, title, body })
            .collect();
        ingest(&mut self.world.conn, feed, &fetched(&channel, &items));
    }

    fn some_article(&mut self) -> Option<(i64, i64)> {
        let sql = "SELECT f.user_id, a.id FROM articles a JOIN feeds f ON f.id = a.feed_id ORDER BY a.id LIMIT 1 OFFSET ?1";
        let total = number(&self.world.conn, "SELECT count(*) FROM articles") as usize;
        let offset = self.random.below(total.max(1)) as i64;
        self.world
            .conn
            .query_row(sql, [offset], |row| Ok((row.get(0)?, row.get(1)?)))
            .ok()
    }

    fn save_full_text(&mut self) {
        let Some((user_id, article_id)) = self.some_article() else {
            return;
        };
        let content = self.random.words();
        let new = NewFullText {
            user_id,
            article_id,
            content: &content,
            text: &content,
            fetched_at: NOW,
        };
        full_texts::save(&mut self.world.conn, &new).unwrap();
    }

    fn remove_full_text(&mut self) {
        if let Some((user, article)) = self.some_article() {
            full_texts::delete(&mut self.world.conn, user, article).unwrap();
        }
    }

    fn assert_matches_equal_search(&self, step: usize) -> usize {
        let conn = &self.world.conn;
        let mut total = 0;
        for user in [self.world.alice, self.world.bob] {
            for rule in list(conn, user).unwrap() {
                let query = parse(&rule.query, 0).unwrap();
                let mut searched: Vec<i64> = found(conn, user, &query)
                    .unwrap()
                    .iter()
                    .map(|article| article.id)
                    .collect();
                searched.sort_unstable();
                assert_eq!(
                    filtered(conn, rule.id),
                    searched,
                    "step {step}, rule {}",
                    rule.query
                );
                total += searched.len();
            }
        }
        assert_eq!(match_count(conn), total as i64, "step {step}");
        total
    }
}

#[test]
fn stored_matches_equal_search_after_any_order_of_changes() {
    let mut model = Model::new();
    let mut compared = 0;
    for step in 0..STEPS {
        model.step();
        compared += model.assert_matches_equal_search(step);
    }
    assert!(compared > STEPS, "{compared}");
}
