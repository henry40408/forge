use super::private::is_private;
use super::resolve::{Dns, Source, Step, Transport};
use super::wire::MAX_QUERY;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const TCP_CONNECTIONS: usize = 128;
const TCP_QUERY_TIME: Duration = Duration::from_secs(10);
const TCP_REPLY_TIME: Duration = Duration::from_secs(10);
const RETRY_PAUSE: Duration = Duration::from_millis(100);

type Admits = fn(IpAddr) -> bool;

pub struct Listeners {
    pub udp: Vec<UdpSocket>,
    pub tcp: Vec<TcpListener>,
}

pub async fn bind(addresses: &[SocketAddr]) -> Result<Listeners, String> {
    let mut listeners = Listeners {
        udp: Vec::new(),
        tcp: Vec::new(),
    };
    for address in addresses {
        let udp = UdpSocket::bind(address)
            .await
            .map_err(|error| format!("cannot listen on {address} over UDP: {error}"))?;
        let tcp = TcpListener::bind(address)
            .await
            .map_err(|error| format!("cannot listen on {address} over TCP: {error}"))?;
        listeners.udp.push(udp);
        listeners.tcp.push(tcp);
    }
    Ok(listeners)
}

pub async fn serve(dns: Arc<Dns>, listeners: Listeners, stop: watch::Receiver<bool>) {
    serve_admitted(dns, listeners, stop, is_private).await;
}

pub(super) async fn serve_admitted(
    dns: Arc<Dns>,
    listeners: Listeners,
    stop: watch::Receiver<bool>,
    admits: Admits,
) {
    let connections = Arc::new(Semaphore::new(TCP_CONNECTIONS));
    let mut servers = JoinSet::new();
    for socket in listeners.udp {
        let server = UdpServer {
            dns: Arc::clone(&dns),
            socket: Arc::new(socket),
            admits,
        };
        servers.spawn(server.serve(stop.clone()));
    }
    for listener in listeners.tcp {
        let server = TcpServer {
            dns: Arc::clone(&dns),
            listener,
            connections: Arc::clone(&connections),
            admits,
        };
        servers.spawn(server.serve(stop.clone()));
    }
    drain(servers).await;
}

struct UdpServer {
    dns: Arc<Dns>,
    socket: Arc<UdpSocket>,
    admits: Admits,
}

impl UdpServer {
    async fn serve(self, stop: watch::Receiver<bool>) {
        let UdpServer {
            dns,
            socket,
            admits,
        } = self;
        let mut buffer = vec![0; MAX_QUERY + 1];
        let mut questions = JoinSet::new();
        let stopped = stopped(stop);
        tokio::pin!(stopped);
        loop {
            let received = tokio::select! {
                biased;
                () = &mut stopped => break,
                received = socket.recv_from(&mut buffer) => received,
            };
            while questions.try_join_next().is_some() {}
            let (length, peer) = match received {
                Ok(received) => received,
                Err(error) => {
                    pause_after("cannot receive a DNS query", error).await;
                    continue;
                }
            };
            if length > MAX_QUERY || !admits(peer.ip()) {
                continue;
            }
            match dns.start(&buffer[..length], source(peer), Transport::Udp) {
                Step::Done(Some(reply)) => send(&socket, &reply, peer).await,
                Step::Done(None) => {}
                Step::AskUpstream(pending) => {
                    let (dns, socket) = (Arc::clone(&dns), Arc::clone(&socket));
                    questions.spawn(async move {
                        let reply = dns.finish(pending).await;
                        send(&socket, &reply, peer).await;
                    });
                }
            }
        }
        drain(questions).await;
    }
}

async fn send(socket: &UdpSocket, reply: &[u8], peer: SocketAddr) {
    let _ = socket.send_to(reply, peer).await;
}

struct TcpServer {
    dns: Arc<Dns>,
    listener: TcpListener,
    connections: Arc<Semaphore>,
    admits: Admits,
}

impl TcpServer {
    async fn serve(self, stop: watch::Receiver<bool>) {
        let mut open = JoinSet::new();
        let stopped = stopped(stop.clone());
        tokio::pin!(stopped);
        loop {
            let accepted = tokio::select! {
                biased;
                () = &mut stopped => break,
                accepted = self.listener.accept() => accepted,
            };
            while open.try_join_next().is_some() {}
            let (stream, peer) = match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    pause_after("cannot accept a DNS connection", error).await;
                    continue;
                }
            };
            if !(self.admits)(peer.ip()) {
                continue;
            }
            let Ok(permit) = Arc::clone(&self.connections).try_acquire_owned() else {
                continue;
            };
            let connection = Connection {
                dns: Arc::clone(&self.dns),
                stream,
                source: source(peer),
            };
            let stop = stop.clone();
            open.spawn(async move {
                connection.serve(stop).await;
                drop(permit);
            });
        }
        drain(open).await;
    }
}

struct Connection {
    dns: Arc<Dns>,
    stream: TcpStream,
    source: Source,
}

impl Connection {
    async fn serve(mut self, stop: watch::Receiver<bool>) {
        let stopped = stopped(stop);
        tokio::pin!(stopped);
        loop {
            let read = tokio::select! {
                biased;
                () = &mut stopped => return,
                read = timeout(TCP_QUERY_TIME, read_query(&mut self.stream)) => read,
            };
            let Ok(Some(query)) = read else {
                return;
            };
            let Some(reply) = self.answer(&query).await else {
                continue;
            };
            let written = timeout(TCP_REPLY_TIME, write_reply(&mut self.stream, &reply)).await;
            if !matches!(written, Ok(Ok(()))) {
                return;
            }
        }
    }

    async fn answer(&self, query: &[u8]) -> Option<Vec<u8>> {
        match self.dns.start(query, self.source, Transport::Stream) {
            Step::Done(reply) => reply,
            Step::AskUpstream(pending) => Some(Arc::clone(&self.dns).finish(pending).await),
        }
    }
}

async fn read_query(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let length = usize::from(stream.read_u16().await.ok()?);
    if length > MAX_QUERY {
        return None;
    }
    let mut query = vec![0; length];
    stream.read_exact(&mut query).await.ok()?;
    Some(query)
}

async fn write_reply(stream: &mut TcpStream, reply: &[u8]) -> std::io::Result<()> {
    let length = u16::try_from(reply.len()).map_err(std::io::Error::other)?;
    let mut framed = Vec::with_capacity(reply.len() + 2);
    framed.extend_from_slice(&length.to_be_bytes());
    framed.extend_from_slice(reply);
    stream.write_all(&framed).await
}

fn source(peer: SocketAddr) -> Source {
    Source::Unregistered(peer.ip().to_canonical())
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn pause_after(what: &str, error: std::io::Error) {
    forge_log::log!("{what}: {error}");
    sleep(RETRY_PAUSE).await;
}

async fn drain(mut tasks: JoinSet<()>) {
    while tasks.join_next().await.is_some() {}
}
