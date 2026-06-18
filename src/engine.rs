//! Thin wrapper over the librqbit `Session` that speaks our protocol DTOs.
//!
//! The daemon owns one [`Engine`]; all torrent operations funnel through here so
//! the HTTP routes stay declarative. We translate librqbit's types into the
//! transport-agnostic [`crate::protocol`] vocabulary the CLI and TUI consume.

use std::collections::HashSet;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use librqbit::api::TorrentIdOrHash;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    create_torrent, AddTorrent, AddTorrentOptions, AddTorrentResponse, CreateTorrentOptions,
    DhtSessionConfig, ListenerMode, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use librqbit_core::Id20;

use crate::config::Config;
use crate::paths::Paths;
use crate::protocol::{
    AddRequest, AddResponse, FileEntry, GlobalStats, PeerCount, ShareRequest, TorrentInfo,
    TorrentState, TorrentSummary,
};

/// Owns the librqbit session.
pub struct Engine {
    session: Arc<Session>,
    /// The session's default download directory (tilde-expanded). librqbit
    /// doesn't expose a torrent's resolved output folder publicly, so we
    /// reconstruct on-disk paths from this for the TUI's open/reveal actions.
    download_dir: PathBuf,
}

impl Engine {
    /// Boot the session: DHT on, fastresume persistence under the app data dir,
    /// the configured listen-port range, and UPnP per config.
    pub async fn start(paths: &Paths, config: &Config) -> Result<Self> {
        let download_dir = expand_tilde(&config.download_dir);
        std::fs::create_dir_all(&download_dir)
            .with_context(|| format!("creating download dir {}", download_dir.display()))?;

        // librqbit 9 picks a single listen port (0 = OS-assigned); we anchor it
        // at the low end of the configured range and bind dual-stack (`[::]`).
        let listen_port = parse_port_range(&config.listen_ports)?.start;
        let opts = SessionOptions {
            // DHT on, with its routing table persisted under our own app dir
            // (per `$SEEDER_HOME`) rather than librqbit's shared global cache —
            // so two instances on one host don't collide on the cache file.
            dht: Some(DhtSessionConfig {
                persistence: Some(librqbit::dht::DhtPersistenceConfig {
                    config_filename: Some(paths.session().join("dht.json")),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(paths.session()),
            }),
            listen: Some(ListenerOptions {
                // TCP + µTP (BEP 29) — µTP is the transport BEP 55 holepunch
                // needs, and it's available in librqbit 9.
                mode: ListenerMode::TcpAndUtp,
                listen_addr: (Ipv6Addr::UNSPECIFIED, listen_port).into(),
                enable_upnp_port_forwarding: config.nat.upnp,
                ..Default::default()
            }),
            ..Default::default()
        };

        let session = Session::new_with_opts(download_dir.clone(), opts)
            .await
            .context("starting librqbit session")?;
        Ok(Self {
            session,
            download_dir,
        })
    }

    /// The info-hash a source resolves to *without* contacting the network —
    /// i.e. parsed from a magnet link. `None` for URLs/files (whose hash is only
    /// known after fetching). Used for relay allow-list pre-checks.
    pub fn source_infohash(src: &str) -> Option<String> {
        if src.starts_with("magnet:") {
            let magnet = librqbit::Magnet::parse(src).ok()?;
            Some(magnet.as_id20()?.as_string())
        } else {
            None
        }
    }

    /// Add a torrent from a magnet / URL / local `.torrent` path.
    ///
    /// Local `.torrent` files carry their metadata, so they're added
    /// synchronously and we return the real session id. Magnets/URLs require
    /// fetching metadata from peers (which librqbit does *blockingly*), so we
    /// add them on a background task and return immediately — the torrent
    /// appears in `ls` once its metadata resolves. This keeps `seeder add
    /// <magnet>` snappy and prevents a peerless magnet from hanging the caller.
    pub async fn add(&self, req: AddRequest) -> Result<AddResponse> {
        let initial_peers = parse_peers(&req.peers)?;
        let opts = AddTorrentOptions {
            paused: req.paused,
            only_files_regex: req.only_files_regex.clone(),
            output_folder: req.output_dir.clone(),
            overwrite: true,
            initial_peers: (!initial_peers.is_empty()).then_some(initial_peers),
            ..Default::default()
        };

        if looks_like_path(&req.source) {
            let add = AddTorrent::from_local_filename(&req.source)
                .with_context(|| format!("reading torrent file {}", req.source))?;
            let resp = self
                .session
                .add_torrent(add, Some(opts))
                .await
                .context("adding torrent")?;
            return self.add_response(resp);
        }

        // Magnet / URL: resolve in the background.
        let info_hash = Self::source_infohash(&req.source).unwrap_or_default();
        let session = self.session.clone();
        let source = req.source.clone();
        tokio::spawn(async move {
            let add = AddTorrent::from_url(source);
            if let Err(e) = session.add_torrent(add, Some(opts)).await {
                tracing::warn!(error = %e, "background add failed");
            }
        });

        let magnet = if info_hash.is_empty() {
            req.source.clone()
        } else {
            build_magnet(&info_hash, None, &[])
        };
        Ok(AddResponse {
            id: 0,
            info_hash,
            magnet,
            already_present: false,
        })
    }

    /// Create a torrent from a path, add it to the session as a seed, and return
    /// its magnet link.
    pub async fn share(&self, req: ShareRequest) -> Result<AddResponse> {
        let path = expand_tilde(&req.path);
        let opts = CreateTorrentOptions {
            name: req.name.as_deref(),
            trackers: req.trackers.clone(),
            piece_length: None,
        };
        let created = create_torrent(&path, opts, &BlockingSpawner::new(1))
            .await
            .with_context(|| format!("creating torrent from {}", path.display()))?;
        let info_hash = created.info_hash();
        let bytes = created.as_bytes().context("serializing created torrent")?;

        if req.seed {
            // Seed in place: point the output folder at the shared path's parent
            // and allow overwrite so existing data is matched, not re-downloaded.
            let parent = path.parent().map(|p| p.to_string_lossy().into_owned());
            let opts = AddTorrentOptions {
                output_folder: parent,
                overwrite: true,
                ..Default::default()
            };
            let resp = self
                .session
                .add_torrent(AddTorrent::from_bytes(bytes), Some(opts))
                .await
                .context("seeding created torrent")?;
            self.add_response(resp)
        } else {
            Ok(AddResponse {
                id: 0,
                info_hash: info_hash.as_string(),
                magnet: build_magnet(&info_hash.as_string(), req.name.as_deref(), &req.trackers),
                already_present: false,
            })
        }
    }

    /// Snapshot every torrent as a summary row.
    pub fn list(&self) -> Vec<TorrentSummary> {
        self.session.with_torrents(|it| {
            it.map(|(id, handle)| summarize(id, handle, &self.download_dir))
                .collect()
        })
    }

    /// Detailed info for one torrent (summary + files + magnet).
    pub fn info(&self, id: &str) -> Result<TorrentInfo> {
        let handle = self.handle(id)?;
        let summary = summarize(handle.id(), &handle, &self.download_dir);
        let info_hash = handle.info_hash().as_string();
        let magnet = build_magnet(&info_hash, handle.name().as_deref(), &[]);

        let files = handle.with_metadata(|meta| {
            let stats = handle.stats();
            meta.file_infos
                .iter()
                .enumerate()
                .map(|(i, fi)| FileEntry {
                    index: i,
                    path: fi.relative_filename.to_string_lossy().into_owned(),
                    size_bytes: fi.len,
                    downloaded_bytes: stats.file_progress.get(i).copied().unwrap_or(0),
                })
                .collect()
        });
        let files = files.unwrap_or_default();

        Ok(TorrentInfo {
            summary,
            magnet,
            files,
        })
    }

    /// The magnet link for a torrent.
    pub fn magnet(&self, id: &str) -> Result<String> {
        let handle = self.handle(id)?;
        Ok(build_magnet(
            &handle.info_hash().as_string(),
            handle.name().as_deref(),
            &[],
        ))
    }

    pub async fn pause(&self, id: &str) -> Result<()> {
        let handle = self.handle(id)?;
        self.session.pause(&handle).await.context("pausing torrent")
    }

    pub async fn resume(&self, id: &str) -> Result<()> {
        let handle = self.handle(id)?;
        self.session
            .unpause(&handle)
            .await
            .context("resuming torrent")
    }

    pub async fn remove(&self, id: &str, with_data: bool) -> Result<()> {
        let idh = self.resolve_id(id)?;
        self.session
            .delete(idh, with_data)
            .await
            .context("removing torrent")
    }

    /// Include/skip files for a torrent. librqbit supports include vs. exclude
    /// (no priority tiers), so `skip` excludes and any other level includes.
    /// `changes` is `(file_index, include)`.
    pub async fn set_files(&self, id: &str, changes: &[(usize, bool)]) -> Result<()> {
        let handle = self.handle(id)?;
        let total = handle
            .with_metadata(|m| m.file_infos.len())
            .context("file metadata not ready yet")?;

        // Start from the current selection (None = all files selected).
        let mut set: HashSet<usize> = match handle.only_files() {
            Some(v) => v.into_iter().collect(),
            None => (0..total).collect(),
        };
        for (idx, include) in changes {
            if *idx >= total {
                anyhow::bail!("file index {idx} out of range (0..{total})");
            }
            if *include {
                set.insert(*idx);
            } else {
                set.remove(idx);
            }
        }
        if set.is_empty() {
            anyhow::bail!("refusing to skip all files");
        }
        self.session
            .update_only_files(&handle, &set)
            .await
            .context("updating file selection")
    }

    /// The TCP port librqbit is listening on for incoming peers, if bound.
    /// The NAT layer maps this port on the gateway.
    pub fn listen_port(&self) -> Option<u16> {
        self.session.listen_addr().map(|a| a.port())
    }

    /// Pause every torrent (used by the relay egress-cap cost guard).
    pub async fn pause_all(&self) -> usize {
        let handles: Vec<_> = self
            .session
            .with_torrents(|it| it.map(|(_, h)| h.clone()).collect());
        let mut n = 0;
        for h in handles {
            if self.session.pause(&h).await.is_ok() {
                n += 1;
            }
        }
        n
    }

    /// Set the global upload rate limit at runtime (`None` = unlimited).
    pub fn set_upload_limit(&self, bps: Option<std::num::NonZeroU32>) {
        self.session.ratelimits.set_upload_bps(bps);
    }

    /// Set the global download rate limit at runtime (`None` = unlimited).
    pub fn set_download_limit(&self, bps: Option<std::num::NonZeroU32>) {
        self.session.ratelimits.set_download_bps(bps);
    }

    /// Global throughput + swarm snapshot, summed across torrents.
    pub fn global_stats(&self) -> GlobalStats {
        let summaries = self.list();
        let down_bps = summaries.iter().map(|s| s.down_bps).sum();
        let up_bps = summaries.iter().map(|s| s.up_bps).sum();
        let num_active = summaries
            .iter()
            .filter(|s| matches!(s.state, TorrentState::Downloading | TorrentState::Seeding))
            .count();
        let dht_nodes = self
            .session
            .get_dht()
            .map(|d| d.stats().routing_table_size as u32);
        GlobalStats {
            down_bps,
            up_bps,
            num_torrents: summaries.len(),
            num_active,
            all_time_downloaded: 0, // filled by the daemon from the stats store
            all_time_uploaded: 0,
            dht_nodes,
        }
    }

    /// Resolve a CLI id-or-hash string to a live handle.
    fn handle(&self, id: &str) -> Result<Arc<ManagedTorrent>> {
        self.session
            .get(self.resolve_id(id)?)
            .ok_or_else(|| anyhow!("no torrent with id {id}"))
    }

    /// Resolve a user-supplied id string to a concrete [`TorrentIdOrHash`].
    /// Accepts a numeric session id, a full 40-hex info-hash, or an unambiguous
    /// hex *prefix* of one — so `info c8d35c9e` works like `add` already does.
    fn resolve_id(&self, id: &str) -> Result<TorrentIdOrHash> {
        // Numeric id or full-length hash: parse directly.
        if id.parse::<usize>().is_ok() || id.len() >= 40 {
            return parse_id(id);
        }
        // Shorter all-hex string: treat as an info-hash prefix and match it
        // against the live torrents, requiring exactly one hit.
        let lower = id.to_ascii_lowercase();
        if !lower.is_empty() && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
            let matches: Vec<String> = self.session.with_torrents(|it| {
                it.filter_map(|(_, h)| {
                    let hash = h.info_hash().as_string();
                    hash.starts_with(&lower).then_some(hash)
                })
                .collect()
            });
            match matches.as_slice() {
                [one] => return parse_id(one),
                [] => bail!("no torrent matches info-hash prefix {id}"),
                _ => bail!(
                    "ambiguous info-hash prefix {id} ({} torrents match)",
                    matches.len()
                ),
            }
        }
        // Not numeric, not hex: let the strict parser produce the error.
        parse_id(id)
    }

    fn add_response(&self, resp: AddTorrentResponse) -> Result<AddResponse> {
        let (id, handle, already) = match resp {
            AddTorrentResponse::Added(id, h) => (id, h, false),
            AddTorrentResponse::AlreadyManaged(id, h) => (id, h, true),
            AddTorrentResponse::ListOnly(_) => {
                return Err(anyhow!("torrent added in list-only mode"))
            }
        };
        let info_hash = handle.info_hash().as_string();
        Ok(AddResponse {
            id,
            magnet: build_magnet(&info_hash, handle.name().as_deref(), &[]),
            info_hash,
            already_present: already,
        })
    }
}

/// Build a v1 summary row from a managed torrent. `download_dir` is the
/// session's default output folder, used to reconstruct the on-disk path
/// (librqbit keeps the resolved per-torrent output folder private).
fn summarize(id: usize, handle: &ManagedTorrent, download_dir: &Path) -> TorrentSummary {
    let stats = handle.stats();
    let total = stats.total_bytes;
    let progress = if total > 0 {
        stats.progress_bytes as f64 / total as f64
    } else {
        0.0
    };

    let (down_bps, up_bps, peers, fetched_bytes) = match &stats.live {
        Some(live) => {
            let down = mib_per_s_to_bps(live.download_speed.mbps);
            let up = mib_per_s_to_bps(live.upload_speed.mbps);
            let p = &live.snapshot.peer_stats;
            (
                down,
                up,
                PeerCount {
                    connected: p.live,
                    total: p.seen,
                },
                live.snapshot.fetched_bytes,
            )
        }
        None => (0, 0, PeerCount::default(), 0),
    };

    // ETA computed from current download rate (librqbit's estimate is internal).
    let eta_secs = if down_bps > 0 && total > stats.progress_bytes {
        Some((total - stats.progress_bytes) / down_bps)
    } else {
        None
    };

    let state = match stats.state {
        TorrentStatsState::Initializing => TorrentState::Initializing,
        TorrentStatsState::Paused => TorrentState::Paused,
        TorrentStatsState::Error => TorrentState::Error,
        TorrentStatsState::Live if stats.finished => TorrentState::Seeding,
        TorrentStatsState::Live => TorrentState::Downloading,
    };

    // On-disk path to open/reveal: the file itself for a single-file torrent
    // (librqbit drops it straight into the download dir), or the torrent's own
    // subfolder for a multi-file one. Empty until metadata has resolved.
    let data_path = handle
        .with_metadata(|meta| {
            if meta.file_infos.len() == 1 {
                download_dir.join(&meta.file_infos[0].relative_filename)
            } else {
                // Multi-file torrents live under a subfolder named after the
                // torrent (librqbit's default), matching `handle.name()`.
                match handle.name() {
                    Some(name) => download_dir.join(name),
                    None => download_dir.to_path_buf(),
                }
            }
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    TorrentSummary {
        id,
        info_hash: handle.info_hash().as_string(),
        name: handle.name().unwrap_or_else(|| "(metadata pending)".into()),
        size_bytes: total,
        progress,
        state,
        down_bps,
        up_bps,
        // librqbit's aggregate stats don't separate seeders from leechers; we
        // surface connected/seen peers and leave seeds at zero for now.
        seeds: PeerCount::default(),
        peers,
        eta_secs,
        downloaded_bytes: stats.progress_bytes,
        fetched_bytes,
        uploaded_bytes: stats.uploaded_bytes,
        error: stats.error,
        data_path,
    }
}

/// librqbit reports speed in MiB/s; convert to bytes/s.
fn mib_per_s_to_bps(mib: f64) -> u64 {
    (mib * 1024.0 * 1024.0).max(0.0) as u64
}

/// Parse a CLI id (numeric) or 40-hex info-hash into a `TorrentIdOrHash`.
fn parse_id(id: &str) -> Result<TorrentIdOrHash> {
    if let Ok(n) = id.parse::<usize>() {
        return Ok(TorrentIdOrHash::Id(n));
    }
    let hash = Id20::from_str(id).map_err(|_| anyhow!("invalid torrent id or info-hash: {id}"))?;
    Ok(TorrentIdOrHash::Hash(hash))
}

/// Build a v1 magnet link, percent-encoding the display name and trackers.
fn build_magnet(info_hash_hex: &str, name: Option<&str>, trackers: &[String]) -> String {
    let mut s = format!("magnet:?xt=urn:btih:{info_hash_hex}");
    if let Some(n) = name {
        s.push_str("&dn=");
        s.push_str(&percent_encode(n));
    }
    for tr in trackers {
        s.push_str("&tr=");
        s.push_str(&percent_encode(tr));
    }
    s
}

/// Minimal RFC 3986 percent-encoding for magnet query values.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Expand a leading `~` to the user's home directory.
fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(dirs) = directories::UserDirs::new() {
            return dirs.home_dir().join(rest);
        }
    }
    PathBuf::from(path)
}

/// A value looks like a local file path (not a magnet/http URL) when it has no
/// recognized URL scheme.
fn looks_like_path(src: &str) -> bool {
    !(src.starts_with("magnet:") || src.starts_with("http://") || src.starts_with("https://"))
}

/// Parse a list of `host:port` strings into socket addresses.
fn parse_peers(peers: &[String]) -> Result<Vec<std::net::SocketAddr>> {
    peers
        .iter()
        .map(|p| {
            p.parse::<std::net::SocketAddr>()
                .with_context(|| format!("invalid peer address {p}"))
        })
        .collect()
}

/// Parse `"4240-4250"` (or a single port) into a half-open range for librqbit.
fn parse_port_range(s: &str) -> Result<std::ops::Range<u16>> {
    let s = s.trim();
    if let Some((lo, hi)) = s.split_once('-') {
        let lo: u16 = lo.trim().parse().context("invalid start port")?;
        let hi: u16 = hi.trim().parse().context("invalid end port")?;
        if hi < lo {
            anyhow::bail!("listen_ports end < start: {s}");
        }
        // librqbit uses a half-open Range; make the upper bound inclusive.
        Ok(lo..hi.saturating_add(1))
    } else {
        let p: u16 = s.parse().context("invalid listen port")?;
        Ok(p..p.saturating_add(1))
    }
}

/// Files explicitly selected for download (intersection with `update_only_files`).
#[allow(dead_code)] // exercised by the file-selection UI in M7
pub fn only_files_set(indices: &[usize]) -> HashSet<usize> {
    indices.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_port_range_inclusive() {
        assert_eq!(parse_port_range("4240-4250").unwrap(), 4240..4251);
        assert_eq!(parse_port_range("6881").unwrap(), 6881..6882);
        assert!(parse_port_range("10-5").is_err());
        assert!(parse_port_range("nope").is_err());
    }

    #[test]
    fn magnet_encodes_name_and_trackers() {
        let m = build_magnet(
            "0123456789abcdef0123456789abcdef01234567",
            Some("drone shots"),
            &["udp://t.example:80".to_string()],
        );
        assert!(m.contains("xt=urn:btih:0123456789abcdef0123456789abcdef01234567"));
        assert!(m.contains("dn=drone%20shots"));
        assert!(m.contains("tr=udp%3A%2F%2Ft.example%3A80"));
    }

    #[test]
    fn looks_like_path_classifies_sources() {
        assert!(looks_like_path("/tmp/x.torrent"));
        assert!(looks_like_path("./rel.torrent"));
        assert!(!looks_like_path("magnet:?xt=urn:btih:abc"));
        assert!(!looks_like_path("https://example.com/x.torrent"));
    }

    #[test]
    fn parse_id_handles_numeric_and_hash() {
        assert!(matches!(parse_id("7").unwrap(), TorrentIdOrHash::Id(7)));
        let h = "0123456789abcdef0123456789abcdef01234567";
        assert!(matches!(parse_id(h).unwrap(), TorrentIdOrHash::Hash(_)));
        assert!(parse_id("xyz").is_err());
    }
}
