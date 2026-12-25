use crate::listener::LimitedListener;
use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use axum::serve::{Listener, ListenerExt};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_millis(600);
const PAUSE: Duration = Duration::from_millis(200);
const PIECES: usize = 8;
const LONG_IDLE: Duration = Duration::from_secs(60);
const REQUEST: &str = "GET / HTTP/1.1\r\nHost: x\r\n\r\n";

async fn peer(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> String {
    peer.to_string()
}

async fn start(connections: usize, idle: Duration) -> SocketAddr {
    let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = inner.local_addr().unwrap();
    let listener = LimitedListener::with_limits(inner, connections, idle).tap_io(|_| {});
    let app = Router::new()
        .route("/", get(peer))
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await });
    address
}

async fn read_until(stream: &mut TcpStream, end: &str) -> String {
    let mut received = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !String::from_utf8_lossy(&received).contains(end) {
        let length = timeout(WAIT, stream.read(&mut buffer))
            .await
            .expect("an answer in time")
            .unwrap();
        assert!(length > 0, "closed before {end:?}");
        received.extend_from_slice(&buffer[..length]);
    }
    String::from_utf8(received).unwrap()
}

async fn answered(stream: &mut TcpStream) -> String {
    stream.write_all(REQUEST.as_bytes()).await.unwrap();
    let ours = stream.local_addr().unwrap().to_string();
    read_until(stream, &ours).await
}

#[tokio::test]
async fn a_connection_over_the_limit_waits_until_one_closes() {
    let address = start(2, LONG_IDLE).await;
    let mut first = TcpStream::connect(address).await.unwrap();
    let mut second = TcpStream::connect(address).await.unwrap();
    answered(&mut first).await;
    answered(&mut second).await;
    let mut third = TcpStream::connect(address).await.unwrap();
    third.write_all(REQUEST.as_bytes()).await.unwrap();
    let mut byte = [0_u8];
    assert!(timeout(IDLE, third.read(&mut byte)).await.is_err());
    drop(first);
    read_until(&mut third, "200 OK").await;
}

#[tokio::test]
async fn a_connection_without_any_byte_is_closed() {
    let address = start(1, IDLE).await;
    let mut silent = TcpStream::connect(address).await.unwrap();
    let started = Instant::now();
    let mut byte = [0_u8];
    let read = timeout(WAIT, silent.read(&mut byte)).await.expect("closed");
    assert!(matches!(read, Ok(0) | Err(_)));
    assert!(started.elapsed() >= IDLE);
}

#[tokio::test]
async fn bytes_from_the_client_keep_a_connection_open() {
    let address = start(1, IDLE).await;
    let mut slow = TcpStream::connect(address).await.unwrap();
    for piece in REQUEST.as_bytes().chunks(REQUEST.len().div_ceil(PIECES)) {
        sleep(PAUSE).await;
        slow.write_all(piece).await.unwrap();
    }
    read_until(&mut slow, "200 OK").await;
}

#[tokio::test]
async fn bytes_to_the_client_keep_a_connection_open() {
    let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut listener = LimitedListener::with_limits(inner, 1, IDLE);
    let address = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(address).await.unwrap();
    let (mut from_client, mut to_client) = tokio::io::split(listener.accept().await.0);
    let writes = async {
        for _ in 0..PIECES {
            sleep(PAUSE).await;
            to_client.write_all(b"piece").await.unwrap();
        }
        client.write_all(b"!").await.unwrap();
    };
    let (read, ()) = timeout(WAIT, async { tokio::join!(from_client.read_u8(), writes) })
        .await
        .unwrap();
    assert_eq!(read.expect("still open"), b'!');
}
