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
mod engine;
mod filter;
mod logging;
mod nat;
mod notify;
mod open;
mod paths;
mod protocol;
mod search;
mod stats_store;
mod tui;
mod util;

use std::time::Duration;

use anyhow::Result;
use clap::Parser;

use crate::cli::{Cli, Command, ConfigCommand, DaemonCommand};
use crate::client::DaemonClient;
use crate::config::Config;
use crate::paths::Paths;
use crate::util::{human_bytes, ratio};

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

        Command::Ls(args) => cmd_ls(&paths, args).await,
        Command::Status(args) => cmd_status(&paths, args.watch).await,

        Command::Add(args) => cmd_add(&paths, args).await,
        Command::Share(args) => cmd_share(&paths, args).await,
        Command::Info { id } => cmd_info(&paths, &id).await,
        Command::Stats(args) => cmd_stats(&paths, args).await,
        Command::Magnet { id, qr, copy } => cmd_magnet(&paths, &id, qr, copy).await,
        Command::Files(args) => cmd_files(&paths, args).await,
        Command::Pause { id } => cmd_pause(&paths, &id, true).await,
        Command::Resume { id } => cmd_pause(&paths, &id, false).await,
        Command::Remove { id, with_data } => cmd_remove(&paths, &id, with_data).await,

        Command::Relay(c) => cmd_relay(&paths, c).await,

        // recheck has no direct librqbit entrypoint yet.
        Command::Recheck { .. } => not_yet_implemented(),
    }
}

/// `seeder relay start|stop|status` and `relay config …`.
async fn cmd_relay(paths: &Paths, cmd: cli::RelayCommand) -> Result<()> {
    use cli::RelayCommand;
    match cmd {
        RelayCommand::Start => {
            let client = DaemonClient::ensure_running(paths).await?;
            let s = client.relay_start().await?;
            println!("relay enabled");
            print_relay_status(&s);
            Ok(())
        }
        RelayCommand::Stop => {
            match DaemonClient::connect_existing(paths).await {
                Some(c) => {
                    let s = c.relay_stop().await?;
                    println!("relay disabled");
                    print_relay_status(&s);
                }
                None => println!("daemon not running"),
            }
            Ok(())
        }
        RelayCommand::Status => {
            match DaemonClient::connect_existing(paths).await {
                Some(c) => print_relay_status(&c.relay_status().await?),
                None => println!("daemon not running"),
            }
            Ok(())
        }
        // `relay config <…>` edits the [relay] section: prefix keys with `relay.`.
        RelayCommand::Config(c) => cmd_config_prefixed(paths, c, "relay.").await,
    }
}

