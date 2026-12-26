use super::Health;
use super::address::Address;
use super::fake_tests::*;
use super::tls_fake_tests::*;
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::server::TlsStream;

#[derive(Clone, Copy)]
enum Mode {
    Answer,
    Reversed(usize),
    CloseAfterAnswer,
    CloseOnNextQuestion,
    CloseOnEveryQuestion,
    Silent,
}

async fn read(stream: &mut TlsStream<TcpStream>) -> io::Result<Vec<u8>> {
    let length = stream.read_u16().await?;
    let mut message = vec![0; usize::from(length)];
    stream.read_exact(&mut message).await?;
    Ok(message)
}

async fn write(stream: &mut TlsStream<TcpStream>, message: &[u8]) -> io::Result<()> {
    let length = u16::try_from(message.len()).unwrap().to_be_bytes();
    stream.write_all(&[&length[..], message].concat()).await?;
    stream.flush().await
}

async fn serve(mut stream: TlsStream<TcpStream>, session: Session<Mode>) -> Option<()> {
    let mut answered = 0;
    let mut held = Vec::new();
    loop {
        let message = read(&mut stream).await.ok()?;
        session.log.record(Received {
            connection: session.number,
            message: message.clone(),
            headers: Vec::new(),
            protocol: session.protocol.clone(),
        });
        if is_probe(&message) {
            write(&mut stream, &answer_to(&message)).await.ok()?;
            continue;
        }
        match session.log.mode() {
            Mode::Silent => continue,
            Mode::CloseOnEveryQuestion => return None,
            Mode::CloseOnNextQuestion if answered > 0 => return None,
            Mode::Reversed(count) => {
                held.push(answer_to(&message));
                if held.len() < count {
                    continue;
                }
                while let Some(answer) = held.pop() {
                    write(&mut stream, &answer).await.ok()?;
                }
            }
            Mode::Answer | Mode::CloseAfterAnswer | Mode::CloseOnNextQuestion => {
                write(&mut stream, &answer_to(&message)).await.ok()?;
            }
        }
        answered += 1;
        if matches!(session.log.mode(), Mode::CloseAfterAnswer) {
            stream.shutdown().await.ok()?;
            return Some(());
        }
    }
}

async fn server(certificate: Certificate, mode: Mode) -> Server<Mode> {
    Server::start(certificate, mode, serve).await
}

fn dot(host: &str, port: u16) -> Address {
    Address::Dot {
        host: host.to_string(),
        port,
    }
}

async fn ready(server: &Server<Mode>) -> (super::Upstreams, Address) {
    let address = dot("127.0.0.1", server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Up).await;
    (upstreams, address)
}

async fn answers(upstreams: &super::Upstreams, name: &str) {
    let answer = upstreams.ask(&query(name)).await;
    assert_eq!(marker(answer), name.as_bytes()[0]);
}

fn connections(server: &Server<Mode>) -> Vec<usize> {
    server
        .questions()
        .iter()
        .map(|seen| seen.connection)
        .collect()
}

