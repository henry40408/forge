use rusqlite::{Connection, OptionalExtension};

pub fn delete_older(conn: &Connection, before: i64, limit: i64) -> rusqlite::Result<bool> {
    let oldest = conn
        .prepare("SELECT id, at FROM logs ORDER BY id LIMIT ?1")?
        .query_map([limit], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(i64, i64)>>>()?;
    let Some((last, _)) = oldest.iter().take_while(|(_, at)| *at < before).last() else {
        return Ok(false);
    };
    conn.execute("DELETE FROM logs WHERE id <= ?1", [last])?;
    let next: Option<i64> = conn
        .query_row("SELECT at FROM logs ORDER BY id LIMIT 1", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(next.is_some_and(|at| at < before))
}

pub fn delete_orphans(conn: &Connection, limit: i64) -> rusqlite::Result<bool> {
    let Some(device) = orphan(conn)? else {
        return Ok(false);
    };
    conn.execute(
        "DELETE FROM logs WHERE id IN (SELECT id FROM logs WHERE device_id = ?1 LIMIT ?2)",
        [device, limit],
    )?;
    Ok(orphan(conn)?.is_some())
}

fn orphan(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    let mut next = conn.prepare("SELECT min(device_id) FROM logs WHERE device_id > ?1")?;
    let mut exists = conn.prepare("SELECT 1 FROM devices WHERE id = ?1")?;
    let mut last = super::UNREGISTERED;
    while let Some(device) = next.query_row([last], |row| row.get::<_, Option<i64>>(0))? {
        if !exists.exists([device])? {
            return Ok(Some(device));
        }
        last = device;
    }
    Ok(None)
}

pub fn delete_unused_texts(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM log_names WHERE id NOT IN (SELECT name_id FROM logs);
         DELETE FROM log_reasons WHERE id NOT IN
             (SELECT reason_id FROM logs WHERE reason_id IS NOT NULL);",
    )
}
