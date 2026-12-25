mod common;

use common::{BLOCKED, Server, TOKEN, question, status};

const WRONG: &str = "wrongTokenWrongTokenXx";

fn send_every_kind_of_doh_request(server: &Server) {
    let post = |method: &str, path: &str| {
        let head = format!("{method} {path} HTTP/1.1\r\nContent-Type: application/dns-message");
        status(&server.request(&head, &question(BLOCKED)))
    };
    let valid = format!("/dns-query/{TOKEN}");
    assert_eq!(post("POST", &valid), "HTTP/1.1 200 OK");
    assert_eq!(
        post("POST", &format!("/dns-query/{WRONG}")),
        "HTTP/1.1 404 Not Found"
    );
    assert_eq!(post("POST", "/dns-query/x/y"), "HTTP/1.1 404 Not Found");
    assert!(post("PUT", &valid).starts_with("HTTP/1.1 4"));
    assert!(post("GET", &format!("{valid}?dns=!!!!")).starts_with("HTTP/1.1 4"));
}

fn assert_nothing_private_is_logged(server: &mut Server) {
    server.ask_udp(BLOCKED);
    server.signal("TERM");
    server.wait_for_exit();
    for line in server.lines() {
        for secret in [TOKEN, WRONG, "dns-query", "x/y", BLOCKED] {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}

#[test]
fn doh_requests_leave_no_token_in_the_process_log() {
    let mut server = Server::start("log-password");
    send_every_kind_of_doh_request(&server);
    assert_nothing_private_is_logged(&mut server);
}

#[test]
fn doh_requests_leave_no_token_in_the_process_log_with_forward_auth() {
    let environment = [("HUSHD_TRUSTED_PROXIES", "10.9.9.9")];
    let mut server = Server::start_with("log-forward", &environment);
    send_every_kind_of_doh_request(&server);
    let unknown = server.request("GET /nothing HTTP/1.1", &[]);
    assert_eq!(status(&unknown), "HTTP/1.1 403 Forbidden");
    assert_nothing_private_is_logged(&mut server);
}

#[test]
fn a_refused_admin_page_is_logged() {
    let environment = [("HUSHD_TRUSTED_PROXIES", "127.0.0.1")];
    let server = Server::start_with("log-not-admin", &environment);
    let response = server.request("GET /filters HTTP/1.1\r\nRemote-User: bob", &[]);
    assert_eq!(status(&response), "HTTP/1.1 404 Not Found");
    let line = server.wait_for_line("reason=not_admin");
    for wanted in ["GET", "/filters", "bob"] {
        assert!(line.contains(wanted), "{line}");
    }
}
