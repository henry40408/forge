use super::own::OwnSearch;
use super::{
    CACHE, Filter, LISTS, NO_REPLY, OUTCOMES, OWN_DOMAIN, PAGE, Page, Row, StoredReason,
    TOO_MANY_QUESTIONS, UNREGISTERED, UPSTREAM, Viewable,
};
use crate::logs::Outcome;
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};

pub(super) type Devices = HashMap<i64, String>;

pub(super) const WANTED: usize = PAGE + 1;

struct Search {
    names: HashSet<i64>,
    devices: HashSet<i64>,
    ip: Option<String>,
}

struct Walk<'a> {
    devices: &'a Devices,
    search: Search,
    outcome: Option<Outcome>,
    before: i64,
}

pub fn page(conn: &Connection, who: &Viewable, filter: &Filter) -> rusqlite::Result<Page> {
    let devices = allowed_devices(conn, who)?;
    let mut ids = page_ids(conn, &devices, filter)?;
    let has_more = ids.len() > PAGE;
    ids.truncate(PAGE);
    let rows = rows(conn, &devices, &ids)?;
    Ok(Page { rows, has_more })
}

pub(super) fn allowed_devices(conn: &Connection, who: &Viewable) -> rusqlite::Result<Devices> {
    let mut statement = conn.prepare("SELECT id, name FROM devices WHERE user_id = ?1")?;
    let mut devices = statement
        .query_map([who.user_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Devices>>()?;
    if who.is_admin {
        devices.insert(UNREGISTERED, String::new());
    }
    Ok(devices)
}

fn page_ids(conn: &Connection, devices: &Devices, filter: &Filter) -> rusqlite::Result<Vec<i64>> {
    let before = filter.before.unwrap_or(i64::MAX);
    let text = filter.text.trim().to_lowercase();
    if text.is_empty() {
        return newest_ids(conn, devices.keys(), filter.outcome, before);
    }
    if !devices.contains_key(&UNREGISTERED) {
        let own = OwnSearch {
            devices,
            text: &text,
            outcome: filter.outcome,
            before,
        };
        return own.ids(conn);
    }
    let search = search(conn, devices, &text)?;
    if search.names.is_empty() && search.ip.is_none() {
        return newest_ids(conn, search.devices.iter(), filter.outcome, before);
    }
    let walk = Walk {
        devices,
        search,
        outcome: filter.outcome,
        before,
    };
    walk.ids(conn)
}

fn newest_ids<'a>(
    conn: &Connection,
    devices: impl Iterator<Item = &'a i64>,
    outcome: Option<Outcome>,
    before: i64,
) -> rusqlite::Result<Vec<i64>> {
    let mut statement = conn.prepare(
        "SELECT id FROM logs WHERE device_id = ?1 AND result = ?2 AND id < ?3
         ORDER BY id DESC LIMIT ?4",
    )?;
    let mut ids: Vec<i64> = Vec::new();
    for device in devices {
        for result in results(outcome) {
            let values = params![device, result as i64, before, WANTED as i64];
            for id in statement.query_map(values, |row| row.get(0))? {
                ids.push(id?);
            }
        }
    }
    ids.sort_unstable_by(|left, right| right.cmp(left));
    ids.truncate(WANTED);
    Ok(ids)
}

pub(super) fn results(outcome: Option<Outcome>) -> impl Iterator<Item = Outcome> {
    OUTCOMES
        .into_iter()
        .filter(move |each| outcome.is_none_or(|wanted| wanted == *each))
}

pub(super) fn name_contains(name: &str, text: &str) -> bool {
    name.to_lowercase().contains(text)
}

fn search(conn: &Connection, devices: &Devices, text: &str) -> rusqlite::Result<Search> {
    let names = conn
        .prepare("SELECT id FROM log_names WHERE instr(name, ?1) > 0")?
        .query_map([text], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let matched = devices
        .iter()
        .filter(|(id, name)| **id != UNREGISTERED && name_contains(name, text))
        .map(|(id, _)| *id)
        .collect();
    let ip = may_be_in_ip(text).then(|| text.to_owned());
    Ok(Search {
        names,
        devices: matched,
        ip,
    })
}

fn may_be_in_ip(text: &str) -> bool {
    if text.contains(':') {
        return text
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '.' || c == ':');
    }
    text.contains('.') && text.chars().all(|c| c.is_ascii_digit() || c == '.')
}

impl Walk<'_> {
    fn ids(&self, conn: &Connection) -> rusqlite::Result<Vec<i64>> {
        let mut statement = conn.prepare(
            "SELECT id, device_id, ip, name_id, result FROM logs WHERE id < ?1 ORDER BY id DESC",
        )?;
        let mut rows = statement.query([self.before])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            if !self.matches(row)? {
                continue;
            }
            ids.push(row.get(0)?);
            if ids.len() == WANTED {
                break;
            }
        }
        Ok(ids)
    }

    fn matches(&self, row: &rusqlite::Row) -> rusqlite::Result<bool> {
        let device: i64 = row.get(1)?;
        let result: i64 = row.get(4)?;
        let other_result = self.outcome.is_some_and(|wanted| wanted as i64 != result);
        if other_result || !self.devices.contains_key(&device) {
            return Ok(false);
        }
        if self.search.devices.contains(&device) || self.search.names.contains(&row.get(3)?) {
            return Ok(true);
        }
        let Some(wanted) = &self.search.ip else {
            return Ok(false);
        };
        let ip = row.get_ref(2)?.as_str_or_null()?;
        Ok(ip.is_some_and(|ip| ip.contains(wanted)))
    }
}

fn rows(conn: &Connection, devices: &Devices, ids: &[i64]) -> rusqlite::Result<Vec<Row>> {
    let mut statement = conn.prepare(
        "SELECT logs.at, logs.device_id, logs.ip, log_names.name, logs.result,
                log_reasons.kind, log_reasons.text
         FROM logs
         JOIN log_names ON log_names.id = logs.name_id
         LEFT JOIN log_reasons ON log_reasons.id = logs.reason_id
         WHERE logs.id = ?1",
    )?;
    ids.iter()
        .map(|id| statement.query_row([id], |row| stored_row(row, devices, *id)))
        .collect()
}

fn stored_row(row: &rusqlite::Row, devices: &Devices, id: i64) -> rusqlite::Result<Row> {
    let device_id: i64 = row.get(1)?;
    let ip: Option<String> = row.get(2)?;
    Ok(Row {
        id,
        at: row.get(0)?,
        device: ip.unwrap_or_else(|| devices.get(&device_id).cloned().unwrap_or_default()),
        name: row.get(3)?,
        outcome: outcome(row.get(4)?),
        reason: reason(row.get(5)?, row.get(6)?),
    })
}

fn outcome(result: i64) -> Outcome {
    OUTCOMES
        .into_iter()
        .find(|outcome| *outcome as i64 == result)
        .unwrap_or(Outcome::Failed)
}

fn reason(kind: Option<i64>, text: Option<String>) -> Option<StoredReason> {
    let text = text.unwrap_or_default();
    match kind? {
        OWN_DOMAIN => Some(StoredReason::OwnDomain(text)),
        LISTS => Some(StoredReason::Lists(
            text.split('\n').map(str::to_owned).collect(),
        )),
        NO_REPLY => Some(StoredReason::NoReply),
        TOO_MANY_QUESTIONS => Some(StoredReason::TooManyQuestions),
        CACHE => Some(StoredReason::Cache),
        UPSTREAM => Some(StoredReason::Upstream),
        _ => None,
    }
}
