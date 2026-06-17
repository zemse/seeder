//! Shared daemon state, handed to every axum handler as `State<Arc<AppState>>`.
//!
//! Holds lifecycle, config, the librqbit-backed [`Engine`], and the durable
//! [`StatsStore`].

use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::engine::Engine;
use crate::nat::NatStatus;
use crate::paths::Paths;
use crate::stats_store::StatsStore;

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
    /// The torrent engine.
    pub engine: Engine,
    /// Durable down/up accounting.
    pub stats: Arc<StatsStore>,
    /// Latest NAT/reachability snapshot, refreshed by the NAT manager task.
    nat: RwLock<NatStatus>,
    /// Set once the relay egress cap is reached and seeding is halted.
    pub relay_egress_capped: std::sync::atomic::AtomicBool,
    /// Tripped to begin graceful shutdown (by a signal or `POST /shutdown`).
    pub shutdown: CancellationToken,
}

impl AppState {
    /// Boot the engine + stats store from resolved paths and config.
    pub async fn start(paths: Paths) -> Result<Arc<Self>> {
        let config = Config::load(&paths.config_file())?;
        let engine = Engine::start(&paths, &config).await?;
        let stats = Arc::new(StatsStore::open(&paths.stats_db())?);
        Ok(Arc::new(Self {
            started: Instant::now(),
            paths,
            config: RwLock::new(config),
            engine,
            stats,
            nat: RwLock::new(NatStatus::default()),
            relay_egress_capped: std::sync::atomic::AtomicBool::new(false),
            shutdown: CancellationToken::new(),
        }))
    }

    /// A clone of the latest NAT status.
    pub async fn nat(&self) -> NatStatus {
        self.nat.read().await.clone()
    }

    /// Store a fresh NAT status (called by the NAT manager task).
    pub async fn set_nat(&self, status: NatStatus) {
        *self.nat.write().await = status;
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
