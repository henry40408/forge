use super::{CACHE, LISTS, NO_REPLY, OWN_DOMAIN, TOO_MANY_QUESTIONS, UNREGISTERED, UPSTREAM};
use crate::dns::resolve::Source;
use crate::logs::{Entry, Reason};
use rusqlite::{Connection, Statement, params};
use std::collections::HashMap;

struct Inserter<'a> {
    add_name: Statement<'a>,
    find_name: Statement<'a>,
    add_reason: Statement<'a>,
    find_reason: Statement<'a>,
    add_row: Statement<'a>,
    answered_ids: HashMap<i64, i64>,
}

pub fn insert(conn: &mut Connection, entries: &[Entry], max_rows: i64) -> rusqlite::Result<()> {
    let transaction = conn.transaction()?;
    let mut inserter = Inserter::new(&transaction)?;
    for entry in entries {
        inserter.insert(entry)?;
    }
    drop(inserter);
    transaction.execute(
        "DELETE FROM logs WHERE id <= (SELECT max(id) FROM logs) - ?1",
        [max_rows],
    )?;
    transaction.commit()
}

impl<'a> Inserter<'a> {
    fn new(conn: &'a Connection) -> rusqlite::Result<Self> {
        Ok(Inserter {
            add_name: conn
                .prepare("INSERT INTO log_names (name) VALUES (?1) ON CONFLICT DO NOTHING")?,
            find_name: conn.prepare("SELECT id FROM log_names WHERE name = ?1")?,
            add_reason: conn.prepare(
                "INSERT INTO log_reasons (kind, text) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            )?,
            find_reason: conn
                .prepare("SELECT id FROM log_reasons WHERE kind = ?1 AND text = ?2")?,
            add_row: conn.prepare(
                "INSERT INTO logs (at, device_id, ip, name_id, result, reason_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?,
            answered_ids: HashMap::new(),
        })
    }

    fn insert(&mut self, entry: &Entry) -> rusqlite::Result<()> {
        let (device_id, ip) = match entry.source {
            Source::Device(id) => (id, None),
            Source::Unregistered(ip) => (UNREGISTERED, Some(ip.to_string())),
        };
        let name_id = self.name_id(&entry.name.to_string())?;
        let reason_id = entry
            .reason
            .as_ref()
            .map(|reason| self.reason_id(reason))
            .transpose()?;
        self.add_row.execute(params![
            entry.at,
            device_id,
            ip,
            name_id,
            entry.outcome as i64,
            reason_id
        ])?;
        Ok(())
    }

    fn name_id(&mut self, name: &str) -> rusqlite::Result<i64> {
        self.add_name.execute([name])?;
        self.find_name.query_row([name], |row| row.get(0))
    }

    fn reason_id(&mut self, reason: &Reason) -> rusqlite::Result<i64> {
        let (kind, text) = stored_form(reason);
        if let Some(id) = self.answered_ids.get(&kind) {
            return Ok(*id);
        }
        let id = self.add_and_find_reason(kind, &text)?;
        if matches!(reason, Reason::Cache | Reason::Upstream) {
            self.answered_ids.insert(kind, id);
        }
        Ok(id)
    }

    fn add_and_find_reason(&mut self, kind: i64, text: &str) -> rusqlite::Result<i64> {
        self.add_reason.execute(params![kind, text])?;
        self.find_reason
            .query_row(params![kind, text], |row| row.get(0))
    }
}

fn stored_form(reason: &Reason) -> (i64, String) {
    match reason {
        Reason::OwnDomain(name) => (OWN_DOMAIN, name.to_string()),
        Reason::Lists(names) => {
            let names: Vec<&str> = names.iter().map(|name| &**name).collect();
            (LISTS, names.join("\n"))
        }
        Reason::NoReply => (NO_REPLY, String::new()),
        Reason::TooManyQuestions => (TOO_MANY_QUESTIONS, String::new()),
        Reason::Cache => (CACHE, String::new()),
        Reason::Upstream => (UPSTREAM, String::new()),
    }
}
