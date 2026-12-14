//! Everything the proxy needs, loaded once at start-up. Edit a service or add a key?
//! Restart `gw serve` to pick it up.

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use gw_core::call_log::{CallLog, CallRecord};
use gw_core::clock::Clock;
use gw_core::config_dir::ConfigDir;
use gw_core::credential::Credential;
use gw_core::policy::ServiceRules;
use gw_core::service::ServiceConfig;
use gw_core::store::Store;
use reqwest::redirect::Policy;

use crate::constants::CONNECT_TIMEOUT_SECONDS;

/// One service, ready to use: its settings, compiled rules and keys.
pub struct LiveService {
    pub name: String,
    pub config: ServiceConfig,
    pub rules: ServiceRules,
    keys: Vec<Credential>,
    /// The keys' ids, in the same order. The store only ever sees these.
    pub key_ids: Vec<String>,
}

impl LiveService {
    /// Fails only if one of the service's patterns is not a valid regex.
    pub fn new(
        name: impl Into<String>,
        config: ServiceConfig,
        keys: Vec<Credential>,
    ) -> Result<LiveService, String> {
        let rules = ServiceRules::new(&config).map_err(|e| e.to_string())?;
        let key_ids = keys.iter().map(Credential::id).collect();
        Ok(LiveService {
            name: name.into(),
            config,
            rules,
            keys,
            key_ids,
        })
    }

    pub fn credential(&self, key_id: &str) -> Option<&Credential> {
        self.key_ids
            .iter()
            .position(|id| id == key_id)
            .map(|index| &self.keys[index])
    }

    pub fn keys(&self) -> &[Credential] {
        &self.keys
    }
}

pub struct Gateway {
    services: BTreeMap<String, Arc<LiveService>>,
    pub store: Arc<dyn Store>,
    pub clock: Arc<dyn Clock>,
    pub http: reqwest::Client,
    /// Where each call is recorded; `None` records nothing.
    log: Option<Arc<CallLog>>,
}

impl Gateway {
    /// A gateway with no services yet.
    pub fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>) -> Result<Gateway, reqwest::Error> {
        let http = reqwest::Client::builder()
            // A proxy passes redirects back to the caller instead of following them.
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECONDS))
            .build()?;
        Ok(Gateway {
            services: BTreeMap::new(),
            store,
            clock,
            http,
            log: None,
        })
    }

    pub fn with_log(mut self, log: CallLog) -> Gateway {
        self.log = Some(Arc::new(log));
        self
    }

    pub fn log(&self) -> Option<&CallLog> {
        self.log.as_deref()
    }

    /// Add a record to the call log, without making the request wait for the disk.
    /// A failed write is reported in the server's output, never to the caller.
    pub fn record(&self, record: CallRecord) {
        let Some(log) = self.log.clone() else {
            return;
        };
        tokio::task::spawn_blocking(move || {
            if let Err(e) = log.append(&record) {
                tracing::warn!(error = %e, "could not write the call log");
            }
        });
    }

    pub fn with_service(mut self, service: LiveService) -> Gateway {
        self.services
            .insert(service.name.clone(), Arc::new(service));
        self
    }

    /// Every service in the config folder, with its keys. A broken service file stops
    /// start-up with a message naming it, rather than being silently skipped.
    pub fn load(
        dir: &ConfigDir,
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
    ) -> Result<Gateway, Box<dyn Error>> {
        let mut gateway = Gateway::new(store, clock)?;
        for name in dir.list_services()? {
            let config = dir.load_service(&name)?;
            let keys = dir.load_keys(&name)?;
            let service = LiveService::new(name.clone(), config, keys)
                .map_err(|e| format!("service `{name}`: {e}"))?;
            gateway = gateway.with_service(service);
        }
        Ok(gateway)
    }

    pub fn service(&self, name: &str) -> Option<Arc<LiveService>> {
        self.services.get(name).cloned()
    }

    pub fn services(&self) -> impl Iterator<Item = &Arc<LiveService>> {
        self.services.values()
    }
}
