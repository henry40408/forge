use super::candidates::{Scanner, folded_site_name, scan_sql};
use super::home::json_array;
use crate::query::{self, Query};
use rusqlite::{Connection, OptionalExtension, Params, Row, Statement, params};
use std::collections::HashMap;

pub const MAX_RULES: usize = 100;

const USER_ARTICLES_SQL: &str = scan_sql!("f.user_id = ?1");

const NEW_ARTICLES_SQL: &str = scan_sql!("f.id = ?1 AND a.id > ?3");

const FEED_ARTICLES_SQL: &str = scan_sql!("f.id = ?1");

const ONE_ARTICLE_SQL: &str = scan_sql!("a.id = ?1");

const FEED_RULES_SQL: &str = "SELECT x.id, x.query FROM feeds f JOIN filter_rules x ON x.user_id = f.user_id WHERE f.id = ?1 ORDER BY x.id";

const ARTICLE_RULES_SQL: &str = "SELECT x.id, x.query FROM articles a JOIN feeds f ON f.id = a.feed_id JOIN filter_rules x ON x.user_id = f.user_id WHERE a.id = ?1 ORDER BY x.id";

const FIND_SQL: &str = "SELECT x.id, x.query, (SELECT count(*) FROM filtered_articles m WHERE m.rule_id = x.id) FROM filter_rules x WHERE x.user_id = ?1 AND x.query = ?2";

const LIST_SQL: &str = "SELECT x.id, x.query, (SELECT count(*) FROM filtered_articles m WHERE m.rule_id = x.id) FROM filter_rules x WHERE x.user_id = ?1 ORDER BY x.id DESC";

const COUNT_SQL: &str = "SELECT count(*) FROM filter_rules WHERE user_id = ?1";

const EXISTS_SQL: &str =
    "SELECT EXISTS (SELECT 1 FROM filter_rules WHERE user_id = ?1 AND query = ?2)";

const INSERT_RULE_SQL: &str = "INSERT INTO filter_rules (user_id, query) VALUES (?1, ?2)";

const DELETE_RULE_SQL: &str =
    "DELETE FROM filter_rules WHERE id = ?1 AND user_id = ?2 RETURNING query";

const BY_ARTICLE_SQL: &str = "SELECT m.article_id, x.id, x.query FROM filtered_articles m CROSS JOIN filter_rules x ON x.id = m.rule_id WHERE x.user_id = ?1 AND m.article_id IN (SELECT value FROM json_each(?2)) ORDER BY m.article_id, x.id";

const INSERT_MATCH_SQL: &str =
    "INSERT OR IGNORE INTO filtered_articles (article_id, rule_id) VALUES (?1, ?2)";

const DELETE_ARTICLE_MATCHES_SQL: &str = "DELETE FROM filtered_articles WHERE article_id = ?1";

const DELETE_FEED_RULE_MATCHES_SQL: &str = "DELETE FROM filtered_articles WHERE rule_id = ?1 AND article_id IN (SELECT id FROM articles WHERE feed_id = ?2)";

pub struct Rule {
    pub id: i64,
    pub query: String,
}

pub struct CountedRule {
    pub id: i64,
    pub query: String,
    pub count: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    Exists,
    Full,
    NotARule,
}

struct ParsedRule {
    id: i64,
    query: Query,
}

pub fn add(conn: &mut Connection, user_id: i64, raw: &str) -> rusqlite::Result<AddOutcome> {
    let text = query::collapse(raw);
    let Some(query) = query::parse(&text, 0).ok().filter(Query::is_rule) else {
        return Ok(AddOutcome::NotARule);
    };
    let tx = conn.transaction()?;
    if tx.query_row(EXISTS_SQL, params![user_id, text], |row| row.get(0))? {
        return Ok(AddOutcome::Exists);
    }
    if count(&tx, user_id)? >= MAX_RULES {
        return Ok(AddOutcome::Full);
    }
    tx.execute(INSERT_RULE_SQL, params![user_id, text])?;
    let rule = ParsedRule {
        id: tx.last_insert_rowid(),
        query,
    };
    let rules = [rule];
    let needs_text = needs_text(&rules);
    let mut statement = tx.prepare(USER_ARTICLES_SQL)?;
    store_matches(&tx, &mut statement, params![user_id, needs_text], &rules)?;
    drop(statement);
    tx.commit()?;
    Ok(AddOutcome::Added)
}

pub fn find(conn: &Connection, user_id: i64, raw: &str) -> rusqlite::Result<Option<CountedRule>> {
    let text = query::collapse(raw);
    conn.query_row(FIND_SQL, params![user_id, text], counted_rule)
        .optional()
}

