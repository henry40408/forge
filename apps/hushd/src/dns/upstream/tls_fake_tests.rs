use super::Upstreams;
use super::address::Address;
use super::fake_tests::{millis, query};
use super::settings::Settings;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{RootCertStore, ServerConfig};
use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

const PROBE_QUESTION: [u8; 5] = [0, 0, 2, 0, 1];

#[derive(Clone, Copy)]
pub enum Certificate {
    Good,
    OtherName,
    UnknownCa,
    Expired,
}

impl Certificate {
    fn der(self) -> &'static [u8] {
        match self {
            Certificate::Good => include_bytes!("fixtures/good_test_cert.der"),
            Certificate::OtherName => include_bytes!("fixtures/other_name_test_cert.der"),
            Certificate::UnknownCa => include_bytes!("fixtures/unknown_ca_test_cert.der"),
            Certificate::Expired => include_bytes!("fixtures/expired_test_cert.der"),
        }
    }
}

#[derive(Clone)]
pub struct Received {
    pub connection: usize,
    pub message: Vec<u8>,
    pub headers: Vec<(String, String)>,
    pub protocol: Vec<u8>,
}

impl Received {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

pub struct Log<M> {
    mode: Mutex<M>,
    seen: Mutex<Vec<Received>>,
    accepted: AtomicUsize,
    closed: Mutex<HashSet<usize>>,
}

impl<M: Copy> Log<M> {
    pub fn mode(&self) -> M {
        *self.mode.lock().unwrap()
    }

    pub fn record(&self, seen: Received) {
        self.seen.lock().unwrap().push(seen);
    }
}

pub struct Session<M> {
    pub number: usize,
    pub protocol: Vec<u8>,
    pub log: Arc<Log<M>>,
}

pub struct Server<M> {
    pub port: u16,
    log: Arc<Log<M>>,
}

impl<M: Copy + Send + 'static> Server<M> {
    pub async fn start<F>(
        certificate: Certificate,
        mode: M,
        serve: fn(TlsStream<TcpStream>, Session<M>) -> F,
    ) -> Self
    where
        F: Future<Output = Option<()>> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Log {
            mode: Mutex::new(mode),
            seen: Mutex::default(),
            accepted: AtomicUsize::new(0),
            closed: Mutex::default(),
        });
        let acceptor = acceptor(certificate);
        let shared = log.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let number = shared.accepted.fetch_add(1, Ordering::SeqCst);
                let acceptor = acceptor.clone();
                let log = shared.clone();
                tokio::spawn(async move {
                    if let Ok(stream) = acceptor.accept(stream).await {
                        let protocol = stream.get_ref().1.alpn_protocol();
                        let session = Session {
                            number,
                            protocol: protocol.unwrap_or_default().to_vec(),
                            log: log.clone(),
                        };
                        serve(stream, session).await;
                    }
                    log.closed.lock().unwrap().insert(number);
                });
            }
        });
        Self { port, log }
    }

    pub fn switch(&self, mode: M) {
        *self.log.mode.lock().unwrap() = mode;
    }

    pub fn accepted(&self) -> usize {
        self.log.accepted.load(Ordering::SeqCst)
    }

    pub fn is_closed(&self, connection: usize) -> bool {
        self.log.closed.lock().unwrap().contains(&connection)
    }

    pub fn seen(&self) -> Vec<Received> {
        self.log.seen.lock().unwrap().clone()
    }

    pub fn questions(&self) -> Vec<Received> {
        self.seen()
            .into_iter()
            .filter(|seen| !is_probe(&seen.message))
            .collect()
    }
}

fn acceptor(certificate: Certificate) -> TlsAcceptor {
    let chain = vec![CertificateDer::from(certificate.der())];
    let key = include_bytes!("fixtures/leaf_test_key.der").to_vec();
    let key = PrivateKeyDer::try_from(key).unwrap();
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    TlsAcceptor::from(Arc::new(config))
}

fn settings() -> Settings {
    let ca: &'static [u8] = include_bytes!("fixtures/test_ca_cert.der");
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(ca)).unwrap();
    Settings {
        roots: Arc::new(roots),
        attempt: millis(500),
        question: millis(800),
        connect: millis(500),
        keep_alive: millis(500),
        probe: millis(500),
        probe_every: millis(60_000),
        lookup_every: millis(60_000),
    }
}

pub fn trusting(addresses: Vec<Address>) -> Upstreams {
    Upstreams::with_settings(Handle::current(), addresses, settings())
}

pub fn question_of(message: &[u8]) -> &[u8] {
    let mut end = 12;
    while message[end] != 0 {
        end += 1 + usize::from(message[end]);
    }
    &message[12..end + 5]
}

pub fn is_probe(message: &[u8]) -> bool {
    question_of(message) == PROBE_QUESTION
}

pub fn answer_to(request: &[u8]) -> Vec<u8> {
    let question = question_of(request);
    let marker = question.get(1).copied().unwrap_or_default();
    let mut message = vec![request[0], request[1], 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
    message.extend(question);
    message.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 0, 0, marker]);
    message
}

pub fn sent(name: &str) -> Vec<u8> {
    query(name).question
}
