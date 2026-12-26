use rusqlite::{Connection, params};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub base_url: Option<String>,
    pub ntfy_url: Option<String>,
    pub ntfy_token: Option<String>,
    pub pushover_token: Option<String>,
}

pub fn load(conn: &Connection) -> rusqlite::Result<Settings> {
    conn.query_row(
        "SELECT base_url, ntfy_url, ntfy_token, pushover_token FROM settings WHERE id = 1",
        [],
        |row| {
            Ok(Settings {
                base_url: row.get(0)?,
                ntfy_url: row.get(1)?,
                ntfy_token: row.get(2)?,
                pushover_token: row.get(3)?,
            })
        },
    )
}

pub fn save(conn: &Connection, settings: &Settings) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE settings SET base_url = ?1, ntfy_url = ?2, ntfy_token = ?3, pushover_token = ?4 \
         WHERE id = 1",
        params![
            settings.base_url,
            settings.ntfy_url,
            settings.ntfy_token,
            settings.pushover_token
        ],
    )?;
    Ok(())
}
