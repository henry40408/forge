use super::address::Address;
use super::doh::Doh;
use super::dot::Dot;
use super::plain::Plain;
use super::settings::Settings;
use super::status::Status;
use crate::dns::wire::{Answer, Query};
use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    NoReply,
    Unreachable,
}

#[derive(Clone)]
pub(super) struct Link {
    pub ips: watch::Receiver<Vec<IpAddr>>,
    pub settings: Arc<Settings>,
    pub runtime: Handle,
    pub status: Arc<Status>,
}

pub(super) enum Transport {
    Plain(Plain),
    Dot(Dot),
    Doh(Doh),
}

impl Transport {
    pub fn new(address: &Address, link: Link) -> Self {
        match address {
            Address::Plain(server) => Transport::Plain(Plain::new(*server, link.settings.connect)),
            Address::Dot { host, port } => Transport::Dot(Dot::new(host, *port, link)),
            Address::Doh { .. } => Transport::Doh(Doh::new(address.to_string(), link)),
        }
    }

    pub fn fresh(&self) -> Self {
        match self {
            Transport::Plain(plain) => Transport::Plain(plain.clone()),
            Transport::Dot(dot) => Transport::Dot(dot.fresh()),
            Transport::Doh(doh) => Transport::Doh(doh.fresh()),
        }
    }

    pub async fn ask(&self, query: &Query, deadline: Instant) -> Result<Answer, Failure> {
        match self {
            Transport::Plain(plain) => plain.ask(query, deadline).await,
            Transport::Dot(dot) => dot.ask(query, deadline).await,
            Transport::Doh(doh) => doh.ask(query, deadline).await,
        }
    }
}

pub(super) fn random_id() -> u16 {
    let mut bytes = [0; 2];
    getrandom::fill(&mut bytes).expect("the system has a random source");
    u16::from_be_bytes(bytes)
}

pub(super) async fn write_message(
    writer: &mut (impl AsyncWrite + Unpin),
    message: &[u8],
) -> io::Result<()> {
    let length = u16::try_from(message.len()).map_err(io::Error::other)?;
    let framed = [&length.to_be_bytes()[..], message].concat();
    writer.write_all(&framed).await?;
    writer.flush().await
}

pub(super) async fn read_message(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let length = reader.read_u16().await?;
    let mut message = vec![0; usize::from(length)];
    reader.read_exact(&mut message).await?;
    Ok(message)
}
