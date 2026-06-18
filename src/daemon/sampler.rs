//! The stats sampler: periodically reads the engine's per-torrent counters,
//! computes **reset-safe** deltas, and feeds them to the durable [`StatsStore`].
//!
//! We account using librqbit's **session** counters — `fetched_bytes` (bytes
//! actually pulled from peers) for downloads and `uploaded_bytes` for uploads.
//! Both start at 0 when the session starts and only count real network traffic,
//! so a pure seed contributes 0 downloaded and resumed data is never miscounted
//! as "downloaded".
//!
//! Reset-safety: these counters reset to 0 on daemon restart / re-add. We keep
//! the last observed value per torrent **in memory**; an unseen torrent
//! baselines at 0 (so its current value is counted), and a counter that goes
//! *backwards* (a reset) is treated as the new delta. The durable cumulative
//! total in the DB carries across restarts, so summing per-session deltas yields
//! the lifetime total without double counting.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tracing::{debug, info, warn};

use super::state::AppState;

/// Run the sampling loop until shutdown is requested.
pub async fn run(state: Arc<AppState>) {
    // Per-info-hash last-observed (downloaded, uploaded) engine counters.
    let mut last: HashMap<String, (u64, u64)> = HashMap::new();
    // Completion notifications: torrents seen mid-download, and those already
    // notified, so we notify exactly once on the download→complete transition
    // (and never for a torrent that was already complete when first seen, e.g.
    // a freshly shared/seeded file).
    let mut seen_unfinished: std::collections::HashSet<String> = Default::default();
    let mut notified: std::collections::HashSet<String> = Default::default();

    loop {
        let interval = sample_interval(&state).await;
        tokio::select! {
            _ = state.shutdown.cancelled() => {
                debug!("stats sampler stopping");
                return;
            }
            _ = tokio::time::sleep(interval) => {}
        }

        // Snapshot the engine (sync, cheap), then persist off the runtime.
        let rows: Vec<SampleRow> = state
            .engine
            .list()
            .into_iter()
            .map(|s| SampleRow {
                info_hash: s.info_hash,
                name: s.name,
                size: s.size_bytes,
                // Account on network-fetched bytes, not bytes-had, so seeds and
                // resumed data aren't miscounted as downloads.
                cum_down: s.fetched_bytes,
                cum_up: s.uploaded_bytes,
                finished: matches!(s.state, crate::protocol::TorrentState::Seeding),
            })
            .collect();

        let ts = unix_now();
        let mut to_apply = Vec::new();
        for r in rows {
            // Unseen torrent baselines at 0: its counters genuinely started at 0
            // this session, so the current value is all real traffic to count.
            let (ld, lu) = last.get(&r.info_hash).copied().unwrap_or((0, 0));
            let (d_down, d_up) = (delta(r.cum_down, ld), delta(r.cum_up, lu));
            last.insert(r.info_hash.clone(), (r.cum_down, r.cum_up));

            // Completion notification on the download→complete transition.
            if r.finished {
                if seen_unfinished.contains(&r.info_hash) && notified.insert(r.info_hash.clone()) {
                    crate::notify::notify("seeder — download complete", &r.name);
                }
            } else {
                seen_unfinished.insert(r.info_hash.clone());
            }

            to_apply.push((r, d_down, d_up));
        }

        let stats = state.stats.clone();
        let applied = tokio::task::spawn_blocking(move || {
            for (r, d_down, d_up) in &to_apply {
                if let Err(e) = stats.apply_sample(
                    ts,
                    &r.info_hash,
                    &r.name,
                    r.size,
                    *d_down,
                    *d_up,
                    r.finished,
                ) {
                    warn!(error = %e, info_hash = %r.info_hash, "recording stats sample");
                }
            }
            to_apply.len()
        })
        .await;

        if let Ok(n) = applied {
            if n > 0 {
                debug!(torrents = n, "stats sampled");
            }
        }

        // Apply retention to the high-frequency samples table (lifetime totals
        // are never pruned). `raw:<dur>` keeps raw samples for that window.
        if let Some(window) = raw_retention(&state).await {
            let cutoff = ts - window.as_secs() as i64;
            let stats = state.stats.clone();
            let _ = tokio::task::spawn_blocking(move || stats.prune_samples(cutoff)).await;
        }

        // Apply global rate limits and the relay egress-cap cost guard.
        enforce_limits(&state).await;
        // Relay store-and-forward: expire re-seeded data past its retention.
        enforce_retention(&state, ts).await;
    }
}

