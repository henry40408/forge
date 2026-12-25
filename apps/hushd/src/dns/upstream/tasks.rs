use super::address::Address;
use super::server::Upstream;
use super::status::Status;
use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::sleep;

pub(super) struct Probing {
    pub upstream: Weak<Upstream>,
    pub status: Arc<Status>,
    pub ips: watch::Receiver<Vec<IpAddr>>,
    pub every: Duration,
}

pub(super) struct Lookup {
    pub host: String,
    pub found: watch::Sender<Vec<IpAddr>>,
    pub status: Arc<Status>,
    pub every: Duration,
}

pub(super) fn literal_ips(address: &Address) -> Vec<IpAddr> {
    match address {
        Address::Plain(server) => vec![server.ip()],
        Address::Doh { host, .. } | Address::Dot { host, .. } => host.parse().into_iter().collect(),
    }
}

pub(super) fn host_name(address: &Address) -> Option<String> {
    match address {
        Address::Plain(_) => None,
        Address::Doh { host, .. } | Address::Dot { host, .. } => {
            host.parse::<IpAddr>().is_err().then(|| host.clone())
        }
    }
}

pub(super) async fn keep_probing(mut probing: Probing) {
    let found = probing.ips.wait_for(|ips| !ips.is_empty()).await.is_ok();
    if !found {
        return;
    }
    while let Some(upstream) = probing.upstream.upgrade() {
        upstream.probe().await;
        drop(upstream);
        wait_for_next_probe(&probing.status, probing.every).await;
    }
}

async fn wait_for_next_probe(status: &Status, every: Duration) {
    while !status.is_down() {
        status.suspected.notified().await;
        if !status.is_down() {
            return;
        }
    }
    sleep(every).await;
}

pub(super) async fn keep_looking_up(lookup: Lookup) {
    loop {
        let ips = look_up(&lookup.host).await;
        if !ips.is_empty() {
            lookup.found.send_replace(ips);
            lookup.status.connect_failed.notified().await;
            continue;
        }
        if lookup.found.borrow().is_empty() {
            lookup.status.down();
        }
        sleep(lookup.every).await;
    }
}

async fn look_up(host: &str) -> Vec<IpAddr> {
    let Ok(found) = tokio::net::lookup_host((host, 0)).await else {
        return Vec::new();
    };
    let mut ips: Vec<IpAddr> = found.map(|address| address.ip()).collect();
    ips.sort_by_key(IpAddr::is_ipv6);
    ips.dedup();
    ips
}
