pub mod address;
pub mod doh;
pub mod dot;
mod order;
pub mod plain;
mod server;
mod settings;
mod status;
mod tasks;
mod transport;

#[cfg(test)]
mod address_tests;
#[cfg(test)]
mod doh_tests;
#[cfg(test)]
mod dot_tests;
#[cfg(test)]
mod encrypted_tests;
#[cfg(test)]
mod fake_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod plain_tests;
#[cfg(test)]
mod status_tests;
#[cfg(test)]
mod tls_fake_tests;

use super::wire::{Answer, Query};
use address::Address;
use server::Upstream;
use settings::Settings;
pub use status::LATENCY_SAMPLES;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;
use tokio::runtime::Handle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Unchecked,
    Up,
    Down,
}

pub struct Upstreams {
    runtime: Handle,
    settings: Arc<Settings>,
    servers: RwLock<Vec<Arc<Upstream>>>,
}

impl Upstreams {
    pub fn new(runtime: Handle, addresses: Vec<Address>) -> Self {
        Self::build(runtime, addresses, Settings::default())
    }

    #[cfg(test)]
    pub(crate) fn with_settings(
        runtime: Handle,
        addresses: Vec<Address>,
        settings: Settings,
    ) -> Self {
        Self::build(runtime, addresses, settings)
    }

    fn build(runtime: Handle, addresses: Vec<Address>, settings: Settings) -> Self {
        let upstreams = Self {
            runtime,
            settings: Arc::new(settings),
            servers: RwLock::new(Vec::new()),
        };
        upstreams.replace(addresses);
        upstreams
    }

    pub fn replace(&self, addresses: Vec<Address>) {
        let mut servers = self.servers.write().unwrap_or_else(PoisonError::into_inner);
        *servers = addresses
            .into_iter()
            .map(|address| self.kept_or_started(&servers, address))
            .collect();
    }

    fn kept_or_started(&self, servers: &[Arc<Upstream>], address: Address) -> Arc<Upstream> {
        servers
            .iter()
            .find(|server| server.address == address)
            .cloned()
            .unwrap_or_else(|| Upstream::start(address, &self.runtime, &self.settings))
    }

    pub async fn ask(&self, query: &Query) -> Option<Answer> {
        order::ask(self.servers(), query, &self.settings).await
    }

    pub fn health(&self, address: &Address) -> Health {
        self.servers()
            .iter()
            .find(|server| &server.address == address)
            .map_or(Health::Unchecked, |server| server.status.health())
    }

    pub fn latency(&self, address: &Address) -> Option<Duration> {
        self.servers()
            .iter()
            .find(|server| &server.address == address)?
            .status
            .latency()
    }

    fn servers(&self) -> Vec<Arc<Upstream>> {
        self.servers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
