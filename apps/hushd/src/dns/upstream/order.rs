use super::server::Upstream;
use super::settings::Settings;
use crate::dns::wire::{Answer, Query, REFUSED};
use std::sync::Arc;
use tokio::time::Instant;

pub(super) async fn ask(
    servers: Vec<Arc<Upstream>>,
    query: &Query,
    settings: &Settings,
) -> Option<Answer> {
    let end = Instant::now() + settings.question;
    let servers = askable(servers);
    let mut refusal = None;
    for (position, server) in servers.iter().enumerate() {
        let now = Instant::now();
        if now >= end {
            break;
        }
        let last = position + 1 == servers.len();
        let deadline = if last {
            end
        } else {
            end.min(now + settings.attempt)
        };
        match server.ask(query, deadline).await {
            Some(answer) if answer.rcode == REFUSED => refusal = Some(answer),
            Some(answer) => return Some(answer),
            None => {}
        }
    }
    refusal
}

fn askable(mut servers: Vec<Arc<Upstream>>) -> Vec<Arc<Upstream>> {
    servers.retain(|server| server.has_address());
    if servers.iter().all(|server| server.status.is_down()) {
        return servers;
    }
    servers.retain(|server| !server.status.is_down());
    servers
}
