mod common;

use common::{CHECK, NTFY_TOKEN, PUSHOVER_TOKEN, QUIET, Server, TOPIC, UNKNOWN, USER_KEY, status};

const LOG_TEXT: &str = "secretTextOfTheJobLog";
const NTFY_USER: &str = "secretNtfyUser";
const NTFY_PASSWORD: &str = "secretNtfyPassword";
const NTFY_BASIC: &str = "c2VjcmV0TnRmeVVzZXI6c2VjcmV0TnRmeVBhc3N3b3Jk";

fn report(server: &Server, line: &str) -> String {
    let head = format!("{line} HTTP/1.1");
    status(&server.request(&head, LOG_TEXT.as_bytes()))
}

fn send_every_kind_of_request(server: &Server) {
    let address = format!("/ping/{CHECK}");
    for path in [
        address.clone(),
        format!("{address}/start"),
        format!("{address}/fail"),
        format!("{address}/1"),
    ] {
        assert_eq!(report(server, &format!("POST {path}")), "HTTP/1.1 200 OK");
    }
    for path in [
        format!("/ping/{UNKNOWN}"),
        format!("{address}/x/y"),
        format!("{address}/256"),
    ] {
        assert_eq!(
            report(server, &format!("GET {path}")),
            "HTTP/1.1 404 Not Found"
        );
    }
    for path in [
        format!("//ping/{CHECK}"),
        format!("/PING/{CHECK}"),
        format!("/ping%2F{CHECK}"),
        format!("/x/ping/{CHECK}"),
        format!("/x/{}", CHECK.to_uppercase().replace('-', "%2D")),
        format!("/a%{CHECK}"),
        format!("/a%{}", CHECK.replace('-', "%2D")),
    ] {
        assert_eq!(
            report(server, &format!("GET {path}")),
            "HTTP/1.1 404 Not Found",
            "{path}"
        );
    }
    for method in ["HEAD", "PUT", "OPTIONS"] {
        let answer = report(server, &format!("{method} {address}"));
        assert!(answer.starts_with("HTTP/1.1 405"), "{method} {answer}");
    }
    let refused = (0..61)
        .map(|_| server.status_of(&format!("GET /ping/{QUIET}")))
        .filter(|status| status.starts_with("HTTP/1.1 429"))
        .count();
    assert_eq!(refused, 1);
    let cross = server.status_of("POST /projects");
    assert!(!cross.starts_with("HTTP/1.1 2"), "{cross}");
}

fn assert_nothing_private_is_logged(server: &mut Server) {
    server.wait_for_number("SELECT count(*) FROM channels WHERE problem IS NOT NULL", 1);
    server.signal("TERM");
    server.wait_for_exit();
    let secrets = [
        CHECK.to_owned(),
        CHECK.to_uppercase(),
        CHECK.replace('-', ""),
        CHECK.replace('-', "%2D"),
        QUIET.to_owned(),
        UNKNOWN.to_owned(),
        NTFY_TOKEN.to_owned(),
        PUSHOVER_TOKEN.to_owned(),
        TOPIC.to_owned(),
        USER_KEY.to_owned(),
        LOG_TEXT.to_owned(),
        "ping/".to_owned(),
        NTFY_USER.to_owned(),
        NTFY_PASSWORD.to_owned(),
        NTFY_BASIC.to_owned(),
    ];
    for line in server.lines() {
        for secret in &secrets {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}

#[test]
fn a_run_leaves_no_secret_in_the_process_log() {
    let mut server = Server::start("log-password");
    send_every_kind_of_request(&server);
    assert_nothing_private_is_logged(&mut server);
}

#[test]
fn a_run_leaves_no_secret_in_the_process_log_with_forward_auth() {
    let environment = [("PINGD_TRUSTED_PROXIES", "127.0.0.1")];
    let mut server = Server::start_with("log-forward", &environment);
    send_every_kind_of_request(&server);
    assert_eq!(server.status_of("GET /nothing"), "HTTP/1.1 403 Forbidden");
    assert_nothing_private_is_logged(&mut server);
}

#[test]
fn a_run_leaves_no_ntfy_password_in_the_process_log() {
    let mut server = Server::start("log-ntfy-password");
    server
        .database()
        .execute_batch(&format!(
            "UPDATE settings SET ntfy_token = NULL, ntfy_user = '{NTFY_USER}',
             ntfy_password = '{NTFY_PASSWORD}'"
        ))
        .expect("sign in with a password");
    send_every_kind_of_request(&server);
    assert_nothing_private_is_logged(&mut server);
}
