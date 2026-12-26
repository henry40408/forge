use crate::devices::{DeviceMap, OPEN_QUESTIONS};
use crate::dns::resolve::Source;
use crate::lists::parse::Action;
use crate::routes::doh;
use crate::support_tests::{FakeUpstream, Question, Resolver, blocking_rules, read_reply};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tower::ServiceExt;

const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAA";
const DEVICE: i64 = 7;
const MESSAGE: &str = "application/dns-message";

struct Doh {
    resolver: Resolver,
    devices: Arc<DeviceMap>,
    router: Router,
}

fn doh_with(upstreams: &[SocketAddr]) -> Doh {
    let rules = blocking_rules(&[("ads.example", Action::Block)], &[]);
    let resolver = Resolver::new(Handle::current(), rules, upstreams);
    let devices = Arc::new(DeviceMap::default());
    devices.insert(TOKEN, DEVICE);
    let router = doh::router(Arc::clone(&resolver.dns), Arc::clone(&devices));
    Doh {
        resolver,
        devices,
        router,
    }
}

impl Doh {
    async fn send(&self, request: Request<Body>) -> Response {
        self.router.clone().oneshot(request).await.unwrap()
    }
}

fn base64url(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0_u8; 4];
        group[1..1 + chunk.len()].copy_from_slice(chunk);
        let value = u32::from_be_bytes(group);
        for step in 0..chunk.len() + 1 {
            let index = (value >> (18 - 6 * step)) & 63;
            text.push(char::from(TABLE[index as usize]));
        }
    }
    text
}

fn get(token: &str, packet: &[u8]) -> Request<Body> {
    let uri = format!("/dns-query/{token}?dns={}", base64url(packet));
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn post(token: &str, packet: Vec<u8>) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(format!("/dns-query/{token}"))
        .header(CONTENT_TYPE, MESSAGE)
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(packet))
        .unwrap()
}

async fn bytes(response: Response) -> Vec<u8> {
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    body.to_vec()
}

#[tokio::test]
async fn get_and_post_answer_the_question_without_a_session() {
    let doh = doh_with(&[]);
    let question = Question::a("ads.example");
    let requests = [get(TOKEN, &question.bytes()), post(TOKEN, question.bytes())];
    for request in requests {
        let response = doh.send(request).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], MESSAGE);
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        let reply = read_reply(&bytes(response).await);
        assert_eq!(reply.id, question.id);
        assert_eq!(reply.answers[0].data, [0, 0, 0, 0]);
    }
    let entries = doh.resolver.entries();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.source == Source::Device(DEVICE)));
}

#[tokio::test]
async fn a_large_reply_is_not_truncated() {
    let upstream = FakeUpstream::answering(70);
    let doh = doh_with(&[upstream.address]);
    let packet = Question::a("large.example").bytes();
    let response = doh.send(post(TOKEN, packet)).await;
    let reply = read_reply(&bytes(response).await);
    assert!(!reply.truncated());
    assert_eq!(reply.answers.len(), 70);
}

#[tokio::test]
async fn an_unknown_token_or_path_is_an_empty_404() {
    let doh = doh_with(&[]);
    let packet = Question::a("ads.example").bytes();
    let paths = ["BBBBBBBBBBBBBBBBBBBBBB", "x/y"];
    for token in paths {
        for request in [get(token, &packet), post(token, packet.clone())] {
            let response = doh.send(request).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{token}");
            assert!(bytes(response).await.is_empty(), "{token}");
        }
    }
    assert!(doh.resolver.entries().is_empty());
}

#[tokio::test]
async fn a_removed_device_stops_resolving() {
    let doh = doh_with(&[]);
    doh.devices.remove(DEVICE);
    let packet = Question::a("ads.example").bytes();
    let response = doh.send(post(TOKEN, packet)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn another_method_is_refused() {
    let doh = doh_with(&[]);
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/dns-query/{TOKEN}"))
        .body(Body::empty())
        .unwrap();
    assert!(doh.send(request).await.status().is_client_error());
}

#[tokio::test]
async fn oversized_and_unreadable_queries_are_refused() {
    let doh = doh_with(&[]);
    let mut large = Question::a("ads.example").bytes();
    large.resize(4097, 0);
    let unreadable = Request::builder()
        .uri(format!("/dns-query/{TOKEN}?dns=!!!!"))
        .body(Body::empty())
        .unwrap();
    for request in [get(TOKEN, &large), post(TOKEN, large), unreadable] {
        assert!(doh.send(request).await.status().is_client_error());
    }
    assert!(doh.resolver.entries().is_empty());
}

#[tokio::test]
async fn the_65th_open_question_of_a_device_gets_429() {
    let doh = doh_with(&[]);
    let held: Vec<_> = (0..OPEN_QUESTIONS)
        .map(|_| doh.devices.permit(DEVICE).expect("a free permit"))
        .collect();
    let packet = Question::a("ads.example").bytes();
    let refused = doh.send(post(TOKEN, packet.clone())).await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    drop(held);
    let accepted = doh.send(post(TOKEN, packet)).await;
    assert_eq!(accepted.status(), StatusCode::OK);
}

async fn served(doh: &Doh) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = doh.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

fn status_without_body(address: SocketAddr, token: &str) -> (String, Duration) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let head = format!(
        "POST /dns-query/{token} HTTP/1.1\r\nHost: x\r\nContent-Type: {MESSAGE}\r\nContent-Length: 30\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    let mut answer = [0_u8; 12];
    stream.read_exact(&mut answer).unwrap();
    (
        String::from_utf8_lossy(&answer).into_owned(),
        started.elapsed(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_token_is_answered_before_the_body_arrives() {
    let doh = doh_with(&[]);
    let address = served(&doh).await;
    let request = move || status_without_body(address, "nobody");
    let (status, waited) = tokio::task::spawn_blocking(request).await.unwrap();
    assert_eq!(status, "HTTP/1.1 404");
    assert!(waited < Duration::from_secs(3), "{waited:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_body_that_does_not_arrive_in_five_seconds_ends_the_request() {
    let doh = doh_with(&[]);
    let address = served(&doh).await;
    let request = move || status_without_body(address, TOKEN);
    let (status, waited) = tokio::task::spawn_blocking(request).await.unwrap();
    assert!(status.starts_with("HTTP/1.1 4"), "{status}");
    assert!(waited >= Duration::from_secs(4), "{waited:?}");
    assert!(waited < Duration::from_secs(8), "{waited:?}");
}
