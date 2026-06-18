//! The IPC contract between the thin client (CLI/TUI) and the daemon.
//!
//! Transport is HTTP/JSON over a Unix domain socket (see `client` and
//! `daemon`). This module is the shared vocabulary: route constants and the
//! serde request/response types. Keeping it transport-agnostic means the TUI,
//! the CLI, and the daemon all agree on one schema.

use serde::{Deserialize, Serialize};

/// Route paths (kept as constants so client and daemon can't drift).
pub mod routes {
    pub const HEALTH: &str = "/health";
    pub const SHUTDOWN: &str = "/shutdown";
    pub const TORRENTS: &str = "/torrents";
    pub const STATS: &str = "/stats";
    pub const EVENTS: &str = "/events";
    pub const CONFIG: &str = "/config";
}

/// Response to `GET /health` — used for liveness and `daemon status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Health {
    pub version: String,
    pub pid: u32,
    pub uptime_secs: u64,
    /// Whether the relay role is currently enabled.
    pub relay_enabled: bool,
    pub num_torrents: usize,
    /// NAT reachability snapshot (see [`crate::nat`]).
    pub nat: crate::nat::NatStatus,
}

/// Lifecycle state of a torrent, mapped onto librqbit's states plus the
/// transient phases the UI distinguishes (see RESEARCH.md §7 status vocabulary).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TorrentState {
    /// Fetching metadata / initial checks.
    Initializing,
    Downloading,
    Seeding,
    Paused,
    Error,
}

/// One row in `ls` / the TUI table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentSummary {
    /// Numeric id assigned by the session (stable for the process lifetime).
    pub id: usize,
    /// Hex info-hash (the durable identity).
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    /// Fraction complete in `[0.0, 1.0]`.
    pub progress: f64,
    pub state: TorrentState,
    pub down_bps: u64,
    pub up_bps: u64,
    /// Connected / total seeds.
    pub seeds: PeerCount,
    /// Connected / total peers.
    pub peers: PeerCount,
    /// Estimated seconds to completion, if known.
    pub eta_secs: Option<u64>,
    /// Bytes we currently *have* (verified), for progress display.
    pub downloaded_bytes: u64,
    /// Bytes actually fetched from peers this session (network download). Stays
    /// 0 for a pure seed; used for durable download accounting.
    pub fetched_bytes: u64,
    /// Bytes uploaded to peers this session.
    pub uploaded_bytes: u64,
    /// Last error message, when `state == Error`.
    pub error: Option<String>,
    /// Absolute path to the torrent's data on disk — the file itself for a
    /// single-file torrent, or the containing folder for a multi-file one. Lets
    /// the TUI open/reveal the download. Empty until metadata has resolved.
    #[serde(default)]
    pub data_path: String,
}

/// `connected(total)` pair, rendered as e.g. `3 (7)`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PeerCount {
    pub connected: u32,
    pub total: u32,
}

/// Response to `GET /torrents`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentList {
    pub torrents: Vec<TorrentSummary>,
}

/// Request body for `POST /torrents` (add). Constructed once the engine lands
/// in M2.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddRequest {
    /// Magnet link, http(s) URL, or path to a local `.torrent`.
    pub source: String,
    pub paused: bool,
    pub output_dir: Option<String>,
    pub only_files_regex: Option<String>,
    /// Direct peer addresses to seed the swarm with (LAN / friend-to-friend),
    /// e.g. `"192.168.1.5:4240"`. Bypasses discovery for these peers.
    #[serde(default)]
    pub peers: Vec<String>,
}

/// Request body for `POST /share`. Constructed in M2.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareRequest {
    pub path: String,
    pub name: Option<String>,
    pub trackers: Vec<String>,
    pub seed: bool,
}

/// Response to a successful add/share. Constructed in M2.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddResponse {
    pub id: usize,
    pub info_hash: String,
    pub magnet: String,
    /// True if the torrent was already present in the session.
    pub already_present: bool,
}

/// One file within a torrent (for `info` / the Files tab).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub index: usize,
    pub path: String,
    pub size_bytes: u64,
    pub downloaded_bytes: u64,
}

/// Detailed view of a single torrent (`GET /torrents/:id`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub summary: TorrentSummary,
    pub magnet: String,
    pub files: Vec<FileEntry>,
}

/// Global throughput + swarm snapshot for the top bar / `status` / SSE ticks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlobalStats {
    pub down_bps: u64,
    pub up_bps: u64,
    pub num_torrents: usize,
    pub num_active: usize,
    /// All-time durable totals (from the stats DB; 0 until M2).
    pub all_time_downloaded: u64,
    pub all_time_uploaded: u64,
    /// DHT node count, when the engine is up.
    pub dht_nodes: Option<u32>,
}

/// Request body for `POST /torrents/:id/files` — include/skip files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSelectRequest {
    /// `(file_index, include)` pairs; `include=false` skips the file.
    pub changes: Vec<(usize, bool)>,
}

/// Relay-role status (`GET /relay/status`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayStatus {
    pub enabled: bool,
    pub announce_ip: String,
    pub bind: String,
    /// All-time uploaded bytes (egress) and the configured cap, if any.
    pub egress_used: u64,
    pub egress_cap: Option<u64>,
    /// True once egress reached the cap and seeding was halted.
    pub egress_capped: bool,
    pub num_torrents: usize,
    /// Permitted info-hashes (empty = open to anyone with the magnet).
    pub allow: Vec<String>,
}

/// Durable per-torrent all-time totals (`GET /torrents/:id/stats`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentTotals {
    pub info_hash: String,
    pub downloaded: u64,
    pub uploaded: u64,
}

/// Request body for `PATCH /config` — set one dotted key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSetRequest {
    pub key: String,
    pub value: String,
}

/// A structured error body returned with non-2xx responses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub message: String,
}

impl ApiError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
