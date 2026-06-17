//! Shared daemon state, handed to every axum handler as `State<Arc<AppState>>`.
//!
//! In M1 this holds lifecycle + config. M2 adds the librqbit `Session` and the
//! stats store; those fields slot in here without changing the handler
//! signatures.

use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::paths::Paths;

/// Process-wide daemon state.
pub struct AppState {
    /// When the daemon started (for uptime reporting).
    pub started: Instant,
    /// Resolved on-disk paths.
    pub paths: Paths,
    /// Live configuration. The daemon is the **sole writer**; mutations go
    /// through [`AppState::update_config`] so the in-memory copy and the file
    /// stay in lockstep.
    config: RwLock<Config>,
    /// Tripped to begin graceful shutdown (by a signal or `POST /shutdown`).
    pub shutdown: CancellationToken,
}

impl AppState {
    /// Build state from resolved paths, loading config from disk.
    pub fn load(paths: Paths) -> Result<Arc<Self>> {
        let config = Config::load(&paths.config_file())?;
        Ok(Arc::new(Self {
            started: Instant::now(),
            paths,
            config: RwLock::new(config),
            shutdown: CancellationToken::new(),
        }))
    }

    /// A clone of the current config.
    pub async fn config(&self) -> Config {
        self.config.read().await.clone()
    }

    /// Apply a mutation to the config and persist it atomically. The closure
    /// receives a mutable borrow; the write lock is held across the file write
    /// so concurrent `config set` calls serialize cleanly.
    pub async fn update_config<F>(&self, f: F) -> Result<Config>
    where
        F: FnOnce(&mut Config) -> Result<()>,
    {
        let mut guard = self.config.write().await;
        let mut next = guard.clone();
        f(&mut next)?;
        next.save(&self.paths.config_file())?;
        *guard = next.clone();
        Ok(next)
    }

    /// Trigger graceful shutdown.
    pub fn request_shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Seconds since the daemon started.
    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}
