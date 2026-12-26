use rusqlite::{Connection, params};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NtfyLogin {
    #[default]
    None,
    Token(String),
    Password {
        user: String,
        password: String,
    },
}

type LoginColumns<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>);

impl NtfyLogin {
    fn from_columns(token: Option<String>, user: Option<String>, password: Option<String>) -> Self {
        if let (Some(user), Some(password)) = (user, password) {
            return NtfyLogin::Password { user, password };
        }
        token.map_or(NtfyLogin::None, NtfyLogin::Token)
    }

    fn columns(&self) -> LoginColumns<'_> {
        match self {
            NtfyLogin::None => (None, None, None),
            NtfyLogin::Token(token) => (Some(token), None, None),
            NtfyLogin::Password { user, password } => (None, Some(user), Some(password)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub base_url: Option<String>,
    pub ntfy_url: Option<String>,
    pub ntfy_login: NtfyLogin,
    pub pushover_token: Option<String>,
}

pub fn load(conn: &Connection) -> rusqlite::Result<Settings> {
    conn.query_row(
        "SELECT base_url, ntfy_url, ntfy_token, ntfy_user, ntfy_password, pushover_token \
         FROM settings WHERE id = 1",
        [],
        |row| {
            Ok(Settings {
                base_url: row.get(0)?,
                ntfy_url: row.get(1)?,
                ntfy_login: NtfyLogin::from_columns(row.get(2)?, row.get(3)?, row.get(4)?),
                pushover_token: row.get(5)?,
            })
        },
    )
}

pub fn save(conn: &Connection, settings: &Settings) -> rusqlite::Result<()> {
    let (token, user, password) = settings.ntfy_login.columns();
    conn.execute(
        "UPDATE settings SET base_url = ?1, ntfy_url = ?2, ntfy_token = ?3, ntfy_user = ?4, \
         ntfy_password = ?5, pushover_token = ?6 WHERE id = 1",
        params![
            settings.base_url,
            settings.ntfy_url,
            token,
            user,
            password,
            settings.pushover_token
        ],
    )?;
    Ok(())
}