/// When the relay role is on and `relay.retention` is a finite window, remove
/// (with data) any re-seeded torrent that finished downloading longer ago than
/// the window — the store-and-forward TTL that keeps a relay's disk bounded.
/// `relay.retention = "keep"`/empty means never expire.
async fn enforce_retention(state: &Arc<AppState>, now_ts: i64) {
    let cfg = state.config().await;
    if !cfg.relay.enabled {
        return;
    }
    let Some(window) = parse_retention(&cfg.relay.retention) else {
        return;
    };
    let cutoff = now_ts - window.as_secs() as i64;
    let expired = match state.stats.torrents_completed_before(cutoff) {
        Ok(h) if !h.is_empty() => h,
        _ => return,
    };
    // Only act on torrents still managed by the engine (skip already-removed
    // ones, whose durable stats row lingers by design).
    let live: std::collections::HashSet<String> = state
        .engine
        .list()
        .into_iter()
        .map(|s| s.info_hash)
        .collect();
    for hash in expired.into_iter().filter(|h| live.contains(h)) {
        match state.engine.remove(&hash, true).await {
            Ok(()) => info!(%hash, "relay retention: expired re-seeded data removed"),
            Err(e) => warn!(%hash, error = %e, "relay retention: removal failed"),
        }
    }
}

/// Parse a `relay.retention` value into an expiry window. `"keep"`, `"forever"`,
/// or empty mean "never expire" (`None`); otherwise a humantime duration
/// like `"7d"` / `"48h"`.
fn parse_retention(spec: &str) -> Option<Duration> {
    let s = spec.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("keep") || s.eq_ignore_ascii_case("forever") {
        return None;
    }
    humantime::parse_duration(s).ok()
}

/// Apply the configured global bandwidth limits, and — when the relay role is
/// on — halt seeding once the egress cap is reached (a hard cost guard).
async fn enforce_limits(state: &Arc<AppState>) {
    use std::num::NonZeroU32;
    use std::sync::atomic::Ordering;

    let cfg = state.config().await;

    // Global up/down rate limits (bytes/s; "unlimited" → no limit).
    let to_bps = |s: &str| crate::util::parse_size_bytes(s).and_then(|b| NonZeroU32::new(b as u32));
    state.engine.set_upload_limit(to_bps(&cfg.limits.upload));
    state
        .engine
        .set_download_limit(to_bps(&cfg.limits.download));

    if !cfg.relay.enabled {
        return;
    }

    // Egress cap: once all-time upload exceeds the cap, pause everything. The
    // flag latches so we only pause once and `relay status` can report it.
    if let Some(cap) = crate::util::parse_size_bytes(&cfg.relay.egress_cap) {
        let used = state.stats.global_totals().map(|t| t.uploaded).unwrap_or(0);
        if used >= cap && !state.relay_egress_capped.swap(true, Ordering::Relaxed) {
            let n = state.engine.pause_all().await;
            warn!(
                used,
                cap,
                paused = n,
                "relay egress cap reached; seeding halted"
            );
        }
    }
}

struct SampleRow {
    info_hash: String,
    name: String,
    size: u64,
    cum_down: u64,
    cum_up: u64,
    finished: bool,
}

/// Reset-safe delta: if the counter went backwards, the engine reset it, so the
/// current value *is* the delta.
fn delta(current: u64, last: u64) -> u64 {
    if current >= last {
        current - last
    } else {
        current
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn sample_interval(state: &Arc<AppState>) -> Duration {
    let raw = state.config().await.stats.sample_interval;
    humantime::parse_duration(&raw).unwrap_or_else(|_| Duration::from_secs(10))
}

/// Extract the `raw:<dur>` window from a retention spec like
/// `"raw:7d,hourly"`. Returns `None` if absent or unparseable (keep forever).
async fn raw_retention(state: &Arc<AppState>) -> Option<Duration> {
    let spec = state.config().await.stats.retention;
    spec.split(',')
        .map(str::trim)
        .find_map(|part| part.strip_prefix("raw:"))
        .and_then(|d| humantime::parse_duration(d).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_is_reset_safe() {
        assert_eq!(delta(100, 60), 40); // normal growth
        assert_eq!(delta(100, 100), 0); // no change
        assert_eq!(delta(30, 100), 30); // counter reset → count current
    }

    #[test]
    fn retention_keep_means_never_expire() {
        assert_eq!(parse_retention("keep"), None);
        assert_eq!(parse_retention("forever"), None);
        assert_eq!(parse_retention(""), None);
        assert_eq!(parse_retention("  "), None);
        assert_eq!(parse_retention("7d"), Some(Duration::from_secs(7 * 86400)));
        assert_eq!(parse_retention("48h"), Some(Duration::from_secs(48 * 3600)));
        assert_eq!(parse_retention("bogus"), None);
    }
}