async fn refuses(certificate: Certificate, host: &str) {
    let server = server(certificate, Mode::Answer).await;
    let address = dot(host, server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Down).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    assert!(server.accepted() > 0);
    assert!(server.seen().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_answers_with_the_right_certificate_for_the_ip_address() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, _) = ready(&server).await;
    answers(&upstreams, "a.example.test").await;
    assert_eq!(server.questions().len(), 1);
    assert_eq!(
        question_of(&server.questions()[0].message),
        sent("a.example.test")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_answers_with_the_right_certificate_for_the_host_name() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let address = dot("localhost", server.port);
    let upstreams = trusting(vec![address.clone()]);
    wait_for_health(&upstreams, &address, Health::Up).await;
    answers(&upstreams, "a.example.test").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_refuses_a_certificate_for_another_ip_address() {
    refuses(Certificate::OtherName, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_refuses_a_certificate_for_another_host_name() {
    refuses(Certificate::OtherName, "localhost").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_refuses_a_certificate_from_an_unknown_ca() {
    refuses(Certificate::UnknownCa, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_refuses_an_expired_certificate() {
    refuses(Certificate::Expired, "127.0.0.1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_uses_one_connection_for_several_questions() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, _) = ready(&server).await;
    for name in ["a.example.test", "b.example.test", "c.example.test"] {
        answers(&upstreams, name).await;
    }
    let used = connections(&server);
    assert_eq!(used.len(), 3);
    assert!(used.iter().all(|connection| *connection == used[0]));
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_matches_replies_that_come_out_of_order() {
    let server = server(Certificate::Good, Mode::Reversed(3)).await;
    let (upstreams, _) = ready(&server).await;
    tokio::join!(
        answers(&upstreams, "a.example.test"),
        answers(&upstreams, "b.example.test"),
        answers(&upstreams, "c.example.test"),
    );
    let used = connections(&server);
    assert_eq!(used.len(), 3);
    assert!(used.iter().all(|connection| *connection == used[0]));
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_matches_two_open_copies_of_a_question_by_id() {
    let server = server(Certificate::Good, Mode::Reversed(2)).await;
    let (upstreams, _) = ready(&server).await;
    tokio::join!(
        answers(&upstreams, "a.example.test"),
        answers(&upstreams, "a.example.test"),
    );
    let questions = server.questions();
    assert_ne!(questions[0].message[..2], questions[1].message[..2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_opens_a_new_connection_after_an_idle_one_was_closed() {
    let server = server(Certificate::Good, Mode::CloseAfterAnswer).await;
    let (upstreams, _) = ready(&server).await;
    answers(&upstreams, "a.example.test").await;
    tokio::time::sleep(millis(100)).await;
    answers(&upstreams, "b.example.test").await;
    let used = connections(&server);
    assert_eq!(used.len(), 2);
    assert_ne!(used[0], used[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_repeats_a_question_once_on_a_new_connection_when_the_old_one_closes() {
    let server = server(Certificate::Good, Mode::CloseOnNextQuestion).await;
    let (upstreams, _) = ready(&server).await;
    answers(&upstreams, "a.example.test").await;
    answers(&upstreams, "b.example.test").await;
    let used = connections(&server);
    assert_eq!(used.len(), 3);
    assert_eq!(used[0], used[1]);
    assert_ne!(used[1], used[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_does_not_repeat_a_question_twice() {
    let server = server(Certificate::Good, Mode::CloseOnEveryQuestion).await;
    let (upstreams, _) = ready(&server).await;
    assert!(upstreams.ask(&query("a.example.test")).await.is_none());
    tokio::time::sleep(millis(100)).await;
    let used = connections(&server);
    assert_eq!(used.len(), 2);
    assert_ne!(used[0], used[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dot_drops_a_silent_connection() {
    let server = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, _) = ready(&server).await;
    answers(&upstreams, "a.example.test").await;
    server.switch(Mode::Silent);
    assert!(upstreams.ask(&query("b.example.test")).await.is_none());
    let silent = connections(&server)[1];
    wait_until("the silent connection to close", millis(300), || {
        server.is_closed(silent)
    })
    .await;
    server.switch(Mode::Answer);
    answers(&upstreams, "c.example.test").await;
    assert_ne!(connections(&server)[2], silent);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_closes_the_dot_connection_of_a_removed_address_and_keeps_the_other() {
    let removed = server(Certificate::Good, Mode::Answer).await;
    let kept = server(Certificate::Good, Mode::Answer).await;
    let (upstreams, removed_address) = ready(&removed).await;
    answers(&upstreams, "a.example.test").await;
    let kept_address = dot("127.0.0.1", kept.port);
    upstreams.replace(vec![kept_address.clone(), removed_address]);
    wait_for_health(&upstreams, &kept_address, Health::Up).await;
    answers(&upstreams, "b.example.test").await;
    let old = connections(&removed)[0];
    let open = connections(&kept)[0];
    assert!(!removed.is_closed(old));

    upstreams.replace(vec![kept_address]);

    wait_until("the removed connection to close", millis(500), || {
        removed.is_closed(old)
    })
    .await;
    answers(&upstreams, "c.example.test").await;
    assert_eq!(connections(&kept), [open, open]);
    assert!(!kept.is_closed(open));
}
