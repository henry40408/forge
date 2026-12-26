use crate::checks::Event;
use crate::notify::Notifier;
use crate::store::channels::{self, Service};
use crate::store::settings::{self, Settings};
use crate::store::support_tests::*;
use crate::store::{checks, deliveries};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

const TWO_DAYS: i64 = 172_800;
const PATIENCE: Duration = Duration::from_millis(1_500);

fn reported() -> (Home, i64) {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    done(&mut home.conn, check, NOW);
    deliveries::queue(&home.conn, check, &[Event::Failed], NOW).unwrap();
    (home, check)
}

fn message_time(home: &Home) -> i64 {
    waiting_events(&home.conn, Service::Ntfy)[0].2
}

#[test]
fn time_that_passes_changes_nothing() {
    let (mut home, check) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    let before = times(&home.conn, check);
    hands.pass(TWO_DAYS);
    assert_eq!(clock.settle(&mut home.conn).unwrap(), NOW + TWO_DAYS);
    assert_eq!(times(&home.conn, check), before);
    assert_eq!(message_time(&home), NOW);
}

#[test]
fn clocks_that_are_60_seconds_apart_have_not_jumped() {
    let (mut home, _) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    hands.jump(60);
    assert_eq!(clock.settle(&mut home.conn).unwrap(), NOW + 60);
    assert_eq!(message_time(&home), NOW);
}

#[test]
fn a_slow_drift_is_applied_once_it_passes_60_seconds() {
    let (mut home, _) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    hands.jump(40);
    clock.settle(&mut home.conn).unwrap();
    hands.jump(40);
    clock.settle(&mut home.conn).unwrap();
    assert_eq!(message_time(&home), NOW + 80);
}

#[test]
fn a_jump_is_applied_once_even_through_a_clone() {
    let (mut home, check) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    let copy = clock.clone();
    hands.jump(TWO_DAYS);
    let now = copy.settle(&mut home.conn).unwrap();
    assert_eq!(now, NOW + TWO_DAYS);
    assert_eq!(message_time(&home), now);
    assert_eq!(times(&home.conn, check).deadline_at, Some(now + GRACE));
    hands.pass(5);
    clock.settle(&mut home.conn).unwrap();
    assert_eq!(message_time(&home), now);
    assert_eq!(times(&home.conn, check).deadline_at, Some(now + GRACE));
}

#[test]
fn a_jump_back_is_applied_to_checks_and_messages() {
    let (mut home, check) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    hands.jump(-TWO_DAYS);
    let now = clock.settle(&mut home.conn).unwrap();
    assert_eq!(times(&home.conn, check).ended_at, Some(now));
    assert_eq!(message_time(&home), now);
}

#[test]
fn an_edit_right_after_a_jump_raises_no_alarm() {
    let (mut home, check) = reported();
    let hands = Hands::new();
    let clock = hands.clock();
    hands.jump(TWO_DAYS);
    let now = clock.settle(&mut home.conn).unwrap();
    checks::edit(&mut home.conn, check, ("backup", &plan(7_200)), now).unwrap();
    assert!(!times(&home.conn, check).alerted);
    assert_eq!(count(&home.conn, "deliveries"), 1);
}

async fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).await.unwrap();
        request.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&request).into_owned();
        if read == 0 || complete(&text) {
            return text;
        }
    }
}

fn complete(request: &str) -> bool {
    let Some((head, body)) = request.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok());
    length.is_some_and(|length| body.len() >= length)
}

async fn accept_message(server: TcpListener) -> String {
    let (mut stream, _) = server.accept().await.unwrap();
    let request = read_request(&mut stream).await;
    let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
    stream.write_all(answer).await.unwrap();
    request
}

#[tokio::test]
async fn a_message_sent_right_after_a_jump_is_not_called_late() {
    let (home, _) = reported();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let saved = Settings {
        ntfy_url: Some(format!("http://{}", server.local_addr().unwrap())),
        ..Settings::default()
    };
    settings::save(&home.conn, &saved).unwrap();
    let hands = Hands::new();
    let clock = hands.clock();
    hands.jump(TWO_DAYS);
    let db = Arc::new(Mutex::new(home.conn));
    let (stop, stopped) = watch::channel(false);
    let notifier = Notifier::new(Arc::clone(&db), clock);
    let sender = tokio::spawn(notifier.run(Service::Ntfy, stopped));
    let request = timeout(PATIENCE, accept_message(server))
        .await
        .expect("a message");
    assert!(request.contains("Home / backup"), "{request}");
    assert!(!request.contains("ago"), "{request}");
    let gone = async {
        while count(&db.lock().unwrap(), "deliveries") != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(PATIENCE, gone).await.expect("the row is deleted");
    let rows = channels::rows(&db.lock().unwrap(), home.project).unwrap();
    assert_eq!(rows[0].channel.problem, None);
    stop.send_replace(true);
    timeout(PATIENCE, sender).await.expect("stops").unwrap();
}
