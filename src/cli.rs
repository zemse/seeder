//! Command-line surface (clap derive).
//!
//! Mirrors PLAN.md "CLI surface". Two special top-level behaviors:
//!
//! * `seeder` with **no arguments** opens the TUI.
//! * `seeder <magnet|url|.torrent>` with no subcommand is shorthand for
//!   `seeder add <src>` and "just works" (auto-starts the daemon).
//!
//! clap resolves the ambiguity for us: if the first token matches a known
//! subcommand it is parsed as such, otherwise it falls through to the optional
//! `source` positional.

use clap::{Args, Parser, Subcommand};

/// A pure-Rust BitTorrent client for easy friend-to-friend sharing of large
/// files via magnet links.
#[derive(Debug, Parser)]
#[command(
    name = "seeder",
    version,
    about,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Magnet link, http(s) URL, or path to a `.torrent` — shorthand for `add`.
    #[arg(value_name = "MAGNET|URL|FILE")]
    pub source: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Add a torrent (magnet / URL / .torrent); starts unless `--paused`.
    Add(AddArgs),

    /// List torrents (table or JSON).
    Ls(LsArgs),

    /// Overall daemon + per-torrent status.
    Status(StatusArgs),

    /// Pause a torrent (or `all`).
    Pause {
        /// Torrent id, info-hash, or the literal `all`.
        id: String,
    },

    /// Resume a torrent (or `all`).
    Resume {
        /// Torrent id, info-hash, or the literal `all`.
        id: String,
    },

    /// Forget a torrent; `--with-data` also deletes downloaded files.
    Remove {
        /// Torrent id or info-hash.
        id: String,
        /// Also delete the downloaded files from disk.
        #[arg(long)]
        with_data: bool,
    },

    /// Detailed info for one torrent: files, peers, trackers, hashes.
    Info {
        /// Torrent id or info-hash.
        id: String,
    },

    /// Down/up totals, ratio, throughput (all-time + session).
    Stats(StatsArgs),

    /// Print a torrent's magnet link.
    Magnet {
        /// Torrent id or info-hash.
        id: String,
        /// Also render the magnet as a scannable QR code in the terminal.
        #[arg(long)]
        qr: bool,
        /// Copy the magnet to the system clipboard.
        #[arg(long)]
        copy: bool,
    },

    /// Force a hash recheck.
    Recheck {
        /// Torrent id or info-hash.
        id: String,
    },

    /// List/select files and per-file priorities.
    Files(FilesArgs),

    /// Create a torrent from a path, print its magnet, and seed it.
    Share(ShareArgs),

    /// Turn a public host into an always-on seed/relay.
    #[command(subcommand)]
    Relay(RelayCommand),

    /// Control the background daemon.
    #[command(subcommand)]
    Daemon(DaemonCommand),

    /// Get/set/list/edit global configuration.
    #[command(subcommand)]
    Config(ConfigCommand),

    /// Print version information.
    Version,

    /// Internal: run the daemon in the foreground (used by the auto-start
    /// re-exec). Not intended for direct use.
    #[command(name = "__daemon", hide = true)]
    DaemonForeground,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// Magnet link, http(s) URL, or path to a `.torrent`.
    pub src: String,
    /// Add in the paused state (do not start downloading).
    #[arg(long)]
    pub paused: bool,
    /// Override the download directory for this torrent.
    #[arg(long, value_name = "PATH")]
    pub dir: Option<String>,
    /// Only download files matching this regex.
    #[arg(long, value_name = "REGEX")]
    pub files: Option<String>,
    /// Direct peer address to connect to (repeatable), e.g. `192.168.1.5:4240`.
    /// Useful on a LAN or between friends who exchange IPs out of band.
    #[arg(long = "peer", value_name = "ADDR")]
    pub peer: Vec<String>,
}

#[derive(Debug, Args)]
pub struct LsArgs {
    /// Filter expression (stig-style), e.g. `seeds>5 & ratio<1`.
    #[arg(long, value_name = "EXPR")]
    pub filter: Option<String>,
    /// Sort key (e.g. `name`, `size`, `progress`, `down`, `up`).
    #[arg(long, value_name = "KEY")]
    pub sort: Option<String>,
    /// Emit JSON instead of a table.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Optional torrent id; omitted = overall daemon status.
    pub id: Option<String>,
    /// Stream live updates instead of printing once.
    #[arg(long)]
    pub watch: bool,
}

