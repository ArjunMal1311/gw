//! `gw serve`: load the services and keys, connect the store, open the port, and run
//! until Ctrl-C.

use std::sync::Arc;

use gw_core::call_log::CallLog;
use gw_core::clock::SystemClock;
use gw_core::config_dir::ConfigDir;
use gw_core::settings::{Settings, StoreKind};
use gw_core::store::{MemoryStore, RedisStore, Store, StoreError};
use gw_server::app::build_app;
use gw_server::commands::CommandResult;
use gw_server::proxy::Gateway;
use tokio::net::TcpListener;

pub async fn serve() -> CommandResult {
    let settings = Settings::from_env()?; // `?` returns early with the error if it fails
    let dir = ConfigDir::resolve(|name| std::env::var(name).ok())?;
    let store = open_store(&settings).await?;
    let mut gateway = Gateway::load(&dir, store, Arc::new(SystemClock))?;
    match CallLog::resolve(|name| std::env::var(name).ok()) {
        Some(log) => {
            tracing::info!(dir = %log.dir().display(), "call log");
            gateway = gateway.with_log(log);
        }
        None => tracing::warn!("no HOME or GW_LOG_DIR: calls will not be logged"),
    }

    let mut count = 0;
    for service in gateway.services() {
        count += 1;
        tracing::info!(service = %service.name, keys = service.key_ids.len(), "service loaded");
    }
    if count == 0 {
        tracing::warn!("no services configured yet: try `gw service add gemini`");
    }

    let listener = TcpListener::bind(settings.addr()).await?;
    tracing::info!(addr = %settings.addr(), "gw listening");
    axum::serve(listener, build_app(Arc::new(gateway)))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// The store `GW_STORE` asks for. Redis is checked straight away, so a stopped Redis
/// is reported at start-up rather than on the first request. (The URL is not printed:
/// it may contain a password.)
async fn open_store(settings: &Settings) -> Result<Arc<dyn Store>, String> {
    let fail =
        |e: StoreError| format!("cannot use Redis ({e}). Is Redis running? Or set GW_STORE=memory");
    match settings.store {
        StoreKind::Memory => {
            tracing::info!("store: memory (forgotten on restart)");
            Ok(Arc::new(MemoryStore::new()))
        }
        StoreKind::Redis => {
            let store = RedisStore::connect(&settings.redis_url)
                .await
                .map_err(fail)?;
            store.ping().await.map_err(fail)?;
            tracing::info!("store: redis");
            Ok(Arc::new(store))
        }
    }
}

/// Resolves when the user presses Ctrl-C, letting in-flight requests finish first.
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}