fn print_relay_status(s: &protocol::RelayStatus) {
    println!("  enabled:    {}", s.enabled);
    println!(
        "  announce:   {}",
        if s.announce_ip.is_empty() {
            "(auto)"
        } else {
            &s.announce_ip
        }
    );
    println!("  bind:       {}", s.bind);
    println!("  torrents:   {}", s.num_torrents);
    println!(
        "  egress:     {} used{}{}",
        human_bytes(s.egress_used),
        s.egress_cap
            .map(|c| format!(" / {} cap", human_bytes(c)))
            .unwrap_or_default(),
        if s.egress_capped {
            "  ⚠ CAP REACHED (seeding halted)"
        } else {
            ""
        },
    );
    println!(
        "  allow:      {}",
        if s.allow.is_empty() {
            "(anyone with the magnet)".to_string()
        } else {
            s.allow.join(", ")
        }
    );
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
                println!("NAT: {} — {}", h.nat.reachability.label(), h.nat.note);
                if let Some(ip) = h.nat.external_ip {
                    println!(
                        "external: {ip}{}",
                        h.nat
                            .mapped_port
                            .map(|p| format!(":{p}"))
                            .unwrap_or_default()
                    );
                }
                if let Some(v6) = h.nat.ipv6 {
                    println!("ipv6: {v6} (global)");
                }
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

/// `seeder ls [--filter EXPR] [--sort KEY] [--json]`.
async fn cmd_ls(paths: &Paths, args: cli::LsArgs) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let mut torrents = client.list_torrents().await?.torrents;

    // Filter (stig-style expression language).
    if let Some(expr) = &args.filter {
        let f = filter::Filter::parse(expr)?;
        torrents.retain(|t| f.matches(t));
    }

    // Sort.
    if let Some(key) = &args.sort {
        sort_torrents(&mut torrents, key)?;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&torrents)?);
        return Ok(());
    }

    if torrents.is_empty() {
        println!("no torrents");
        return Ok(());
    }
    println!(
        "{:<40} {:>10} {:>6}  {:<12} {:>10} {:>10}",
        "NAME", "SIZE", "PROG", "STATE", "DOWN", "UP"
    );
    for t in &torrents {
        println!(
            "{:<40} {:>10} {:>5.0}%  {:<12} {:>10} {:>10}",
            truncate(&t.name, 40),
            human_bytes(t.size_bytes),
            t.progress * 100.0,
            format!("{:?}", t.state),
            format!("{}/s", human_bytes(t.down_bps)),
            format!("{}/s", human_bytes(t.up_bps)),
        );
    }
    Ok(())
}

