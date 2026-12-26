use super::transport::{Failure, Link, random_id};
use crate::dns::wire::{self, Answer, Query};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, StatusCode, header, redirect};
use std::net::{IpAddr, SocketAddr};
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};

const DNS_MESSAGE: &str = "application/dns-message";
const MAX_BODY: usize = 65_535;

pub(super) struct Doh {
    url: String,
    link: Link,
    client: Client,
}

struct Found(watch::Receiver<Vec<IpAddr>>);

enum PostError {
    Silent,
    Unreachable,
    Broken,
    Rejected,
}

impl Resolve for Found {
    fn resolve(&self, _: Name) -> Resolving {
        let addresses: Vec<SocketAddr> = self
            .0
            .borrow()
            .iter()
            .map(|ip| SocketAddr::new(*ip, 0))
            .collect();
        let addresses: Addrs = Box::new(addresses.into_iter());
        Box::pin(std::future::ready(Ok(addresses)))
    }
}

impl Doh {
    pub fn new(url: String, link: Link) -> Self {
        let client = client(&link);
        Self { url, link, client }
    }

    pub fn fresh(&self) -> Self {
        Self::new(self.url.clone(), self.link.clone())
    }

    pub async fn ask(&self, query: &Query, deadline: Instant) -> Result<Answer, Failure> {
        let id = random_id();
        let message = wire::upstream_query(query, id);
        let reply = timeout_at(deadline, self.post_with_repeat(message))
            .await
            .map_err(|_| Failure::NoReply)??;
        wire::accept(reply, query, id).ok_or(Failure::NoReply)
    }

    async fn post_with_repeat(&self, message: Vec<u8>) -> Result<Vec<u8>, Failure> {
        let mut outcome = self.post(message.clone()).await;
        if matches!(outcome, Err(PostError::Unreachable | PostError::Broken)) {
            outcome = self.post(message).await;
        }
        outcome.map_err(|error| match error {
            PostError::Silent | PostError::Unreachable => Failure::Unreachable,
            PostError::Broken | PostError::Rejected => Failure::NoReply,
        })
    }

    async fn post(&self, message: Vec<u8>) -> Result<Vec<u8>, PostError> {
        let mut response = self
            .client
            .post(&self.url)
            .header(header::CONTENT_TYPE, DNS_MESSAGE)
            .header(header::ACCEPT, DNS_MESSAGE)
            .body(message)
            .send()
            .await?;
        if response.status() != StatusCode::OK {
            return Err(PostError::Rejected);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(PostError::Rejected);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

impl From<reqwest::Error> for PostError {
    fn from(error: reqwest::Error) -> Self {
        match (error.is_connect(), error.is_timeout()) {
            (true, true) => PostError::Silent,
            (true, false) => PostError::Unreachable,
            (false, _) => PostError::Broken,
        }
    }
}

fn client(link: &Link) -> Client {
    let settings = &link.settings;
    let mut tls = settings.tls();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .connect_timeout(settings.connect)
        .http2_keep_alive_interval(settings.keep_alive)
        .http2_keep_alive_timeout(settings.keep_alive)
        .dns_resolver(Found(link.ips.clone()))
        .build()
        .expect("the DoH client settings are valid")
}
