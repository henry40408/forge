mod common;

use common::{Server, status};
use std::io::{ErrorKind, Read, Write};
use std::time::Duration;

const CONNECTIONS: usize = 256;
const STILL_WAITING: Duration = Duration::from_secs(1);
const REQUEST: &str = "GET /login HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";

#[test]
fn the_web_port_serves_256_connections_at_once() {
    let server = Server::start("connection-limit");
    let mut open: Vec<_> = (0..CONNECTIONS).map(|_| server.connect()).collect();
    let mut extra = server.connect();
    extra.write_all(REQUEST.as_bytes()).expect("send request");
    extra
        .set_read_timeout(Some(STILL_WAITING))
        .expect("set read timeout");
    let mut first = [0_u8];
    let waiting = extra.read(&mut first).expect_err("connection 257 waits");
    assert!(matches!(
        waiting.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
    drop(open.pop());
    extra.set_read_timeout(None).expect("set read timeout");
    let mut response = Vec::new();
    extra.read_to_end(&mut response).expect("read response");
    assert!(status(&response).contains("200"), "{}", status(&response));
}
