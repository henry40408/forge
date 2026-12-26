use super::page::{Devices, allowed_devices};
use super::{CACHE, OUTCOMES, Overview, UPSTREAM, Viewable};
use crate::logs::Outcome;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;

const DAY_SECONDS: i64 = 86_400;
const TOP: usize = 8;

#[derive(Default)]
struct AnsweredIds {
    cache: Option<i64>,
    upstream: Option<i64>,
}

#[derive(Default)]
struct Tally {
    queries: i64,
    blocked: i64,
    from_cache: i64,
    from_upstream: i64,
    blocked_names: HashMap<i64, i64>,
    devices: HashMap<(i64, Option<String>), i64>,
}

pub fn overview(conn: &Connection, who: &Viewable, now: i64) -> rusqlite::Result<Overview> {
    let devices = allowed_devices(conn, who)?;
    let Some(first) = first_id_since(conn, now - DAY_SECONDS)? else {
        return Ok(Overview::default());
    };
    if !has_rows_from(conn, &devices, first)? {
        return Ok(Overview::default());
    }
    let answered = answered_ids(conn)?;
    let tally = tally(conn, &devices, first, &answered)?;
    Ok(Overview {
        queries: tally.queries,
        blocked: tally.blocked,
        from_cache: tally.from_cache,
        from_upstream: tally.from_upstream,
        blocked_names: top_names(conn, tally.blocked_names)?,
        devices: top_devices(&devices, tally.devices),
    })
}

fn first_id_since(conn: &Connection, since: i64) -> rusqlite::Result<Option<i64>> {
    let (low, high): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT (SELECT min(id) FROM logs), (SELECT max(id) FROM logs)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let (Some(mut low), Some(high)) = (low, high) else {
        return Ok(None);
    };
    let mut end = high + 1;
    let mut probe = conn.prepare("SELECT id, at FROM logs WHERE id >= ?1 ORDER BY id LIMIT 1")?;
    while low < end {
        let middle = low + (end - low) / 2;
        let (id, at): (i64, i64) =
            probe.query_row([middle], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if at < since {
            low = id + 1;
        } else {
            end = middle;
        }
    }
    Ok((low <= high).then_some(low))
}

fn has_rows_from(conn: &Connection, devices: &Devices, first: i64) -> rusqlite::Result<bool> {
    let mut statement = conn
        .prepare("SELECT 1 FROM logs WHERE device_id = ?1 AND result = ?2 AND id >= ?3 LIMIT 1")?;
    for device in devices.keys() {
        for result in OUTCOMES {
            if statement.exists(params![device, result as i64, first])? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn answered_ids(conn: &Connection) -> rusqlite::Result<AnsweredIds> {
    let mut statement = conn.prepare("SELECT id, kind FROM log_reasons WHERE kind IN (?1, ?2)")?;
    let mut rows = statement.query([CACHE, UPSTREAM])?;
    let mut ids = AnsweredIds::default();
    while let Some(row) = rows.next()? {
        let id = Some(row.get(0)?);
        if row.get::<_, i64>(1)? == CACHE {
            ids.cache = id;
        } else {
            ids.upstream = id;
        }
    }
    Ok(ids)
}

fn tally(
    conn: &Connection,
    devices: &Devices,
    first: i64,
    answered: &AnsweredIds,
) -> rusqlite::Result<Tally> {
    let mut statement =
        conn.prepare("SELECT device_id, ip, name_id, result, reason_id FROM logs WHERE id >= ?1")?;
    let mut rows = statement.query([first])?;
    let mut tally = Tally::default();
    while let Some(row) = rows.next()? {
        let device: i64 = row.get(0)?;
        if !devices.contains_key(&device) {
            continue;
        }
        tally.queries += 1;
        *tally.devices.entry((device, row.get(1)?)).or_default() += 1;
        if row.get::<_, i64>(3)? == Outcome::Blocked as i64 {
            tally.blocked += 1;
            *tally.blocked_names.entry(row.get(2)?).or_default() += 1;
        }
        if let Some(reason) = row.get::<_, Option<i64>>(4)? {
            tally.from_cache += i64::from(answered.cache == Some(reason));
            tally.from_upstream += i64::from(answered.upstream == Some(reason));
        }
    }
    Ok(tally)
}

fn top_names(conn: &Connection, counts: HashMap<i64, i64>) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut counts: Vec<(i64, i64)> = counts.into_iter().collect();
    counts.sort_unstable_by_key(|(_, count)| -count);
    let lowest_shown = counts.get(TOP - 1).map_or(0, |(_, count)| *count);
    let mut statement = conn.prepare("SELECT name FROM log_names WHERE id = ?1")?;
    let mut named = Vec::new();
    for (id, count) in counts
        .into_iter()
        .take_while(|(_, count)| *count >= lowest_shown)
    {
        let name: Option<String> = statement.query_row([id], |row| row.get(0)).optional()?;
        named.extend(name.map(|name| (name, count)));
    }
    Ok(most_first(named))
}

fn top_devices(
    devices: &Devices,
    counts: HashMap<(i64, Option<String>), i64>,
) -> Vec<(String, i64)> {
    let named = counts.into_iter().map(|((id, ip), count)| {
        let name = ip.unwrap_or_else(|| devices.get(&id).cloned().unwrap_or_default());
        (name, count)
    });
    most_first(named.collect())
}

fn most_first(mut counts: Vec<(String, i64)>) -> Vec<(String, i64)> {
    counts.sort_unstable_by(|(left, left_count), (right, right_count)| {
        right_count.cmp(left_count).then_with(|| left.cmp(right))
    });
    counts.truncate(TOP);
    counts
}

pub fn last_query(conn: &Connection, device_id: i64) -> rusqlite::Result<Option<i64>> {
    let mut statement =
        conn.prepare("SELECT max(id) FROM logs WHERE device_id = ?1 AND result = ?2")?;
    let mut newest: Option<i64> = None;
    for result in OUTCOMES {
        let id = statement.query_row([device_id, result as i64], |row| row.get(0))?;
        newest = newest.max(id);
    }
    newest
        .map(|id| conn.query_row("SELECT at FROM logs WHERE id = ?1", [id], |row| row.get(0)))
        .transpose()
}
