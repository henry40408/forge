use super::address::Address;
use super::settings::Settings;
use super::status::Status;
use super::tasks;
use super::transport::{self, Failure, Transport};
use crate::dns::wire::{self, Answer, Query};
use std::net::IpAddr;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

pub(super) struct Upstream {
    pub address: Address,
    pub status: Arc<Status>,
    ips: watch::Receiver<Vec<IpAddr>>,
    transport: RwLock<Arc<Transport>>,
    settings: Arc<Settings>,
    tasks: OnceLock<Vec<AbortHandle>>,
}

impl Upstream {
    pub fn start(address: Address, runtime: &Handle, settings: &Arc<Settings>) -> Arc<Self> {
        let status = Arc::new(Status::new());
        let (found, ips) = watch::channel(tasks::literal_ips(&address));
        let link = transport::Link {
            ips: ips.clone(),
            settings: settings.clone(),
            runtime: runtime.clone(),
            status: status.clone(),
        };
        let upstream = Arc::new(Self {
            transport: RwLock::new(Arc::new(Transport::new(&address, link))),
            address,
            status,
            ips,
            settings: settings.clone(),
            tasks: OnceLock::new(),
        });
        upstream.spawn_tasks(runtime, found);
        upstream
    }

    fn spawn_tasks(self: &Arc<Self>, runtime: &Handle, found: watch::Sender<Vec<IpAddr>>) {
        let prober = tasks::keep_probing(tasks::Probing {
            upstream: Arc::downgrade(self),
            status: self.status.clone(),
            ips: self.ips.clone(),
            every: self.settings.probe_every,
        });
        let mut handles = vec![runtime.spawn(prober).abort_handle()];
        if let Some(host) = tasks::host_name(&self.address) {
            let lookup = tasks::keep_looking_up(tasks::Lookup {
                host,
                found,
                status: self.status.clone(),
                every: self.settings.lookup_every,
            });
            handles.push(runtime.spawn(lookup).abort_handle());
        }
        let _ = self.tasks.set(handles);
    }

    pub fn has_address(&self) -> bool {
        !self.ips.borrow().is_empty()
    }

    pub async fn ask(&self, query: &Query, deadline: Instant) -> Option<Answer> {
        let asked = Instant::now();
        match self.transport().ask(query, deadline).await {
            Ok(answer) => {
                self.status.answered(asked.elapsed());
                Some(answer)
            }
            Err(Failure::NoReply) => {
                self.status.silent();
                None
            }
            Err(Failure::Unreachable) => {
                self.status.unreachable();
                None
            }
        }
    }

    pub async fn probe(&self) {
        let fresh = self.transport().fresh();
        let query = wire::probe_query(transport::random_id());
        let deadline = Instant::now() + self.settings.probe;
        let Err(failure) = fresh.ask(&query, deadline).await else {
            return self.status.probe_replied();
        };
        self.status.down();
        if failure == Failure::Unreachable {
            self.status.connect_failed.notify_one();
        }
        self.drop_connections();
    }

    fn transport(&self) -> Arc<Transport> {
        self.transport
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn drop_connections(&self) {
        let mut transport = self
            .transport
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *transport = Arc::new(transport.fresh());
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        for task in self.tasks.get().into_iter().flatten() {
            task.abort();
        }
    }
}
