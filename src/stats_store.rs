//! Durable down/up accounting in `~/.seeder/data/stats.db` (SQLite).
//!
//! librqbit's per-torrent counters are per-session — they reset on restart and
//! vanish when a torrent is removed. For all-time accounting we keep our own
//! durable store, fed by the daemon's stats sampler. The store is intentionally
//! "dumb": it applies deltas the daemon computes (reset-safe) and appends a
//! time series; it doesn't talk to the engine.
//!
//! Wrapped behind a `Mutex<Connection>` — SQLite writes here are tiny and
//! infrequent (every `stats.sample_interval`), and the sampler calls into it
//! from a `spawn_blocking` context.

use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use rusqlite::{params, Connection};

/// Cumulative downloaded/uploaded byte counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub downloaded: u64,
    pub uploaded: u64,
}

pub struct StatsStore {
    conn: Mutex<Connection>,
}

impl StatsStore {
    /// Open (creating + migrating) the database at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating stats dir {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening stats db {}", path.display()))?;
        // WAL keeps the single-writer daemon snappy and crash-safe.
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory store (tests).
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Apply one sample for a torrent in a single transaction:
    /// upsert its metadata, add the (already reset-safe) deltas to its lifetime
    /// totals and to the global totals, and append a time-series row.
    pub fn apply_sample(
        &self,
        ts: i64,
        info_hash: &str,
        name: &str,
        size_bytes: u64,
        delta_down: u64,
        delta_up: u64,
        finished: bool,
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().context("begin stats tx")?;

        // Upsert per-torrent row; keep the earliest added_at, refresh name/size,
        // and accumulate lifetime totals.
        tx.execute(
            "INSERT INTO torrents (info_hash, name, size, added_at, completed_at, downloaded, uploaded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(info_hash) DO UPDATE SET
                name = excluded.name,
                size = excluded.size,
                downloaded = downloaded + excluded.downloaded,
                uploaded = uploaded + excluded.uploaded,
                completed_at = COALESCE(completed_at, excluded.completed_at)",
            params![
                info_hash,
                name,
                size_bytes as i64,
                ts,
                if finished { Some(ts) } else { None },
                delta_down as i64,
                delta_up as i64,
            ],
        )
        .context("upsert torrent")?;

        // Global lifetime totals.
        add_total(&tx, "downloaded", delta_down)?;
        add_total(&tx, "uploaded", delta_up)?;

        // Time series (cumulative per-torrent values after applying the delta).
        let (cum_down, cum_up): (i64, i64) = tx
            .query_row(
                "SELECT downloaded, uploaded FROM torrents WHERE info_hash = ?1",
                params![info_hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("read cumulative")?;
        tx.execute(
            "INSERT INTO samples (ts, info_hash, cum_downloaded, cum_uploaded) VALUES (?1,?2,?3,?4)",
            params![ts, info_hash, cum_down, cum_up],
        )
        .context("append sample")?;

        tx.commit().context("commit stats tx")?;
        Ok(())
    }

    /// Global all-time totals since install.
    pub fn global_totals(&self) -> Result<Totals> {
        let conn = self.conn.lock().unwrap();
        Ok(Totals {
            downloaded: read_total(&conn, "downloaded")?,
            uploaded: read_total(&conn, "uploaded")?,
        })
    }

    /// Lifetime totals for one torrent, if recorded.
    pub fn torrent_totals(&self, info_hash: &str) -> Result<Option<Totals>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT downloaded, uploaded FROM torrents WHERE info_hash = ?1",
                params![info_hash],
                |r| {
                    Ok(Totals {
                        downloaded: r.get::<_, i64>(0)? as u64,
                        uploaded: r.get::<_, i64>(1)? as u64,
                    })
                },
            )
            .ok();
        Ok(row)
    }

