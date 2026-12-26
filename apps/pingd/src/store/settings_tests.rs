use super::settings::{self, Settings};
use super::support_tests::open;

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
        ntfy_token: Some("ntfy-token".to_owned()),
        pushover_token: Some("pushover-token".to_owned()),
    };
    settings::save(&conn, &all).unwrap();
    assert_eq!(settings::load(&conn).unwrap(), all);
    let fewer = Settings {
        ntfy_token: None,
        ..all
    };
    settings::save(&conn, &fewer).unwrap();
    assert_eq!(settings::load(&conn).unwrap(), fewer);
}
