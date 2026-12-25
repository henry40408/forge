use rustls::crypto::aws_lc_rs;
use rustls::{ClientConfig, RootCertStore};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct Settings {
    pub roots: Arc<RootCertStore>,
    pub attempt: Duration,
    pub question: Duration,
    pub connect: Duration,
    pub keep_alive: Duration,
    pub probe: Duration,
    pub probe_every: Duration,
    pub lookup_every: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        let roots = webpki_roots::TLS_SERVER_ROOTS.iter().cloned();
        Self {
            roots: Arc::new(RootCertStore::from_iter(roots)),
            attempt: Duration::from_secs(2),
            question: Duration::from_secs(5),
            connect: Duration::from_secs(1),
            keep_alive: Duration::from_secs(1),
            probe: Duration::from_secs(2),
            probe_every: Duration::from_secs(15),
            lookup_every: Duration::from_secs(15),
        }
    }
}

impl Settings {
    pub fn tls(&self) -> ClientConfig {
        ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("aws-lc-rs supports the default TLS versions")
            .with_root_certificates(self.roots.clone())
            .with_no_client_auth()
    }
}