    /// Info-hashes whose data finished downloading before `cutoff_ts`. Used by
    /// the relay role to expire re-seeded data once it's older than the
    /// configured retention window (only completed torrents are candidates —
    /// an in-progress download is never auto-removed).
    pub fn torrents_completed_before(&self, cutoff_ts: i64) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT info_hash FROM torrents \
             WHERE completed_at IS NOT NULL AND completed_at < ?1",
        )?;
        let hashes = stmt
            .query_map(params![cutoff_ts], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(hashes)
    }

    /// Delete time-series samples older than `cutoff_ts` (retention). Lifetime
    /// totals in `torrents`/`totals` are never pruned.
    pub fn prune_samples(&self, cutoff_ts: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn
            .execute("DELETE FROM samples WHERE ts < ?1", params![cutoff_ts])
            .context("pruning samples")?;
        Ok(n)
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS torrents (
            info_hash    TEXT PRIMARY KEY,
            name         TEXT NOT NULL,
            size         INTEGER NOT NULL,
            added_at     INTEGER NOT NULL,
            completed_at INTEGER,
            downloaded   INTEGER NOT NULL DEFAULT 0,
            uploaded     INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS samples (
            ts             INTEGER NOT NULL,
            info_hash      TEXT NOT NULL,
            cum_downloaded INTEGER NOT NULL,
            cum_uploaded   INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_samples_ts ON samples(ts);
         CREATE TABLE IF NOT EXISTS totals (
            key   TEXT PRIMARY KEY,
            value INTEGER NOT NULL
         );",
    )
    .context("migrating stats db")?;
    Ok(())
}

fn add_total(conn: &Connection, key: &str, delta: u64) -> Result<()> {
    conn.execute(
        "INSERT INTO totals (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = value + excluded.value",
        params![key, delta as i64],
    )
    .with_context(|| format!("updating total {key}"))?;
    Ok(())
}

fn read_total(conn: &Connection, key: &str) -> Result<u64> {
    let v: Option<i64> = conn
        .query_row(
            "SELECT value FROM totals WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .ok();
    Ok(v.unwrap_or(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_totals_across_samples() {
        let s = StatsStore::open_in_memory().unwrap();
        s.apply_sample(100, "aa", "t", 1000, 10, 1, false).unwrap();
        s.apply_sample(110, "aa", "t", 1000, 5, 2, false).unwrap();
        s.apply_sample(120, "bb", "u", 2000, 7, 0, true).unwrap();

        let g = s.global_totals().unwrap();
        assert_eq!(g.downloaded, 22);
        assert_eq!(g.uploaded, 3);

        let aa = s.torrent_totals("aa").unwrap().unwrap();
        assert_eq!(aa.downloaded, 15);
        assert_eq!(aa.uploaded, 3);
        assert!(s.torrent_totals("missing").unwrap().is_none());
    }

    #[test]
    fn completed_before_lists_only_old_finished_torrents() {
        let s = StatsStore::open_in_memory().unwrap();
        // "aa" finished at ts=100, "bb" finished at ts=300, "cc" never finished.
        s.apply_sample(100, "aa", "t", 1000, 10, 1, true).unwrap();
        s.apply_sample(300, "bb", "u", 1000, 10, 1, true).unwrap();
        s.apply_sample(120, "cc", "v", 1000, 10, 1, false).unwrap();

        let expired = s.torrents_completed_before(200).unwrap();
        assert_eq!(expired, vec!["aa".to_string()]); // bb too new, cc unfinished

        // Cutoff after both → both finished ones, not cc.
        let mut all = s.torrents_completed_before(400).unwrap();
        all.sort();
        assert_eq!(all, vec!["aa".to_string(), "bb".to_string()]);
    }

    #[test]
    fn prune_drops_old_samples_only() {
        let s = StatsStore::open_in_memory().unwrap();
        s.apply_sample(100, "aa", "t", 1000, 10, 1, false).unwrap();
        s.apply_sample(200, "aa", "t", 1000, 10, 1, false).unwrap();
        let removed = s.prune_samples(150).unwrap();
        assert_eq!(removed, 1);
        // Lifetime totals survive pruning.
        assert_eq!(s.torrent_totals("aa").unwrap().unwrap().downloaded, 20);
    }
}
