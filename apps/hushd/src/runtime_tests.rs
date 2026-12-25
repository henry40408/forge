use crate::devices::DeviceMap;
use crate::dns::server::{bind, serve};
use crate::lists::fetch::Fetcher;
use crate::lists::parse::Action;
use crate::lists::refresh::Refresher;
use crate::routes::{self, doh};
use crate::runtime::on_runtime;
use crate::state::{AppState, now};
use crate::support_tests::{FakeUpstream, Question, Resolver, blocking_rules, read_reply};
use auth::Auth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::watch;
use tower::ServiceExt;

const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAA";
const ANSWER_LIMIT: Duration = Duration::from_millis(50);
const QUERIES: u16 = 1_000;

fn runtime(name: &str, threads: usize) -> Runtime {
    Builder::new_multi_thread()
        .worker_threads(threads)
        .thread_name(name)
        .enable_all()
        .build()
        .unwrap()
}

async fn thread_name() -> String {
    std::thread::current().name().unwrap_or_default().to_owned()
}

async fn peer(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> String {
    peer.to_string()
}

async fn call(router: Router, path: &str) -> (StatusCode, String) {
    let peer: SocketAddr = "192.168.1.9:4000".parse().unwrap();
    let request = Request::builder()
        .uri(path)
        .extension(ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[test]
fn pages_run_on_the_given_runtime_with_the_peer_address() {
    let pages = runtime("page-worker", 1);
    let outer = runtime("outer-worker", 1);
    let router = Router::new()
        .route("/thread", get(thread_name))
        .route("/peer", get(peer));
    let router = on_runtime(router, pages.handle().clone());
    outer.block_on(async {
        let (_, thread) = call(router.clone(), "/thread").await;
        assert_eq!(thread, "page-worker");
        let (_, peer) = call(router.clone(), "/peer").await;
        assert_eq!(peer, "192.168.1.9:4000");
        let (status, _) = call(router, "/missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    });
}

#[test]
fn a_panic_in_a_page_gives_500() {
    let pages = runtime("page-worker", 1);
    let outer = runtime("outer-worker", 1);
    let broken: Router = Router::new().route(
        "/",
        get(|| async {
            if true {
                panic!("broken page");
            }
            ""
        }),
    );
    let router = on_runtime(broken, pages.handle().clone());
    let (status, _) = outer.block_on(call(router, "/"));
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

struct Stack {
    udp: SocketAddr,
    http: SocketAddr,
    db: Arc<Mutex<rusqlite::Connection>>,
    _log: std::sync::mpsc::Receiver<crate::logs::Message>,
    _stop: watch::Sender<bool>,
    _pages: Runtime,
    _dns: Runtime,
}

fn app_state(resolver: &Resolver, db: Arc<Mutex<rusqlite::Connection>>) -> AppState {
    let proxy = "127.0.0.1".parse().unwrap();
    let auth = Auth::new(Arc::clone(&db), vec![proxy], crate::html::page).unwrap();
    let devices = Arc::new(DeviceMap::default());
    devices.insert(TOKEN, 1);
    let dns = Arc::clone(&resolver.dns);
    let lists = Refresher::new(Arc::clone(&db), Arc::clone(&dns), Fetcher::new(), now);
    AppState {
        auth,
        db,
        dns,
        devices,
        lists,
    }
}

fn stack(upstream: SocketAddr) -> Stack {
    let dns = runtime("dns-worker", 2);
    let pages = runtime("page-worker", 2);
    let conn = db_migrate::open_in_memory(crate::MIGRATIONS).unwrap();
    let db = Arc::new(Mutex::new(conn));
    let page_handle: Handle = pages.handle().clone();
    let (stop, stopped) = watch::channel(false);
    let (udp, http, log) = dns.block_on(async {
        let rules = blocking_rules(&[("ads.example", Action::Block)], &[]);
        let resolver = Resolver::with_capacity(Handle::current(), rules, &[upstream], 10);
        let state = {
            let _guard = page_handle.enter();
            app_state(&resolver, Arc::clone(&db))
        };
        let listeners = bind(&["127.0.0.1:0".parse().unwrap()]).await.unwrap();
        let udp = listeners.udp[0].local_addr().unwrap();
        tokio::spawn(serve(Arc::clone(&resolver.dns), listeners, stopped));
        let app = doh::router(Arc::clone(&state.dns), Arc::clone(&state.devices))
            .merge(on_runtime(routes::router(state), page_handle.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = listener.local_addr().unwrap();
        let service = app.into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, service).await });
        (udp, http, resolver.log)
    });
    Stack {
        udp,
        http,
        db,
        _log: log,
        _stop: stop,
        _pages: pages,
        _dns: dns,
    }
}

fn udp_answer(socket: &UdpSocket, name: &str, id: u16) -> Duration {
    let question = Question {
        id,
        ..Question::a(name)
    };
    let started = Instant::now();
    socket.send(&question.bytes()).unwrap();
    let mut buffer = [0_u8; 4096];
    let length = socket.recv(&mut buffer).expect("a UDP answer");
    let waited = started.elapsed();
    let reply = read_reply(&buffer[..length]);
    assert_eq!((reply.id, reply.rcode()), (id, 0));
    waited
}

fn doh_answer(stream: &mut TcpStream, id: u16) -> Duration {
    let question = Question {
        id,
        ..Question::a("ads.example")
    }
    .bytes();
    let head = format!(
        "POST /dns-query/{TOKEN} HTTP/1.1\r\nHost: x\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\n\r\n",
        question.len()
    );
    let started = Instant::now();
    stream
        .write_all(&[head.into_bytes(), question].concat())
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8];
        stream.read_exact(&mut byte).expect("a DoH answer");
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let length: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0_u8; length];
    stream.read_exact(&mut body).unwrap();
    let waited = started.elapsed();
    assert_eq!(read_reply(&body).id, id);
    waited
}

fn waiting_page(http: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(http).unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: x\r\nRemote-User: alice\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    stream
}

#[test]
fn dns_answers_while_pages_wait_for_the_database() {
    let upstream = FakeUpstream::answering(1);
    let stack = stack(upstream.address);
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(stack.udp).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    udp_answer(&socket, "cached.example", 1);
    let held = stack.db.lock().unwrap();
    let mut pages: Vec<TcpStream> = ["/logs", "/login"]
        .iter()
        .flat_map(|path| (0..8).map(|_| waiting_page(stack.http, path)))
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut doh = TcpStream::connect(stack.http).unwrap();
    doh.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for id in 0..QUERIES {
        let blocked = udp_answer(&socket, "ads.example", id);
        assert!(blocked < ANSWER_LIMIT, "blocked {id}: {blocked:?}");
        let cached = udp_answer(&socket, "cached.example", id);
        assert!(cached < ANSWER_LIMIT, "cached {id}: {cached:?}");
        let over_https = doh_answer(&mut doh, id);
        assert!(over_https < ANSWER_LIMIT, "DoH {id}: {over_https:?}");
    }
    for page in &mut pages {
        page.set_nonblocking(true).unwrap();
        let mut byte = [0_u8];
        assert!(page.read(&mut byte).is_err(), "a page did not wait");
        page.set_nonblocking(false).unwrap();
    }
    drop(held);
    for mut page in pages {
        page.set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut status = [0_u8; 9];
        page.read_exact(&mut status).expect("a page after the lock");
        assert_eq!(&status, b"HTTP/1.1 ");
    }
}
