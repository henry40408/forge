use super::super::name::Name;
use super::super::wire::{Answer, CLASS_IN, Query, TYPE_A};
use super::address::Address;
use super::{Health, Upstreams};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const PROBE_QUESTION: [u8; 5] = [0, 0, 2, 0, 1];
const FORGED_MARKER: u8 = 66;

#[derive(Clone, Copy)]
pub enum Mode {
    Answer(u8),
    AnswerUpperCase(u8),
    Late(Duration, u8),
    SilentForSlowNames(u8),
    Silent,
    Rcode(u8),
    ForgedThenAnswer(u8),
    OnlyForged,
    Truncated,
    AnswerOnceThenClose(u8),
}

#[derive(Clone)]
pub struct Seen {
    pub question: Vec<u8>,
    pub id: u16,
    pub source_port: u16,
    pub over_tcp: bool,
}

impl Seen {
    pub fn is_probe(&self) -> bool {
        self.question == PROBE_QUESTION
    }
}

#[derive(Clone)]
struct Shared {
    mode: Arc<Mutex<Mode>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

pub struct Fake {
    pub socket_address: SocketAddr,
    shared: Shared,
}

impl Fake {
    pub fn start(mode: Mode) -> Fake {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        Fake::serve_udp(socket, mode)
    }

    pub fn start_with_tcp(mode: Mode, tcp_marker: u8) -> Fake {
        let (socket, listener) = bind_both();
        let fake = Fake::serve_udp(socket, mode);
        let shared = fake.shared.clone();
        thread::spawn(move || serve_tcp(listener, shared, tcp_marker));
        fake
    }

    fn serve_udp(socket: UdpSocket, mode: Mode) -> Fake {
        let shared = Shared {
            mode: Arc::new(Mutex::new(mode)),
            seen: Arc::default(),
        };
        let fake = Fake {
            socket_address: socket.local_addr().unwrap(),
            shared: shared.clone(),
        };
        thread::spawn(move || receive_loop(socket, shared));
        fake
    }

    pub fn address(&self) -> Address {
        Address::Plain(self.socket_address)
    }

    pub fn switch(&self, mode: Mode) {
        *self.shared.mode.lock().unwrap() = mode;
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    pub fn questions(&self) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|seen| !seen.is_probe())
            .collect()
    }

    pub fn probes(&self) -> usize {
        self.seen().iter().filter(|seen| seen.is_probe()).count()
    }
}

fn bind_both() -> (UdpSocket, TcpListener) {
    for _ in 0..50 {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        if let Ok(listener) = TcpListener::bind(socket.local_addr().unwrap()) {
            return (socket, listener);
        }
    }
    panic!("no port is free for both UDP and TCP");
}

