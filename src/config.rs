//! `~/.seeder/config.toml` — load, save, and the typed settings shape.
//!
//! The daemon is the **sole writer**: `config set` / `relay config set` send a
//! change over the socket and the daemon rewrites the file atomically (write to
//! a temp file in the same dir, then `rename`). That avoids a CLI↔daemon write
//! race. This module provides the typed representation plus the load/save
//! primitives; the daemon owns the policy of who calls `save`.
//!
//! Every field has a serde default so a partial (or empty, or future-version)
//! `config.toml` still deserializes — forward/backward compatible.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Top-level configuration, mirroring `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where downloaded data is written.
    pub download_dir: String,
    /// Inclusive listen port range, e.g. `"4240-4250"`.
    pub listen_ports: String,
    /// `"off"` keeps seeding; otherwise a duration like `"30m"`.
    pub idle_shutdown: String,

    pub limits: Limits,
    pub stats: Stats,
    pub nat: Nat,
    pub relay: Relay,
}

/// Global bandwidth limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// `"unlimited"` or a rate like `"2M"`.
    pub download: String,
    pub upload: String,
}

/// Stats sampler settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stats {
    /// How often the daemon samples down/up counters, e.g. `"10s"`.
    pub sample_interval: String,
    /// Retention policy for the high-frequency samples table, e.g.
    /// `"raw:7d,hourly"`. Lifetime totals are always kept.
    pub retention: String,
}

/// NAT-layer settings beyond librqbit's built-in UPnP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Nat {
    /// Auto-disabled when relay mode is on (cloud firewall is the gate).
    pub upnp: bool,
}

/// Relay-role settings (`[relay]`). See PLAN.md "Relay mode".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Relay {
    pub enabled: bool,
    /// Public / Elastic IP to advertise to peers and the DHT.
    pub announce_ip: String,
    pub bind: String,
    /// `keep` | `after:2-copies` | `max:200G` | `ttl:7d`.
    pub retention: String,
    /// Egress cost guard, e.g. `"500G"`; `"unlimited"` to disable.
    pub egress_cap: String,
    /// Info-hashes / friend keys permitted (empty = open to anyone with the
    /// magnet).
    pub allow: Vec<String>,
}

/// The default download directory: the OS's real "Downloads" folder.
///
/// On macOS this is always `~/Downloads`. On Linux it is the XDG
/// `XDG_DOWNLOAD_DIR` (so a relocated/localised Downloads is honoured), falling
/// back to `~/Downloads` when no desktop user-dirs are configured (e.g. a
/// headless server) — never a `~/seeder`-style folder. The directory is created
/// on first use if it doesn't exist. Each torrent lands in its own subfolder
/// here, like a browser download.
fn default_download_dir() -> String {
    directories::UserDirs::new()
        .and_then(|d| d.download_dir().map(|p| p.to_path_buf()))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "~/Downloads".to_string())
}

impl Default for Config {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir(),
            listen_ports: "4240-4250".to_string(),
            idle_shutdown: "off".to_string(),
            limits: Limits::default(),
            stats: Stats::default(),
            nat: Nat::default(),
            relay: Relay::default(),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            download: "unlimited".to_string(),
            upload: "unlimited".to_string(),
        }
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            sample_interval: "10s".to_string(),
            retention: "raw:7d,hourly".to_string(),
        }
    }
}

impl Default for Nat {
    fn default() -> Self {
        Self { upnp: true }
    }
}

impl Default for Relay {
    fn default() -> Self {
        Self {
            enabled: false,
            announce_ip: String::new(),
            bind: "0.0.0.0".to_string(),
            retention: "keep".to_string(),
            egress_cap: "unlimited".to_string(),
            allow: Vec::new(),
        }
    }
}

impl Config {
    /// Load from `path`. A missing file yields [`Config::default`] (so a fresh
    /// install Just Works); a present-but-malformed file is an error.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => {
                toml::from_str(&s).with_context(|| format!("parsing config {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading config {}", path.display())),
        }
    }

    /// Atomically write to `path`: serialize, write a sibling temp file, fsync,
    /// then rename over the target. The rename is atomic on POSIX, so a reader
    /// never observes a half-written config.
    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self).context("serializing config")?;

        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating config dir {}", dir.display()))?;

        // Temp file in the *same directory* so the rename is on one filesystem.
        let tmp = tmp_sibling(path);
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)
                .with_context(|| format!("creating temp config {}", tmp.display()))?;
            f.write_all(body.as_bytes())
                .context("writing temp config")?;
            f.sync_all().context("fsync temp config")?;
        }
        std::fs::rename(&tmp, path)
            .with_context(|| format!("renaming {} -> {}", tmp.display(), path.display()))?;
        Ok(())
    }
}

