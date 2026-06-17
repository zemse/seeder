//! The background daemon (`seederd`): owns the engine and serves the thin
//! client over a Unix socket.
//!
//! Lifecycle: acquire the single-instance lock → init file logging → bind the
//! socket (`0600`) → install signal handlers → serve axum with graceful
//! shutdown → clean up the socket and pidfile.

mod lifecycle;
mod routes;
mod sampler;
mod state;

use std::os::unix::fs::PermissionsExt;

use anyhow::{Context, Result};
use tokio::signal::unix::{signal, SignalKind};
use tracing::{info, warn};

use crate::logging::{self, LogSink};
use crate::paths::Paths;

use self::lifecycle::LockResult;
use self::state::AppState;

/// Run the daemon in the foreground. This is the `seeder __daemon` entrypoint;
/// the auto-start path re-execs the binary into it, detached.
///
/// Returns `Ok(())` (exit 0) if another daemon already holds the lock — the
/// caller's job is "ensure a daemon is running", and one already is.
pub async fn run_foreground(paths: Paths) -> Result<()> {
    paths.ensure_dirs()?;

    // Acquire the single-instance lock *before* logging so two daemons don't
    // interleave into the same logfile.
    let _lock = match lifecycle::acquire(&paths.pid_file())? {
        LockResult::Acquired(lock) => lock,
        LockResult::AlreadyRunning { pid } => {
            // Not an error: a daemon already serves the socket.
            eprintln!(
                "seederd already running{}",
                pid.map(|p| format!(" (pid {p})")).unwrap_or_default()
            );
            return Ok(());
        }
    };

    let _log_guard = logging::init(LogSink::File {
        dir: &paths.logs(),
        file_name: "seederd.log",
    })?;

    info!(
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        "seederd starting"
    );

    let state = AppState::start(paths.clone()).await?;

    // Bind the socket. We hold the instance lock, so any existing socket file
    // is stale (a previous crash) and safe to remove.
    let sock_path = paths.socket();
    if sock_path.exists() {
        std::fs::remove_file(&sock_path)
            .with_context(|| format!("removing stale socket {}", sock_path.display()))?;
    }
    let listener = tokio::net::UnixListener::bind(&sock_path)
        .with_context(|| format!("binding socket {}", sock_path.display()))?;
    std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))
        .context("chmod 0600 on socket")?;
    info!(socket = %sock_path.display(), "listening");

    // Trip the shutdown token on SIGINT/SIGTERM.
    spawn_signal_handler(state.shutdown.clone());

    // Start the durable stats sampler and the NAT manager.
    tokio::spawn(sampler::run(state.clone()));
    spawn_nat_manager(state.clone());

    let app = routes::router(state.clone());
    let shutdown_state = state.clone();
    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown_state.shutdown.cancelled().await })
        .await
        .context("axum serve");

    info!("seederd shutting down");

    // Best-effort cleanup. The flock is released when `_lock` drops; remove the
    // socket and pidfile so the next start is clean.
    if let Err(e) = std::fs::remove_file(&sock_path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            warn!(error = %e, "removing socket on shutdown");
        }
    }
    let _ = std::fs::remove_file(paths.pid_file());

    serve_result
}

/// Spawn the NAT manager: probe reachability at startup and re-map the gateway
/// port periodically (renewing the lease) until shutdown.
fn spawn_nat_manager(state: std::sync::Arc<AppState>) {
    use std::time::Duration;
    tokio::spawn(async move {
        loop {
            let enable = state.config().await.nat.upnp;
            let status = match state.engine.listen_port() {
                Some(port) => crate::nat::probe(port, enable).await,
                None => crate::nat::NatStatus {
                    note: "engine not listening yet".into(),
                    ..Default::default()
                },
            };
            state.set_nat(status).await;

            // Re-map well before the 1h UPnP/PCP lease expires.
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(25 * 60)) => {}
            }
        }
    });
}

/// Spawn a task that cancels `token` on the first SIGINT or SIGTERM.
fn spawn_signal_handler(token: tokio_util::sync::CancellationToken) {
    tokio::spawn(async move {
        let mut sigint = match signal(SignalKind::interrupt()) {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "installing SIGINT handler");
                return;
            }
        };
        let mut sigterm = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "installing SIGTERM handler");
                return;
            }
        };
        tokio::select! {
            _ = sigint.recv() => info!("received SIGINT"),
            _ = sigterm.recv() => info!("received SIGTERM"),
        }
        token.cancel();
    });
}
