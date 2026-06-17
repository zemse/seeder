//! Logging setup.
//!
//! The daemon owns no terminal, and the TUI owns the terminal exclusively, so
//! **logs never go to stdout/stderr** in normal operation — they go to
//! `~/.seeder/logs/seederd.log`. The log level is controlled by `$SEEDER_LOG`
//! (an `env_logger`/`tracing` filter string, e.g. `seeder=debug,librqbit=info`),
//! defaulting to `info`.

use std::path::Path;

use anyhow::{Context, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

/// Where logs should be written.
pub enum LogSink<'a> {
    /// Append to a file in this directory (the daemon). Returns a guard that
    /// must be kept alive for the lifetime of the process.
    File { dir: &'a Path, file_name: &'a str },
    /// Write to stderr — used by short-lived CLI commands that want to surface
    /// diagnostics to the user directly.
    Stderr,
}

/// Initialize the global tracing subscriber. The returned guard (when present)
/// flushes the non-blocking file writer on drop; keep it alive in `main`.
pub fn init(sink: LogSink<'_>) -> Result<Option<WorkerGuard>> {
    let filter = EnvFilter::try_from_env("SEEDER_LOG").unwrap_or_else(|_| EnvFilter::new("info"));

    match sink {
        LogSink::File { dir, file_name } => {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating log dir {}", dir.display()))?;
            let appender = tracing_appender::rolling::never(dir, file_name);
            let (writer, guard) = tracing_appender::non_blocking(appender);
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(writer)
                .with_ansi(false)
                .init();
            Ok(Some(guard))
        }
        LogSink::Stderr => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .init();
            Ok(None)
        }
    }
}
