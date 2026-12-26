mod connection;

use super::transport::{Failure, Link};
use crate::dns::wire::{self, Answer, Query};
use connection::{Connection, Lost};
use rustls::pki_types::ServerName;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

type Opening = watch::Receiver<Option<Result<Arc<Connection>, Failure>>>;

pub(super) struct Dot {
    server: Arc<Server>,
    current: Mutex<Option<Opening>>,
}

struct Server {
    host: String,
    port: u16,
    link: Link,
}

impl Dot {
    pub fn new(host: &str, port: u16, link: Link) -> Self {
        Self::of(Arc::new(Server {
            host: host.to_owned(),
            port,
            link,
        }))
    }

    pub fn fresh(&self) -> Self {
        Self::of(self.server.clone())
    }

    fn of(server: Arc<Server>) -> Self {
        Self {
            server,
            current: Mutex::new(None),
        }
    }

    pub async fn ask(&self, query: &Query, deadline: Instant) -> Result<Answer, Failure> {
        for _attempt in 0..2 {
            let connection = self.connection(deadline).await?;
            match connection.exchange(query, deadline).await {
                Ok((message, id)) => {
                    return wire::accept(message, query, id).ok_or(Failure::NoReply);
                }
                Err(Lost::NoReply) => return Err(Failure::NoReply),
                Err(Lost::Closed) => {}
            }
        }
        Err(Failure::NoReply)
    }

    async fn connection(&self, deadline: Instant) -> Result<Arc<Connection>, Failure> {
        let mut opening = self.opening();
        let opened = timeout_at(deadline, opening.wait_for(Option::is_some))
            .await
            .map_err(|_| Failure::NoReply)?
            .map_err(|_| Failure::Unreachable)?;
        opened.clone().unwrap_or(Err(Failure::Unreachable))
    }

    fn opening(&self) -> Opening {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(opening) = current.as_ref().filter(|opening| usable(opening)) {
            return opening.clone();
        }
        let (opened, opening) = watch::channel(None);
        let server = self.server.clone();
        self.server.link.runtime.spawn(async move {
            let connection = server.connect().await;
            if connection.is_err() {
                server.link.status.unreachable();
            }
            let _ = opened.send(Some(connection));
        });
        *current = Some(opening.clone());
        opening
    }
}

fn usable(opening: &Opening) -> bool {
    match &*opening.borrow() {
        None => opening.has_changed().is_ok(),
        Some(Ok(connection)) => !connection.is_closed(),
        Some(Err(_)) => false,
    }
}

impl Server {
    async fn connect(&self) -> Result<Arc<Connection>, Failure> {
        let ips = self.link.ips.borrow().clone();
        for ip in ips {
            let limit = self.link.settings.connect;
            if let Ok(Some(stream)) = timeout(limit, self.handshake(ip)).await {
                return Ok(Connection::start(stream, &self.link.runtime));
            }
        }
        Err(Failure::Unreachable)
    }

    async fn handshake(&self, ip: IpAddr) -> Option<TlsStream<TcpStream>> {
        let name = ServerName::try_from(self.host.clone()).ok()?;
        let stream = TcpStream::connect((ip, self.port)).await.ok()?;
        let connector = TlsConnector::from(Arc::new(self.link.settings.tls()));
        connector.connect(name, stream).await.ok()
    }
}
