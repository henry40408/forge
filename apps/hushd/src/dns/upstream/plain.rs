use super::transport::{Failure, random_id, read_message, write_message};
use crate::dns::wire::{self, Answer, Query};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::{Instant, timeout, timeout_at};

const MAX_DATAGRAM: usize = 65_535;

#[derive(Clone)]
pub(super) struct Plain {
    server: SocketAddr,
    connect_limit: Duration,
}

struct Question<'a> {
    query: &'a Query,
    id: u16,
    message: Vec<u8>,
}

impl Plain {
    pub fn new(server: SocketAddr, connect_limit: Duration) -> Self {
        Self {
            server,
            connect_limit,
        }
    }

    pub async fn ask(&self, query: &Query, deadline: Instant) -> Result<Answer, Failure> {
        let id = random_id();
        let question = Question {
            query,
            id,
            message: wire::upstream_query(query, id),
        };
        let answer = timeout_at(deadline, self.over_udp(&question))
            .await
            .map_err(|_| Failure::NoReply)?
            .map_err(|_| Failure::Unreachable)?;
        if !answer.truncated {
            return Ok(answer);
        }
        timeout_at(deadline, self.over_tcp(&question))
            .await
            .ok()
            .flatten()
            .ok_or(Failure::NoReply)
    }

    async fn over_udp(&self, question: &Question<'_>) -> io::Result<Answer> {
        let local: IpAddr = match self.server {
            SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        let socket = UdpSocket::bind((local, 0)).await?;
        socket.connect(self.server).await?;
        socket.send(&question.message).await?;
        let mut buffer = vec![0; MAX_DATAGRAM];
        loop {
            let length = socket.recv(&mut buffer).await?;
            let message = buffer[..length].to_vec();
            if let Some(answer) = wire::accept(message, question.query, question.id) {
                return Ok(answer);
            }
        }
    }

    async fn over_tcp(&self, question: &Question<'_>) -> Option<Answer> {
        let connecting = TcpStream::connect(self.server);
        let mut stream = timeout(self.connect_limit, connecting).await.ok()?.ok()?;
        write_message(&mut stream, &question.message).await.ok()?;
        let message = read_message(&mut stream).await.ok()?;
        wire::accept(message, question.query, question.id)
    }
}