pub fn list(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<CountedRule>> {
    let mut statement = conn.prepare(LIST_SQL)?;
    let rules = statement.query_map([user_id], counted_rule)?;
    rules.collect()
}

pub fn count(conn: &Connection, user_id: i64) -> rusqlite::Result<usize> {
    conn.query_row(COUNT_SQL, [user_id], |row| row.get::<_, i64>(0))
        .map(|rules| rules as usize)
}

pub fn delete(
    conn: &mut Connection,
    user_id: i64,
    rule_id: i64,
) -> rusqlite::Result<Option<String>> {
    let tx = conn.transaction()?;
    let deleted = tx
        .query_row(DELETE_RULE_SQL, params![rule_id, user_id], |row| row.get(0))
        .optional()?;
    tx.commit()?;
    Ok(deleted)
}

pub fn by_article(
    conn: &Connection,
    user_id: i64,
    article_ids: &[i64],
) -> rusqlite::Result<HashMap<i64, Vec<Rule>>> {
    let mut statement = conn.prepare(BY_ARTICLE_SQL)?;
    let mut rows = statement.query(params![user_id, json_array(article_ids)])?;
    let mut rules: HashMap<i64, Vec<Rule>> = HashMap::new();
    while let Some(row) = rows.next()? {
        rules.entry(row.get(0)?).or_default().push(Rule {
            id: row.get(1)?,
            query: row.get(2)?,
        });
    }
    Ok(rules)
}

pub fn match_new(conn: &Connection, feed_id: i64, after_id: i64) -> rusqlite::Result<()> {
    let rules = parsed_rules(conn, FEED_RULES_SQL, feed_id)?;
    if rules.is_empty() {
        return Ok(());
    }
    let mut statement = conn.prepare(NEW_ARTICLES_SQL)?;
    let params = params![feed_id, needs_text(&rules), after_id];
    store_matches(conn, &mut statement, params, &rules)
}

pub fn match_renamed(conn: &Connection, feed_id: i64, before: &str) -> rusqlite::Result<()> {
    let after = folded_site_name(conn, feed_id)?;
    if after == before {
        return Ok(());
    }
    let mut rules = parsed_rules(conn, FEED_RULES_SQL, feed_id)?;
    rules.retain(|rule| rule.query.depends_on_site(before, &after));
    if rules.is_empty() {
        return Ok(());
    }
    for rule in &rules {
        conn.execute(DELETE_FEED_RULE_MATCHES_SQL, params![rule.id, feed_id])?;
    }
    let mut statement = conn.prepare(FEED_ARTICLES_SQL)?;
    let params = params![feed_id, needs_text(&rules)];
    store_matches(conn, &mut statement, params, &rules)
}

pub fn match_article(conn: &Connection, article_id: i64) -> rusqlite::Result<()> {
    conn.execute(DELETE_ARTICLE_MATCHES_SQL, [article_id])?;
    let rules = parsed_rules(conn, ARTICLE_RULES_SQL, article_id)?;
    if rules.is_empty() {
        return Ok(());
    }
    let mut statement = conn.prepare(ONE_ARTICLE_SQL)?;
    let params = params![article_id, needs_text(&rules)];
    store_matches(conn, &mut statement, params, &rules)
}

fn counted_rule(row: &Row) -> rusqlite::Result<CountedRule> {
    Ok(CountedRule {
        id: row.get(0)?,
        query: row.get(1)?,
        count: row.get::<_, i64>(2)? as usize,
    })
}

fn parsed_rules(conn: &Connection, sql: &str, id: i64) -> rusqlite::Result<Vec<ParsedRule>> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query([id])?;
    let mut rules = Vec::new();
    while let Some(row) = rows.next()? {
        rules.extend(parsed_rule(row.get(0)?, row.get_ref(1)?.as_str()?));
    }
    Ok(rules)
}

fn parsed_rule(id: i64, text: &str) -> Option<ParsedRule> {
    let Ok(query) = query::parse(text, 0) else {
        forge_log::log!("filter rule {id} cannot be read");
        return None;
    };
    Some(ParsedRule { id, query })
}

fn needs_text(rules: &[ParsedRule]) -> bool {
    rules.iter().any(|rule| rule.query.needs_text())
}

fn store_matches(
    conn: &Connection,
    articles: &mut Statement,
    params: impl Params,
    rules: &[ParsedRule],
) -> rusqlite::Result<()> {
    let mut insert = conn.prepare(INSERT_MATCH_SQL)?;
    let mut rows = articles.query(params)?;
    let mut scanner = Scanner::default();
    while let Some(row) = rows.next()? {
        let article = scanner.read(row)?;
        let candidate = article.candidate();
        for rule in rules.iter().filter(|rule| rule.query.matches(&candidate)) {
            insert.execute(params![article.id, rule.id])?;
        }
    }
    Ok(())
}
