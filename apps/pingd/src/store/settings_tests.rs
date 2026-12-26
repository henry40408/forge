use super::settings::{self, NtfyLogin, Settings};
use super::support_tests::open;
use rusqlite::Connection;

#[test]
fn a_new_database_has_no_settings() {
    assert_eq!(settings::load(&open()).unwrap(), Settings::default());
}

#[test]
fn saved_settings_are_loaded_and_replace_the_old_ones() {
    let conn = open();
    let all = Settings {
        base_url: Some("https://ping.example".to_owned()),
        ntfy_url: Some("http://ntfy.lan:8080".to_owned()),
        ntfy_login: NtfyLogin::Token("ntfy-token".to_owned()),
        pushover_token: Some("pushover-token".to_owned()),
    };
    settings::save(&conn, &all).unwrap();
    assert_eq!(settings::load(&conn).unwrap(), all);
    let fewer = Settings {
        ntfy_login: NtfyLogin::None,
        ..all
    };
    settings::save(&conn, &fewer).unwrap();
    assert_eq!(settings::load(&conn).unwrap(), fewer);
}

type Columns = [Option<String>; 3];

fn columns(conn: &Connection) -> Columns {
    conn.query_row(
        "SELECT ntfy_token, ntfy_user, ntfy_password FROM settings",
        [],
        |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
    )
    .unwrap()
}

fn stored(token: Option<&str>, user: Option<&str>, password: Option<&str>) -> Columns {
    [token, user, password].map(|value| value.map(str::to_owned))
}

fn password(user: &str, password: &str) -> NtfyLogin {
    NtfyLogin::Password {
        user: user.to_owned(),
        password: password.to_owned(),
    }
}

#[test]
fn every_change_of_sign_in_leaves_nothing_of_the_old_one() {
    let logins = [
        (NtfyLogin::None, stored(None, None, None)),
        (
            NtfyLogin::Token("a".to_owned()),
            stored(Some("a"), None, None),
        ),
        (
            NtfyLogin::Token("b".to_owned()),
            stored(Some("b"), None, None),
        ),
        (password("u", "p"), stored(None, Some("u"), Some("p"))),
        (password("v", "q"), stored(None, Some("v"), Some("q"))),
    ];
    let conn = open();
    for (from, _) in &logins {
        for (to, wanted) in &logins {
            for login in [from, to] {
                let settings = Settings {
                    ntfy_login: login.clone(),
                    ..Settings::default()
                };
                settings::save(&conn, &settings).unwrap();
            }
            assert_eq!(&settings::load(&conn).unwrap().ntfy_login, to);
            assert_eq!(&columns(&conn), wanted, "{from:?} to {to:?}");
        }
    }
}