#[derive(Debug, Args)]
pub struct StatsArgs {
    /// Optional torrent id; omitted = global totals.
    pub id: Option<String>,
    /// Window for throughput/time-series, e.g. `24h`.
    #[arg(long, value_name = "DUR")]
    pub since: Option<String>,
    /// Emit JSON instead of a table.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FilesArgs {
    /// Torrent id or info-hash.
    pub id: String,
    /// Only show files matching this regex.
    #[arg(long, value_name = "REGEX")]
    pub only: Option<String>,
    /// Set a file priority as `<file-index>:<level>` (level: skip/normal/high/max).
    #[arg(long = "priority", value_name = "IDX:LEVEL")]
    pub priority: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ShareArgs {
    /// Path to the file or directory to share.
    pub path: String,
    /// Torrent name (defaults to the file/dir name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Tracker announce URL(s) to embed (repeatable).
    #[arg(long = "tracker", value_name = "URL")]
    pub tracker: Vec<String>,
    /// Create the torrent/magnet but do not start seeding.
    #[arg(long)]
    pub no_seed: bool,
}

#[derive(Debug, Subcommand)]
pub enum RelayCommand {
    /// Enable the relay role in the daemon (auto-starts the daemon if down).
    Start,
    /// Disable the relay role; the daemon keeps running.
    Stop,
    /// Show relay role status: on/off, announce IP, torrents, egress used.
    Status,
    /// Get/set/list/edit relay-specific settings.
    #[command(subcommand)]
    Config(ConfigCommand),
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    /// Start the daemon (no-op if already running).
    Start,
    /// Stop the daemon gracefully.
    Stop,
    /// Show daemon status (running / not running, pid, uptime).
    Status,
    /// Restart the daemon.
    Restart,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print a single setting's value.
    Get {
        /// Dotted key, e.g. `limits.upload`.
        key: String,
    },
    /// Set a setting's value.
    Set {
        /// Dotted key, e.g. `limits.upload`.
        key: String,
        /// New value.
        value: String,
    },
    /// Print all settings.
    List,
    /// Open the config file in `$EDITOR`.
    Edit,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definition_is_valid() {
        // Panics at test time if the derived command tree is malformed.
        Cli::command().debug_assert();
    }

    #[test]
    fn bare_invocation_opens_tui() {
        let cli = Cli::try_parse_from(["seeder"]).unwrap();
        assert!(cli.command.is_none());
        assert!(cli.source.is_none());
    }

    #[test]
    fn magnet_shorthand_is_source_not_subcommand() {
        let cli = Cli::try_parse_from(["seeder", "magnet:?xt=urn:btih:abc"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.source.as_deref(), Some("magnet:?xt=urn:btih:abc"));
    }

    #[test]
    fn known_subcommand_wins_over_source() {
        let cli = Cli::try_parse_from(["seeder", "ls", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Ls(LsArgs { json: true, .. }))
        ));
        assert!(cli.source.is_none());
    }

    #[test]
    fn add_parses_flags() {
        let cli = Cli::try_parse_from(["seeder", "add", "x.torrent", "--paused"]).unwrap();
        match cli.command {
            Some(Command::Add(a)) => {
                assert_eq!(a.src, "x.torrent");
                assert!(a.paused);
            }
            _ => panic!("expected add"),
        }
    }

    #[test]
    fn relay_config_nested_subcommand() {
        let cli =
            Cli::try_parse_from(["seeder", "relay", "config", "set", "announce_ip", "1.2.3.4"])
                .unwrap();
        match cli.command {
            Some(Command::Relay(RelayCommand::Config(ConfigCommand::Set { key, value }))) => {
                assert_eq!(key, "announce_ip");
                assert_eq!(value, "1.2.3.4");
            }
            _ => panic!("expected relay config set"),
        }
    }
}