/// Sort torrents in place by a column key (descending for rate/size/progress,
/// ascending for name).
fn sort_torrents(torrents: &mut [protocol::TorrentSummary], key: &str) -> Result<()> {
    match key {
        "name" => torrents.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        "size" => torrents.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes)),
        "progress" => torrents.sort_by(|a, b| {
            b.progress
                .partial_cmp(&a.progress)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        "down" => torrents.sort_by(|a, b| b.down_bps.cmp(&a.down_bps)),
        "up" => torrents.sort_by(|a, b| b.up_bps.cmp(&a.up_bps)),
        other => anyhow::bail!("unknown sort key {other:?} (name|size|progress|down|up)"),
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
async fn cmd_config(paths: &Paths, cmd: ConfigCommand) -> Result<()> {
    cmd_config_prefixed(paths, cmd, "").await
}

/// Shared config command implementation; `prefix` (e.g. `"relay."`) namespaces
/// keys so `relay config set announce_ip …` targets `relay.announce_ip`.
///
/// When the daemon is running, mutations route through it (it is the sole
/// writer). When it is down, we read/write the file directly — the daemon will
/// load the file on its next start.
async fn cmd_config_prefixed(paths: &Paths, cmd: ConfigCommand, prefix: &str) -> Result<()> {
    let path = paths.config_file();
    let daemon = DaemonClient::connect_existing(paths).await;
    let load = || async {
        match &daemon {
            Some(c) => c.get_config().await,
            None => Config::load(&path),
        }
    };

    match cmd {
        ConfigCommand::List => {
            let cfg = load().await?;
            // For a namespaced view (`relay config list`), print just that table.
            if prefix == "relay." {
                print!("{}", toml::to_string_pretty(&cfg.relay)?);
            } else {
                print!("{}", toml::to_string_pretty(&cfg)?);
            }
            Ok(())
        }
        ConfigCommand::Get { key } => {
            let cfg = load().await?;
            println!("{}", cfg.get_field(&format!("{prefix}{key}"))?);
            Ok(())
        }
        ConfigCommand::Set { key, value } => {
            let full = format!("{prefix}{key}");
            match &daemon {
                Some(c) => {
                    c.set_config(&full, &value).await?;
                }
                None => {
                    let mut cfg = Config::load(&path)?;
                    cfg.set_field(&full, &value)?;
                    cfg.save(&path)?;
                }
            }
            println!("{full} = {value}");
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

/// `seeder <magnet>` shorthand: add and start downloading.
async fn cmd_add_shorthand(paths: &Paths, src: String) -> Result<()> {
    add_and_report(
        paths,
        protocol::AddRequest {
            source: src,
            paused: false,
            output_dir: None,
            only_files_regex: None,
            peers: Vec::new(),
        },
    )
    .await
}

/// `seeder add <src> [--paused] [--dir] [--files]`.
async fn cmd_add(paths: &Paths, args: cli::AddArgs) -> Result<()> {
    add_and_report(
        paths,
        protocol::AddRequest {
            source: args.src,
            paused: args.paused,
            output_dir: args.dir,
            only_files_regex: args.files,
            peers: args.peer,
        },
    )
    .await
}

async fn add_and_report(paths: &Paths, req: protocol::AddRequest) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let resp = client.add(&req).await?;
    if resp.already_present {
        println!("already added (id {}): {}", resp.id, resp.info_hash);
    } else if resp.id == 0 {
        // Magnet/URL: resolving metadata in the background.
        let hash = if resp.info_hash.is_empty() {
            "(resolving)".to_string()
        } else {
            resp.info_hash
        };
        println!("added, fetching metadata: {hash}");
        println!("run `seeder ls` to watch progress");
    } else {
        println!("added (id {}): {}", resp.id, resp.info_hash);
    }
    Ok(())
}

/// `seeder share <path> [--name] [--tracker] [--no-seed]`.
async fn cmd_share(paths: &Paths, args: cli::ShareArgs) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let resp = client
        .share(&protocol::ShareRequest {
            path: args.path,
            name: args.name,
            trackers: args.tracker,
            seed: !args.no_seed,
        })
        .await?;
    println!("{}", resp.magnet);
    if !args.no_seed {
        eprintln!("seeding (id {}) — share the magnet above", resp.id);
    }
    Ok(())
}

/// `seeder info <id>`.
async fn cmd_info(paths: &Paths, id: &str) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let info = client.info(id).await?;
    let s = &info.summary;
    println!("name:      {}", s.name);
    println!("info-hash: {}", s.info_hash);
    println!("state:     {:?}", s.state);
    println!("size:      {}", human_bytes(s.size_bytes));
    println!("progress:  {:.1}%", s.progress * 100.0);
    println!(
        "peers:     {} connected / {} seen",
        s.peers.connected, s.peers.total
    );
    println!("magnet:    {}", info.magnet);
    if !info.files.is_empty() {
        println!("files:");
        for f in &info.files {
            let pct = if f.size_bytes > 0 {
                f.downloaded_bytes as f64 / f.size_bytes as f64 * 100.0
            } else {
                0.0
            };
            println!(
                "  [{:>3}] {:>5.0}%  {:<10}  {}",
                f.index,
                pct,
                human_bytes(f.size_bytes),
                f.path
            );
        }
    }
    Ok(())
}

/// `seeder magnet <id> [--qr] [--copy]`.
async fn cmd_magnet(paths: &Paths, id: &str, qr: bool, copy: bool) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let magnet = client.magnet(id).await?;
    println!("{magnet}");
    if qr {
        match render_qr(&magnet) {
            Ok(art) => println!("\n{art}"),
            Err(e) => eprintln!("could not render QR: {e}"),
        }
    }
    if copy {
        if util::clipboard_copy(&magnet) {
            eprintln!("copied to clipboard");
        } else {
            eprintln!("clipboard copy failed (no pbcopy/wl-copy/xclip)");
        }
    }
    Ok(())
}

/// Render a string as a unicode QR code (two rows per character cell).
fn render_qr(data: &str) -> Result<String> {
    use qrcode::render::unicode;
    use qrcode::QrCode;
    let code = QrCode::new(data.as_bytes()).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(code.render::<unicode::Dense1x2>().quiet_zone(true).build())
}

/// `seeder files <id> [--only REGEX] [--priority IDX:LEVEL]` — list/select files.
async fn cmd_files(paths: &Paths, args: cli::FilesArgs) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;

    // Apply any `--priority IDX:LEVEL` changes first. librqbit has no priority
    // tiers, so `skip` excludes a file and any other level includes it.
    if !args.priority.is_empty() {
        let mut changes = Vec::new();
        for spec in &args.priority {
            let (idx, level) = spec
                .split_once(':')
                .ok_or_else(|| anyhow::anyhow!("priority must be IDX:LEVEL, got {spec:?}"))?;
            let idx: usize = idx
                .parse()
                .map_err(|_| anyhow::anyhow!("bad file index {idx:?}"))?;
            let include = match level.to_ascii_lowercase().as_str() {
                "skip" | "none" | "0" => false,
                "normal" | "high" | "max" | "1" => true,
                other => anyhow::bail!("unknown level {other:?} (skip|normal|high|max)"),
            };
            changes.push((idx, include));
        }
        client.set_files(&args.id, changes).await?;
        println!("updated {} file selection(s)", args.priority.len());
    }

    let info = client.info(&args.id).await?;
    let filter = args.only.as_deref();
    for f in &info.files {
        if let Some(pat) = filter {
            if !f.path.contains(pat) {
                continue;
            }
        }
        let pct = if f.size_bytes > 0 {
            f.downloaded_bytes as f64 / f.size_bytes as f64 * 100.0
        } else {
            0.0
        };
        println!(
            "[{:>3}] {:>5.0}%  {:<10}  {}",
            f.index,
            pct,
            human_bytes(f.size_bytes),
            f.path
        );
    }
    Ok(())
}

