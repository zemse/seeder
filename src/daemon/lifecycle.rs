//! Daemon process lifecycle: the single-instance lock.
//!
//! We use **flock on the pidfile** (the transmission/syncthing idiom): a held
//! exclusive lock means a daemon is running. The lock is released automatically
//! when the holder exits — even on crash or `kill -9` — so there is no stale
//! lock to clean up, unlike a bare PID file. The PID written into the file is
//! advisory (for `daemon status`), not the liveness signal.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsFd;
use std::path::Path;

use anyhow::{Context, Result};
use rustix::fs::{flock, FlockOperation};

/// A held single-instance lock. Keep it alive for the daemon's lifetime; drop
/// (or process exit) releases the flock.
pub struct InstanceLock {
    _file: File,
}

/// Outcome of trying to acquire the single-instance lock.
pub enum LockResult {
    /// We are the sole daemon; hold this for the process lifetime.
    Acquired(InstanceLock),
    /// Another daemon already holds the lock (its PID, if readable).
    AlreadyRunning { pid: Option<u32> },
}

/// Try to acquire the exclusive single-instance lock on `pid_path`.
///
/// On success the file is truncated and our PID written. The lock is *not*
/// blocking: if another process holds it we return [`LockResult::AlreadyRunning`]
/// rather than waiting.
pub fn acquire(pid_path: &Path) -> Result<LockResult> {
    if let Some(dir) = pid_path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating run dir {}", dir.display()))?;
    }

    // Open without truncating — we must not clobber a live daemon's PID before
    // we know we hold the lock.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(pid_path)
        .with_context(|| format!("opening pidfile {}", pid_path.display()))?;

    match flock(file.as_fd(), FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            // We own it. Record our PID.
            use std::io::Seek;
            file.set_len(0).context("truncating pidfile")?;
            file.rewind().context("rewinding pidfile")?;
            writeln!(file, "{}", std::process::id()).context("writing pid")?;
            file.flush().ok();
            Ok(LockResult::Acquired(InstanceLock { _file: file }))
        }
        Err(e) if e == rustix::io::Errno::WOULDBLOCK || e == rustix::io::Errno::AGAIN => {
            let pid = std::fs::read_to_string(pid_path)
                .ok()
                .and_then(|s| s.trim().parse().ok());
            Ok(LockResult::AlreadyRunning { pid })
        }
        Err(e) => Err(e).context("flock on pidfile"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_writes_pid_and_holds_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let pid_path = tmp.path().join("seederd.pid");

        let first = acquire(&pid_path).unwrap();
        assert!(matches!(first, LockResult::Acquired(_)));

        let contents = std::fs::read_to_string(&pid_path).unwrap();
        assert_eq!(contents.trim(), std::process::id().to_string());

        // A second acquire from *this same process* on a different fd: flock is
        // per-open-file-description, so a distinct fd cannot take the exclusive
        // lock while the first is held.
        let second = acquire(&pid_path).unwrap();
        assert!(matches!(second, LockResult::AlreadyRunning { .. }));

        // Releasing the first lets the next acquire succeed.
        drop(first);
        let third = acquire(&pid_path).unwrap();
        assert!(matches!(third, LockResult::Acquired(_)));
    }
}