fn receive_loop(socket: UdpSocket, shared: Shared) {
    let mut buffer = [0; 4096];
    loop {
        let Ok((length, source)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        let request = buffer[..length].to_vec();
        record(&shared, &request, (source.port(), false));
        let mode = *shared.mode.lock().unwrap();
        respond(&socket, source, (&request, mode));
        if matches!(mode, Mode::AnswerOnceThenClose(_)) {
            return;
        }
    }
}

fn record(shared: &Shared, request: &[u8], (source_port, over_tcp): (u16, bool)) {
    shared.seen.lock().unwrap().push(Seen {
        question: question_of(request).to_vec(),
        id: u16::from_be_bytes([request[0], request[1]]),
        source_port,
        over_tcp,
    });
}

fn respond(socket: &UdpSocket, client: SocketAddr, (request, mode): (&[u8], Mode)) {
    let send = |message: &[u8]| {
        let _ = socket.send_to(message, client);
    };
    match mode {
        Mode::Answer(marker) | Mode::AnswerOnceThenClose(marker) => {
            send(&answer_to(request, marker));
        }
        Mode::AnswerUpperCase(marker) => send(&upper_case(answer_to(request, marker))),
        Mode::Late(delay, marker) => send_late(socket, client, (answer_to(request, marker), delay)),
        Mode::SilentForSlowNames(marker) if !is_slow(request) => {
            send(&answer_to(request, marker));
        }
        Mode::Silent | Mode::SilentForSlowNames(_) => {}
        Mode::Rcode(rcode) => send(&empty_reply(request, [0x81, 0x80 | rcode])),
        Mode::Truncated => send(&empty_reply(request, [0x83, 0x80])),
        Mode::ForgedThenAnswer(marker) => {
            send_forged(socket, client, request);
            send(&answer_to(request, marker));
        }
        Mode::OnlyForged => send_forged(socket, client, request),
    }
}

fn send_late(socket: &UdpSocket, client: SocketAddr, (message, delay): (Vec<u8>, Duration)) {
    let socket = socket.try_clone().unwrap();
    thread::spawn(move || {
        thread::sleep(delay);
        let _ = socket.send_to(&message, client);
    });
}

fn send_forged(socket: &UdpSocket, client: SocketAddr, request: &[u8]) {
    let good = answer_to(request, FORGED_MARKER);
    if question_of(request) == PROBE_QUESTION {
        let _ = socket.send_to(&good, client);
        return;
    }
    for forged in forgeries(&good, question_of(request).len()) {
        let _ = socket.send_to(&forged, client);
    }
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    let _ = stranger.send_to(&good, client);
}

fn forgeries(good: &[u8], question_length: usize) -> Vec<Vec<u8>> {
    let changed = |offset: usize, mask: u8| {
        let mut message = good.to_vec();
        message[offset] ^= mask;
        message
    };
    let type_offset = 12 + question_length - 3;
    vec![
        vec![1, 2, 3],
        changed(0, 0xff),
        changed(2, 0x80),
        changed(13, 0x01),
        changed(type_offset, 0x1d),
        good[..good.len() - 2].to_vec(),
    ]
}

fn is_slow(request: &[u8]) -> bool {
    question_of(request).starts_with(b"\x04slow")
}

fn question_of(request: &[u8]) -> &[u8] {
    let mut end = 12;
    while request[end] != 0 {
        end += 1 + usize::from(request[end]);
    }
    &request[12..end + 5]
}

fn empty_reply(request: &[u8], flags: [u8; 2]) -> Vec<u8> {
    let mut message = vec![request[0], request[1], flags[0], flags[1]];
    message.extend([0, 1, 0, 0, 0, 0, 0, 0]);
    message.extend(question_of(request));
    message
}

fn answer_to(request: &[u8], marker: u8) -> Vec<u8> {
    let mut message = empty_reply(request, [0x81, 0x80]);
    message[7] = 1;
    message.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 0, 0, marker]);
    message
}

fn upper_case(mut message: Vec<u8>) -> Vec<u8> {
    let name_end = 12 + question_of(&message).len() - 4;
    message[12..name_end].make_ascii_uppercase();
    message
}

fn serve_tcp(listener: TcpListener, shared: Shared, marker: u8) {
    for stream in listener.incoming().flatten() {
        let shared = shared.clone();
        thread::spawn(move || answer_stream(stream, shared, marker));
    }
}

fn answer_stream(mut stream: TcpStream, shared: Shared, marker: u8) -> Option<()> {
    let source_port = stream.peer_addr().ok()?.port();
    loop {
        let mut length = [0; 2];
        stream.read_exact(&mut length).ok()?;
        let mut request = vec![0; usize::from(u16::from_be_bytes(length))];
        stream.read_exact(&mut request).ok()?;
        record(&shared, &request, (source_port, true));
        let answer = answer_to(&request, marker);
        let prefix = u16::try_from(answer.len()).ok()?.to_be_bytes();
        stream.write_all(&[&prefix[..], &answer].concat()).ok()?;
    }
}

pub fn closed_port() -> SocketAddr {
    let (socket, _listener) = bind_both();
    socket.local_addr().unwrap()
}

pub fn query(text: &str) -> Query {
    let mut wire = Vec::new();
    for label in text.split('.') {
        wire.push(u8::try_from(label.len()).unwrap());
        wire.extend(label.as_bytes());
    }
    wire.push(0);
    let question = [&wire[..], &[0, 1, 0, 1]].concat();
    Query {
        id: 0x1234,
        recursion_desired: true,
        authentic_data: false,
        checking_disabled: false,
        question,
        name: Name::from_wire(&wire).unwrap(),
        qtype: TYPE_A,
        qclass: CLASS_IN,
        edns: None,
    }
}

pub fn upstreams(addresses: Vec<Address>) -> Upstreams {
    Upstreams::new(Handle::current(), addresses)
}

pub fn marker(answer: Option<Answer>) -> u8 {
    *answer.expect("an answer").message.last().unwrap()
}

pub async fn timed_ask(upstreams: &Upstreams, name: &str) -> (Option<Answer>, Duration) {
    let started = Instant::now();
    let answer = upstreams.ask(&query(name)).await;
    (answer, started.elapsed())
}

pub async fn wait_until(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < limit, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub async fn wait_for_health(upstreams: &Upstreams, address: &Address, health: Health) {
    let what = format!("{address:?} to be {health:?}");
    let done = || upstreams.health(address) == health;
    wait_until(&what, Duration::from_millis(3500), done).await;
}

pub fn millis(value: u64) -> Duration {
    Duration::from_millis(value)
}
