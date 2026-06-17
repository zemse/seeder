//! `seeder` — a single binary that is a CLI, a background daemon, and a TUI for
//! easy friend-to-friend sharing of large files over BitTorrent.
//!
//! See PLAN.md / RESEARCH.md for the design. This `main` parses the CLI and
//! dispatches; the daemon, engine, and TUI live in their own modules and are
//! filled in across the milestones.

mod cli;
mod client;
mod config;
mod daemon;
mod logging;
mod paths;
mod protocol;

use std::time::Duration;

use anyhow::Result;
use clap::Parser;

use crate::cli::{Cli, Command, ConfigCommand, DaemonCommand};
use crate::client::DaemonClient;
use crate::config::Config;
use crate::paths::Paths;

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // The async runtime is needed by most commands (daemon IPC, engine). We
    // build it explicitly rather than via `#[tokio::main]` so the future TUI
    // can opt out and own the main thread if needed.
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run(cli))
}

async fn run(cli: Cli) -> Result<()> {
    let paths = Paths::resolve()?;

    // The detached daemon manages its own file logging; the TUI owns the
    // terminal exclusively. Every other (short-lived) CLI command may log
    // diagnostics to stderr, gated by $SEEDER_LOG (default: quiet at `info`).
    let is_daemon = matches!(cli.command, Some(Command::DaemonForeground));
    let is_tui = cli.command.is_none() && cli.source.is_none();
    if !is_daemon && !is_tui {
        let _ = logging::init(logging::LogSink::Stderr);
    }

    // `seeder <magnet>` shorthand and bare `seeder` (TUI).
    let Some(command) = cli.command else {
        return match cli.source {
            Some(src) => cmd_add_shorthand(&paths, src).await,
            None => cmd_tui(&paths).await,
        };
    };

    match command {
        Command::Version => {
            println!("seeder {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }

        Command::Config(c) => cmd_config(&paths, c).await,
        Command::Daemon(c) => cmd_daemon(&paths, c).await,

        // The internal detached-daemon entrypoint.
        Command::DaemonForeground => daemon::run_foreground(paths).await,

        Command::Ls(_) => cmd_ls(&paths).await,
        Command::Status(args) => cmd_status(&paths, args.watch).await,

        // --- engine commands: wired to the session in M2 ---
        Command::Add(_)
        | Command::Pause { .. }
        | Command::Resume { .. }
        | Command::Remove { .. }
        | Command::Info { .. }
        | Command::Stats(_)
        | Command::Magnet { .. }
        | Command::Recheck { .. }
        | Command::Files(_)
        | Command::Share(_)
        | Command::Relay(_) => not_yet_implemented(),
    }
}

/// `seeder daemon start|stop|status|restart`.
async fn cmd_daemon(paths: &Paths, cmd: DaemonCommand) -> Result<()> {
    match cmd {
        DaemonCommand::Start => {
            let client = DaemonClient::ensure_running(paths).await?;
            let h = client.health().await?;
            println!("daemon running (pid {}, up {}s)", h.pid, h.uptime_secs);
            Ok(())
        }
        DaemonCommand::Status => match DaemonClient::connect_existing(paths).await {
            Some(c) => {
                let h = c.health().await?;
                println!(
                    "running — pid {}, uptime {}s, {} torrents, relay {}",
                    h.pid,
                    h.uptime_secs,
                    h.num_torrents,
                    if h.relay_enabled { "on" } else { "off" }
                );
                Ok(())
            }
            None => {
                println!("not running");
                Ok(())
            }
        },
        DaemonCommand::Stop => {
            match DaemonClient::connect_existing(paths).await {
                Some(c) => {
                    c.shutdown().await?;
                    wait_until_down(paths).await;
                    println!("daemon stopped");
                }
                None => println!("not running"),
            }
            Ok(())
        }
        DaemonCommand::Restart => {
            if let Some(c) = DaemonClient::connect_existing(paths).await {
                c.shutdown().await?;
                wait_until_down(paths).await;
            }
            let client = DaemonClient::ensure_running(paths).await?;
            let h = client.health().await?;
            println!("daemon restarted (pid {}, up {}s)", h.pid, h.uptime_secs);
            Ok(())
        }
    }
}

/// Poll until the daemon stops answering (bounded), so callers don't race a
/// shutting-down daemon against a fresh start.
async fn wait_until_down(paths: &Paths) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while DaemonClient::connect_existing(paths).await.is_some() {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `seeder ls` — list torrents (auto-starts the daemon).
async fn cmd_ls(paths: &Paths) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let list = client.list_torrents().await?;
    if list.torrents.is_empty() {
        println!("no torrents");
        return Ok(());
    }
    println!("{:<40} {:>10} {:>6}  {}", "NAME", "SIZE", "PROG", "STATE");
    for t in &list.torrents {
        println!(
            "{:<40} {:>10} {:>5.0}%  {:?}",
            truncate(&t.name, 40),
            t.size_bytes,
            t.progress * 100.0,
            t.state
        );
    }
    Ok(())
}

/// `seeder status [--watch]` — daemon + global throughput.
async fn cmd_status(paths: &Paths, watch: bool) -> Result<()> {
    let Some(client) = DaemonClient::connect_existing(paths).await else {
        println!("daemon: not running");
        return Ok(());
    };

    let h = client.health().await?;
    let s = client.stats().await?;
    println!("daemon: running (pid {}, up {}s)", h.pid, h.uptime_secs);
    print_global_stats(&s);

    if watch {
        // Stream live ticks until the connection ends or the user interrupts.
        use futures_util::StreamExt;
        let mut events = std::pin::pin!(client.events().await?);
        while let Some(item) = events.next().await {
            match item {
                Ok(s) => print_global_stats(&s),
                Err(e) => {
                    eprintln!("stream ended: {e:#}");
                    break;
                }
            }
        }
    }
    Ok(())
}

fn print_global_stats(s: &protocol::GlobalStats) {
    println!(
        "torrents: {} ({} active)   ↓ {} B/s  ↑ {} B/s",
        s.num_torrents, s.num_active, s.down_bps, s.up_bps
    );
}

/// `seeder config get|set|list|edit`.
///
/// When the daemon is running, mutations route through it (it is the sole
/// writer). When it is down, we read/write the file directly — the daemon will
/// load the file on its next start.
async fn cmd_config(paths: &Paths, cmd: ConfigCommand) -> Result<()> {
    let path = paths.config_file();
    let daemon = DaemonClient::connect_existing(paths).await;

    match cmd {
        ConfigCommand::List => {
            let cfg = match &daemon {
                Some(c) => c.get_config().await?,
                None => Config::load(&path)?,
            };
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        ConfigCommand::Get { key } => {
            let cfg = match &daemon {
                Some(c) => c.get_config().await?,
                None => Config::load(&path)?,
            };
            println!("{}", cfg.get_field(&key)?);
            Ok(())
        }
        ConfigCommand::Set { key, value } => {
            match &daemon {
                Some(c) => {
                    c.set_config(&key, &value).await?;
                }
                None => {
                    let mut cfg = Config::load(&path)?;
                    cfg.set_field(&key, &value)?;
                    cfg.save(&path)?;
                }
            }
            println!("{key} = {value}");
            Ok(())
        }
        ConfigCommand::Edit => {
            if !path.exists() {
                Config::load(&path)?.save(&path)?;
            }
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
            let status = std::process::Command::new(&editor).arg(&path).status()?;
            if !status.success() {
                anyhow::bail!("editor {editor} exited with {status}");
            }
            Config::load(&path)?; // validate it still parses
            if daemon.is_some() {
                eprintln!(
                    "note: restart the daemon for edits to take effect (seeder daemon restart)"
                );
            }
            Ok(())
        }
    }
}

async fn cmd_add_shorthand(_paths: &Paths, _src: String) -> Result<()> {
    not_yet_implemented()
}

async fn cmd_tui(_paths: &Paths) -> Result<()> {
    not_yet_implemented()
}

fn not_yet_implemented() -> Result<()> {
    anyhow::bail!("not yet implemented — this command lands in a later milestone")
}

/// Truncate a string to `max` chars, adding an ellipsis when cut.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