impl Config {
    /// Read a single dotted config key as a string. Kept as an explicit match
    /// (rather than a reflective walk) so the supported keys are obvious and
    /// typo-proof, and shared by the CLI and the daemon.
    pub fn get_field(&self, key: &str) -> Result<String> {
        let v = match key {
            "download_dir" => self.download_dir.clone(),
            "listen_ports" => self.listen_ports.clone(),
            "idle_shutdown" => self.idle_shutdown.clone(),
            "limits.download" => self.limits.download.clone(),
            "limits.upload" => self.limits.upload.clone(),
            "stats.sample_interval" => self.stats.sample_interval.clone(),
            "stats.retention" => self.stats.retention.clone(),
            "nat.upnp" => self.nat.upnp.to_string(),
            "relay.enabled" => self.relay.enabled.to_string(),
            "relay.announce_ip" => self.relay.announce_ip.clone(),
            "relay.bind" => self.relay.bind.clone(),
            "relay.retention" => self.relay.retention.clone(),
            "relay.egress_cap" => self.relay.egress_cap.clone(),
            "relay.allow" => self.relay.allow.join(","),
            other => anyhow::bail!("unknown config key: {other}"),
        };
        Ok(v)
    }

    /// Set a single dotted config key from its string representation.
    pub fn set_field(&mut self, key: &str, value: &str) -> Result<()> {
        match key {
            "download_dir" => self.download_dir = value.to_string(),
            "listen_ports" => self.listen_ports = value.to_string(),
            "idle_shutdown" => self.idle_shutdown = value.to_string(),
            "limits.download" => self.limits.download = value.to_string(),
            "limits.upload" => self.limits.upload = value.to_string(),
            "stats.sample_interval" => self.stats.sample_interval = value.to_string(),
            "stats.retention" => self.stats.retention = value.to_string(),
            "nat.upnp" => self.nat.upnp = parse_bool(value)?,
            "relay.enabled" => self.relay.enabled = parse_bool(value)?,
            "relay.announce_ip" => self.relay.announce_ip = value.to_string(),
            "relay.bind" => self.relay.bind = value.to_string(),
            "relay.retention" => self.relay.retention = value.to_string(),
            "relay.egress_cap" => self.relay.egress_cap = value.to_string(),
            "relay.allow" => {
                self.relay.allow = value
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
}

/// Parse a permissive boolean (`true/yes/on/1` vs `false/no/off/0`).
fn parse_bool(s: &str) -> Result<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        other => anyhow::bail!("expected a boolean, got {other:?}"),
    }
}

/// A temp path next to `path`, e.g. `config.toml` -> `config.toml.tmp`.
fn tmp_sibling(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_round_trips_through_toml() {
        let c = Config::default();
        let s = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(c, back);
    }

    #[test]
    fn missing_file_is_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nope.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
    }

    #[test]
    fn save_then_load_is_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut c = Config::default();
        c.download_dir = "/data/dl".to_string();
        c.relay.allow.push("abc123".to_string());
        c.save(&path).unwrap();
        assert!(path.exists());
        assert_eq!(Config::load(&path).unwrap(), c);
    }

    #[test]
    fn partial_config_fills_defaults() {
        // Only one field set; everything else should default.
        let toml = r#"download_dir = "/x""#;
        let c: Config = toml::from_str(toml).unwrap();
        assert_eq!(c.download_dir, "/x");
        assert_eq!(c.listen_ports, "4240-4250");
        assert!(c.nat.upnp);
        assert!(!c.relay.enabled);
    }

    #[test]
    fn unknown_field_is_rejected() {
        // deny_unknown_fields guards against typos in hand-edited configs.
        let toml = r#"downlod_dir = "/x""#;
        assert!(toml::from_str::<Config>(toml).is_err());
    }

    #[test]
    fn get_set_field_round_trip() {
        let mut cfg = Config::default();
        cfg.set_field("limits.upload", "2M").unwrap();
        assert_eq!(cfg.get_field("limits.upload").unwrap(), "2M");

        cfg.set_field("nat.upnp", "off").unwrap();
        assert_eq!(cfg.get_field("nat.upnp").unwrap(), "false");

        cfg.set_field("relay.allow", "aaa, bbb ,ccc").unwrap();
        assert_eq!(cfg.relay.allow, vec!["aaa", "bbb", "ccc"]);
        assert_eq!(cfg.get_field("relay.allow").unwrap(), "aaa,bbb,ccc");
    }

    #[test]
    fn unknown_key_errors() {
        let mut cfg = Config::default();
        assert!(cfg.get_field("nope").is_err());
        assert!(cfg.set_field("nope", "x").is_err());
    }
}