/// `seeder pause|resume <id|all>`.
async fn cmd_pause(paths: &Paths, id: &str, pause: bool) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    let ids: Vec<String> = if id == "all" {
        client
            .list_torrents()
            .await?
            .torrents
            .iter()
            .map(|t| t.id.to_string())
            .collect()
    } else {
        vec![id.to_string()]
    };
    for one in &ids {
        if pause {
            client.pause(one).await?;
        } else {
            client.resume(one).await?;
        }
    }
    println!(
        "{} {} torrent(s)",
        if pause { "paused" } else { "resumed" },
        ids.len()
    );
    Ok(())
}

/// `seeder remove <id> [--with-data]`.
async fn cmd_remove(paths: &Paths, id: &str, with_data: bool) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;
    client.remove(id, with_data).await?;
    println!(
        "removed {id}{}",
        if with_data { " (with data)" } else { "" }
    );
    Ok(())
}

/// `seeder stats [<id>]` — durable all-time totals (+ per-torrent).
async fn cmd_stats(paths: &Paths, args: cli::StatsArgs) -> Result<()> {
    let Some(client) = DaemonClient::connect_existing(paths).await else {
        println!("daemon: not running (no stats available)");
        return Ok(());
    };
    // Per-torrent durable totals when an id is given.
    if let Some(id) = &args.id {
        let t = client.torrent_stats(id).await?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&t)?);
        } else {
            println!(
                "{}: ↓ {}  ↑ {}  (ratio {})",
                t.info_hash,
                human_bytes(t.downloaded),
                human_bytes(t.uploaded),
                ratio(t.downloaded, t.uploaded),
            );
        }
        return Ok(());
    }

    let s = client.stats().await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&s)?);
        return Ok(());
    }
    println!(
        "all-time:  ↓ {}  ↑ {}  (ratio {})",
        human_bytes(s.all_time_downloaded),
        human_bytes(s.all_time_uploaded),
        ratio(s.all_time_downloaded, s.all_time_uploaded),
    );
    println!(
        "now:       ↓ {}/s  ↑ {}/s  across {} torrents",
        human_bytes(s.down_bps),
        human_bytes(s.up_bps),
        s.num_torrents
    );
    Ok(())
}

async fn cmd_tui(paths: &Paths) -> Result<()> {
    tui::run(paths).await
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
