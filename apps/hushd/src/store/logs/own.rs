use super::page::{Devices, WANTED, name_contains, results};
use crate::logs::Outcome;
use rusqlite::{Connection, Rows, params};
use std::collections::BinaryHeap;

const NEWEST_FIRST: &str = "SELECT logs.id, instr(log_names.name, ?4) > 0
     FROM logs CROSS JOIN log_names ON log_names.id = logs.name_id
     WHERE logs.device_id = ?1 AND logs.result = ?2 AND logs.id < ?3
     ORDER BY logs.id DESC";

pub(super) struct OwnSearch<'a> {
    pub devices: &'a Devices,
    pub text: &'a str,
    pub outcome: Option<Outcome>,
    pub before: i64,
}

struct Cursor<'a> {
    rows: Rows<'a>,
    device_matches: bool,
}

impl Cursor<'_> {
    fn next(&mut self) -> rusqlite::Result<Option<(i64, bool)>> {
        let Some(row) = self.rows.next()? else {
            return Ok(None);
        };
        let matches = self.device_matches || row.get(1)?;
        Ok(Some((row.get(0)?, matches)))
    }
}

impl OwnSearch<'_> {
    pub fn ids(&self, conn: &Connection) -> rusqlite::Result<Vec<i64>> {
        let streams: Vec<(i64, Outcome)> = self
            .devices
            .keys()
            .flat_map(|device| results(self.outcome).map(|result| (*device, result)))
            .collect();
        let mut statements = streams
            .iter()
            .map(|_| conn.prepare(NEWEST_FIRST))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut cursors = Vec::new();
        for (statement, (device, result)) in statements.iter_mut().zip(streams) {
            let values = params![device, result as i64, self.before, self.text];
            cursors.push(Cursor {
                rows: statement.query(values)?,
                device_matches: self.device_matches(device),
            });
        }
        newest_matches(&mut cursors)
    }

    fn device_matches(&self, device: i64) -> bool {
        self.devices
            .get(&device)
            .is_some_and(|name| name_contains(name, self.text))
    }
}

fn newest_matches(cursors: &mut [Cursor]) -> rusqlite::Result<Vec<i64>> {
    let mut heads = BinaryHeap::new();
    for (index, cursor) in cursors.iter_mut().enumerate() {
        heads.extend(cursor.next()?.map(|(id, matches)| (id, matches, index)));
    }
    let mut ids = Vec::new();
    while let Some((id, matches, index)) = heads.pop() {
        if matches {
            ids.push(id);
        }
        if ids.len() == WANTED {
            break;
        }
        let next = cursors[index].next()?;
        heads.extend(next.map(|(id, matches)| (id, matches, index)));
    }
    Ok(ids)
}
