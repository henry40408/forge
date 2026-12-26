use crate::dns::server::{Listeners, bind, serve, serve_admitted};
use crate::lists::parse::Action;
use crate::support_tests::{Question, Resolver, blocking_rules, read_reply};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(3);
const QUERY_LIMIT: Duration = Duration::from_secs(10);

struct Server {
    udp: SocketAddr,
    tcp: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    resolver_log: std::sync::mpsc::Receiver<crate::logs::Message>,
}

async fn start() -> Server {
    start_admitting(None).await
}

async fn start_admitting(admits: Option<fn(IpAddr) -> bool>) -> Server {
    let rules = blocking_rules(&[("ads.example", Action::Block)], &[]);
    let resolver = Resolver::new(Handle::current(), rules, &[]);
    let listeners: Listeners = bind(&["127.0.0.1:0".parse().unwrap()]).await.unwrap();
    let udp = listeners.udp[0].local_addr().unwrap();
    let tcp = listeners.tcp[0].local_addr().unwrap();
    let (stop, stopped) = watch::channel(false);
    let task = match admits {
        Some(admits) => tokio::spawn(serve_admitted(resolver.dns, listeners, stopped, admits)),
        None => tokio::spawn(serve(resolver.dns, listeners, stopped)),
    };
    Server {
        udp,
        tcp,
        stop,
        task,
        resolver_log: resolver.log,
    }
}

async fn udp_exchange(server: &Server, packet: &[u8]) -> Option<Vec<u8>> {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(server.udp).await.unwrap();
    socket.send(packet).await.unwrap();
    let mut buffer = [0_u8; 4096];
    let length = timeout(WAIT, socket.recv(&mut buffer)).await.ok()?.unwrap();
    Some(buffer[..length].to_vec())
}

async fn send_framed(stream: &mut TcpStream, packet: &[u8]) {
    let mut framed = (packet.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(packet);
    stream.write_all(&framed).await.unwrap();
}

async fn receive_framed(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let length = timeout(WAIT, stream.read_u16()).await.ok()?.ok()?;
    let mut reply = vec![0_u8; usize::from(length)];
    stream.read_exact(&mut reply).await.ok()?;
    Some(reply)
}

async fn closed_within(stream: &mut TcpStream, limit: Duration) -> bool {
    let mut buffer = [0_u8; 16];
    matches!(
        timeout(limit, stream.read(&mut buffer)).await,
        Ok(Ok(0) | Err(_))
    )
}

#[tokio::test]
async fn udp_questions_are_answered() {
    let server = start().await;
    let question = Question::a("ads.example");
    let reply = udp_exchange(&server, &question.bytes()).await.unwrap();
    let reply = read_reply(&reply);
    assert_eq!(reply.id, question.id);
    assert_eq!(reply.answers[0].data, [0, 0, 0, 0]);
    assert_eq!(server.resolver_log.try_iter().count(), 1);
}

#[tokio::test]
async fn a_udp_query_over_4096_bytes_is_dropped() {
    let server = start().await;
    let mut packet = Question::a("ads.example").bytes();
    packet.resize(4097, 0);
    assert!(udp_exchange(&server, &packet).await.is_none());
    let next = Question::a("ads.example").bytes();
    assert!(udp_exchange(&server, &next).await.is_some());
    assert_eq!(server.resolver_log.try_iter().count(), 1);
}

#[tokio::test]
async fn tcp_questions_on_one_connection_are_answered_in_order() {
    let server = start().await;
    let mut stream = TcpStream::connect(server.tcp).await.unwrap();
    for id in [1, 2] {
        let question = Question {
            id,
            ..Question::a("ads.example")
        };
        send_framed(&mut stream, &question.bytes()).await;
    }
    for id in [1, 2] {
        let reply = receive_framed(&mut stream).await.unwrap();
        assert_eq!(read_reply(&reply).id, id);
    }
}

#[tokio::test]
async fn a_tcp_query_over_4096_bytes_closes_the_connection() {
    let server = start().await;
    let mut stream = TcpStream::connect(server.tcp).await.unwrap();
    stream.write_all(&4097_u16.to_be_bytes()).await.unwrap();
    assert!(closed_within(&mut stream, WAIT).await);
}

#[tokio::test]
async fn an_unfinished_tcp_query_is_closed_after_ten_seconds() {
    let server = start().await;
    let mut stream = TcpStream::connect(server.tcp).await.unwrap();
    let started = Instant::now();
    stream.write_all(&[0, 40, 1]).await.unwrap();
    assert!(closed_within(&mut stream, QUERY_LIMIT + WAIT).await);
    assert!(started.elapsed() >= QUERY_LIMIT - Duration::from_secs(1));
}

#[tokio::test]
async fn only_128_tcp_connections_are_served_at_once() {
    let server = start().await;
    let question = Question::a("ads.example").bytes();
    let mut open = Vec::new();
    for number in 0..128 {
        let mut stream = TcpStream::connect(server.tcp).await.unwrap();
        send_framed(&mut stream, &question).await;
        assert!(receive_framed(&mut stream).await.is_some(), "{number}");
        open.push(stream);
    }
    let mut extra = TcpStream::connect(server.tcp).await.unwrap();
    let mut framed = (question.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(&question);
    let _ = extra.write_all(&framed).await;
    let answered = timeout(Duration::from_secs(1), extra.read_u16()).await;
    assert!(!matches!(answered, Ok(Ok(_))), "connection 129 was served");
}

#[tokio::test]
async fn stopping_ends_the_server_and_refuses_connections() {
    let server = start().await;
    server.stop.send(true).unwrap();
    timeout(WAIT, server.task).await.unwrap().unwrap();
    assert!(TcpStream::connect(server.tcp).await.is_err());
}

#[tokio::test]
async fn binding_a_taken_address_fails_and_names_it() {
    let taken = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = taken.local_addr().unwrap();
    let Err(message) = bind(&[address]).await else {
        panic!("the address is taken");
    };
    assert!(message.contains(&address.to_string()), "{message}");
}

#[tokio::test]
async fn every_address_gets_a_udp_and_a_tcp_listener() {
    let addresses = ["127.0.0.1:0".parse().unwrap(), "[::1]:0".parse().unwrap()];
    let listeners = bind(&addresses).await.unwrap();
    assert_eq!(listeners.udp.len(), 2);
    assert_eq!(listeners.tcp.len(), 2);
}

fn refuses_every_source(_: IpAddr) -> bool {
    false
}

#[tokio::test]
async fn udp_questions_of_a_refused_source_are_dropped() {
    let server = start_admitting(Some(refuses_every_source)).await;
    let question = Question::a("ads.example").bytes();
    assert!(udp_exchange(&server, &question).await.is_none());
    assert_eq!(server.resolver_log.try_iter().count(), 0);
}

#[tokio::test]
async fn tcp_connections_of_a_refused_source_are_closed_unanswered() {
    let server = start_admitting(Some(refuses_every_source)).await;
    let mut stream = TcpStream::connect(server.tcp).await.unwrap();
    send_framed(&mut stream, &Question::a("ads.example").bytes()).await;
    assert!(closed_within(&mut stream, WAIT).await);
    assert_eq!(server.resolver_log.try_iter().count(), 0);
}

#[test]
fn the_listeners_check_that_the_source_is_private() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dns/server.rs");
    let code = std::fs::read_to_string(file).unwrap();
    assert!(code.contains("serve_admitted(dns, listeners, stop, is_private)"));
}
