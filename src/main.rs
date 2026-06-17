//! `seeder` — a single binary that is a CLI, a background daemon, and a TUI for
//! easy friend-to-friend sharing of large files over BitTorrent.
//!
//! See PLAN.md / RESEARCH.md for the design. This `main` parses the CLI and
//! dispatches; the daemon, engine, and TUI live in their own modules and are
//! filled in across the milestones.

mod cli;
mod config;
// These modules carry infrastructure consumed by the daemon/engine in M1–M2;
// the `allow` is removed as each accessor gains its first caller.
#[allow(dead_code)]
mod logging;
#[allow(dead_code)]
mod paths;

use anyhow::Result;
use clap::Parser;

use crate::cli::{Cli, Command, ConfigCommand};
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

        Command::Config(c) => cmd_config(&paths, c),

        // --- engine/daemon commands: implemented in later milestones ---
        Command::Add(_)
        | Command::Ls(_)
        | Command::Status(_)
        | Command::Pause { .. }
        | Command::Resume { .. }
        | Command::Remove { .. }
        | Command::Info { .. }
        | Command::Stats(_)
        | Command::Magnet { .. }
        | Command::Recheck { .. }
        | Command::Files(_)
        | Command::Share(_)
        | Command::Relay(_)
        | Command::Daemon(_) => not_yet_implemented(),

        Command::DaemonForeground => {
            // The detached daemon entrypoint; wired up in M1.
            not_yet_implemented()
        }
    }
}

/// `seeder config get|set|list|edit` — operates directly on the on-disk file.
///
/// NOTE: once the daemon exists (M1) and is running, mutating commands route
/// through the socket so the daemon (sole writer) applies them live. Until
/// then — and when the daemon is down — we read/write the file directly.
fn cmd_config(paths: &Paths, cmd: ConfigCommand) -> Result<()> {
    let path = paths.config_file();
    match cmd {
        ConfigCommand::List => {
            let cfg = Config::load(&path)?;
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        ConfigCommand::Get { key } => {
            let cfg = Config::load(&path)?;
            let value = config_get(&cfg, &key)?;
            println!("{value}");
            Ok(())
        }
        ConfigCommand::Set { key, value } => {
            let mut cfg = Config::load(&path)?;
            config_set(&mut cfg, &key, &value)?;
            cfg.save(&path)?;
            println!("{key} = {value}");
            Ok(())
        }
        ConfigCommand::Edit => {
            // Make sure a file exists to edit, then hand off to $EDITOR.
            if !path.exists() {
                Config::load(&path)?.save(&path)?;
            }
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
            let status = std::process::Command::new(&editor).arg(&path).status()?;
            if !status.success() {
                anyhow::bail!("editor {editor} exited with {status}");
            }
            // Validate the edited file parses.
            Config::load(&path)?;
            Ok(())
        }
    }
}

/// Read a single dotted config key. Kept as an explicit match (rather than a
/// reflective walk) so the supported keys are obvious and typo-proof.
fn config_get(cfg: &Config, key: &str) -> Result<String> {
    let v = match key {
        "download_dir" => cfg.download_dir.clone(),
        "listen_ports" => cfg.listen_ports.clone(),
        "idle_shutdown" => cfg.idle_shutdown.clone(),
        "limits.download" => cfg.limits.download.clone(),
        "limits.upload" => cfg.limits.upload.clone(),
        "stats.sample_interval" => cfg.stats.sample_interval.clone(),
        "stats.retention" => cfg.stats.retention.clone(),
        "nat.upnp" => cfg.nat.upnp.to_string(),
        "relay.enabled" => cfg.relay.enabled.to_string(),
        "relay.announce_ip" => cfg.relay.announce_ip.clone(),
        "relay.bind" => cfg.relay.bind.clone(),
        "relay.retention" => cfg.relay.retention.clone(),
        "relay.egress_cap" => cfg.relay.egress_cap.clone(),
        "relay.allow" => cfg.relay.allow.join(","),
        other => anyhow::bail!("unknown config key: {other}"),
    };
    Ok(v)
}

/// Set a single dotted config key from its string representation.
fn config_set(cfg: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "download_dir" => cfg.download_dir = value.to_string(),
        "listen_ports" => cfg.listen_ports = value.to_string(),
        "idle_shutdown" => cfg.idle_shutdown = value.to_string(),
        "limits.download" => cfg.limits.download = value.to_string(),
        "limits.upload" => cfg.limits.upload = value.to_string(),
        "stats.sample_interval" => cfg.stats.sample_interval = value.to_string(),
        "stats.retention" => cfg.stats.retention = value.to_string(),
        "nat.upnp" => cfg.nat.upnp = parse_bool(value)?,
        "relay.enabled" => cfg.relay.enabled = parse_bool(value)?,
        "relay.announce_ip" => cfg.relay.announce_ip = value.to_string(),
        "relay.bind" => cfg.relay.bind = value.to_string(),
        "relay.retention" => cfg.relay.retention = value.to_string(),
        "relay.egress_cap" => cfg.relay.egress_cap = value.to_string(),
        "relay.allow" => {
            cfg.relay.allow = value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        other => anyhow::bail!("unknown config key: {other}"),
    }
    Ok(())
}

fn parse_bool(s: &str) -> Result<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        other => anyhow::bail!("expected a boolean, got {other:?}"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_get_set_round_trip() {
        let mut cfg = Config::default();
        config_set(&mut cfg, "limits.upload", "2M").unwrap();
        assert_eq!(config_get(&cfg, "limits.upload").unwrap(), "2M");

        config_set(&mut cfg, "nat.upnp", "off").unwrap();
        assert_eq!(config_get(&cfg, "nat.upnp").unwrap(), "false");

        config_set(&mut cfg, "relay.allow", "aaa, bbb ,ccc").unwrap();
        assert_eq!(cfg.relay.allow, vec!["aaa", "bbb", "ccc"]);
        assert_eq!(config_get(&cfg, "relay.allow").unwrap(), "aaa,bbb,ccc");
    }

    #[test]
    fn unknown_key_errors() {
        let cfg = Config::default();
        assert!(config_get(&cfg, "nope").is_err());
        let mut cfg = cfg;
        assert!(config_set(&mut cfg, "nope", "x").is_err());
    }
}
