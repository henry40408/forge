use crate::dns::name::Name;
use crate::lists::parse::Action;
use rusqlite::{Connection, params};

pub const MAX_DOMAINS: i64 = 10_000;

const ALLOW: &str = "allow";
const BLOCK: &str = "block";

pub fn all(conn: &Connection) -> rusqlite::Result<Vec<(Name, Action)>> {
    let mut statement = conn.prepare("SELECT domain, action FROM domain_rules ORDER BY domain")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.filter_map(|row| row.map(rule).transpose()).collect()
}

fn rule((domain, action): (String, String)) -> Option<(Name, Action)> {
    let action = match action.as_str() {
        ALLOW => Action::Allow,
        _ => Action::Block,
    };
    Some((Name::from_text(&domain).ok()?, action))
}

pub fn set(conn: &mut Connection, domain: &Name, action: Action) -> rusqlite::Result<bool> {
    let domain = domain.to_string();
    let transaction = conn.transaction()?;
    if is_full(&transaction, &domain)? {
        return Ok(false);
    }
    let action = match action {
        Action::Allow => ALLOW,
        Action::Block => BLOCK,
    };
    transaction.execute(
        "INSERT INTO domain_rules (domain, action) VALUES (?1, ?2)
         ON CONFLICT (domain) DO UPDATE SET action = excluded.action",
        params![domain, action],
    )?;
    transaction.commit()?;
    Ok(true)
}

fn is_full(conn: &Connection, new_domain: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM domain_rules WHERE domain = ?1)
         AND (SELECT count(*) FROM domain_rules) >= ?2",
        params![new_domain, MAX_DOMAINS],
        |row| row.get(0),
    )
}

pub fn delete(conn: &Connection, domain: &Name) -> rusqlite::Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM domain_rules WHERE domain = ?1",
        [domain.to_string()],
    )?;
    Ok(deleted > 0)
}
