//! On-disk layout for seeder.
//!
//! Everything lives under a single app directory, `~/.seeder/` by default
//! (override with `$SEEDER_HOME`), identical on macOS and Linux:
//!
//! ```text
//! ~/.seeder/
//! ├── config.toml          # settings; daemon is sole writer
//! ├── data/
//! │   ├── stats.db         # SQLite: down/up totals + time-series
//! │   └── session/         # librqbit fastresume / session persistence
//! ├── logs/
//! │   └── seederd.log
//! └── run/
//!     ├── seeder.sock      # Unix socket (or $XDG_RUNTIME_DIR/seeder/ if set)
//!     └── seederd.pid
//! ```
//!
//! The Unix socket and pidfile prefer `$XDG_RUNTIME_DIR/seeder/` when that is
//! set (Linux tmpfs that the OS cleans up on logout), falling back to
//! `~/.seeder/run/`. On both platforms the socket path is kept under the 104
//! byte `sun_path` limit; we surface an error early if it would overflow.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The hard limit on a Unix domain socket path (`sockaddr_un.sun_path`) on
/// macOS/BSD. Linux allows 108; we use the smaller bound to stay portable.
const SUN_PATH_MAX: usize = 104;

/// Resolved set of paths for a seeder instance.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The app home directory (`~/.seeder` or `$SEEDER_HOME`).
    home: PathBuf,
    /// Directory holding the socket + pidfile (runtime dir if available).
    run: PathBuf,
}

impl Paths {
    /// Resolve all paths, honoring `$SEEDER_HOME` and `$XDG_RUNTIME_DIR`.
    ///
    /// This does not create any directories; call [`Paths::ensure_dirs`] for
    /// that. It does validate that the resulting socket path fits in
    /// `sun_path`.
    pub fn resolve() -> Result<Self> {
        let home = match std::env::var_os("SEEDER_HOME") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => default_home()?,
        };

        // Prefer an OS-managed runtime dir for the socket/pid when present;
        // this is the XDG convention on Linux and keeps tmpfs cleanup working.
        let run = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(v) if !v.is_empty() => PathBuf::from(v).join("seeder"),
            _ => home.join("run"),
        };

        let paths = Self { home, run };

        // Validate the socket path length up front — a too-long path is a
        // confusing runtime failure deep inside the listener otherwise.
        let sock = paths.socket();
        let len = sock.as_os_str().len();
        if len > SUN_PATH_MAX {
            anyhow::bail!(
                "socket path is {len} bytes, exceeds the {SUN_PATH_MAX}-byte limit: {}\n\
                 set $XDG_RUNTIME_DIR or $SEEDER_HOME to a shorter path",
                sock.display()
            );
        }

        Ok(paths)
    }

    /// Create all directories in the layout (idempotent).
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.home,
            &self.data(),
            &self.session(),
            &self.logs(),
            &self.run,
        ] {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating directory {}", dir.display()))?;
        }
        Ok(())
    }

    /// `~/.seeder/`
    #[allow(dead_code)] // used by the engine/relay layers in M2+
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// `~/.seeder/config.toml`
    pub fn config_file(&self) -> PathBuf {
        self.home.join("config.toml")
    }

    /// `~/.seeder/data/`
    pub fn data(&self) -> PathBuf {
        self.home.join("data")
    }

    /// `~/.seeder/data/stats.db`
    #[allow(dead_code)] // first read by the stats sampler in M2
    pub fn stats_db(&self) -> PathBuf {
        self.data().join("stats.db")
    }

    /// `~/.seeder/data/session/` — librqbit persistence folder.
    pub fn session(&self) -> PathBuf {
        self.data().join("session")
    }

    /// `~/.seeder/logs/`
    pub fn logs(&self) -> PathBuf {
        self.home.join("logs")
    }

    /// `~/.seeder/logs/seederd.log`
    pub fn log_file(&self) -> PathBuf {
        self.logs().join("seederd.log")
    }

    /// Runtime dir holding the socket + pidfile.
    #[allow(dead_code)] // accessor for symmetry; socket()/pid_file() are used directly
    pub fn run(&self) -> &Path {
        &self.run
    }

    /// The Unix domain socket the daemon listens on.
    pub fn socket(&self) -> PathBuf {
        self.run.join("seeder.sock")
    }

    /// The daemon pidfile (also used as the single-instance flock target).
    pub fn pid_file(&self) -> PathBuf {
        self.run.join("seederd.pid")
    }
}

/// Default home: `$HOME/.seeder`, matching the cargo/rustup/ollama convention
/// of a single dotfolder rather than split XDG dirs.
fn default_home() -> Result<PathBuf> {
    let dirs =
        directories::UserDirs::new().context("could not determine the user's home directory")?;
    Ok(dirs.home_dir().join(".seeder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: resolve `Paths` with a controlled environment.
    fn with_env<F: FnOnce()>(home: Option<&str>, runtime: Option<&str>, f: F) {
        // These tests mutate process-global env; they must not run in parallel
        // with each other. `cargo test` runs tests in one binary concurrently,
        // so we guard with a mutex.
        use std::sync::Mutex;
        static LOCK: Mutex<()> = Mutex::new(());
        let _g = LOCK.lock().unwrap();

        let prev_home = std::env::var_os("SEEDER_HOME");
        let prev_rt = std::env::var_os("XDG_RUNTIME_DIR");
        match home {
            Some(h) => std::env::set_var("SEEDER_HOME", h),
            None => std::env::remove_var("SEEDER_HOME"),
        }
        match runtime {
            Some(r) => std::env::set_var("XDG_RUNTIME_DIR", r),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }

        f();

        match prev_home {
            Some(v) => std::env::set_var("SEEDER_HOME", v),
            None => std::env::remove_var("SEEDER_HOME"),
        }
        match prev_rt {
            Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }
    }

    #[test]
    fn seeder_home_override_is_honored() {
        with_env(Some("/tmp/seeder-test-home"), None, || {
            let p = Paths::resolve().unwrap();
            assert_eq!(p.home(), Path::new("/tmp/seeder-test-home"));
            assert_eq!(
                p.config_file(),
                Path::new("/tmp/seeder-test-home/config.toml")
            );
            // No XDG_RUNTIME_DIR → socket under home/run.
            assert_eq!(
                p.socket(),
                Path::new("/tmp/seeder-test-home/run/seeder.sock")
            );
        });
    }

    #[test]
    fn xdg_runtime_dir_is_preferred_for_socket() {
        with_env(Some("/tmp/seeder-test-home"), Some("/tmp/xdg-rt"), || {
            let p = Paths::resolve().unwrap();
            assert_eq!(p.socket(), Path::new("/tmp/xdg-rt/seeder/seeder.sock"));
            assert_eq!(p.pid_file(), Path::new("/tmp/xdg-rt/seeder/seederd.pid"));
            // But data/logs stay under home.
            assert_eq!(
                p.stats_db(),
                Path::new("/tmp/seeder-test-home/data/stats.db")
            );
        });
    }

    #[test]
    fn overlong_socket_path_is_rejected() {
        let long = format!("/tmp/{}", "x".repeat(120));
        with_env(Some(&long), None, || {
            assert!(Paths::resolve().is_err());
        });
    }

    #[test]
    fn ensure_dirs_creates_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("seeder-home");
        with_env(Some(home.to_str().unwrap()), None, || {
            let p = Paths::resolve().unwrap();
            p.ensure_dirs().unwrap();
            assert!(p.data().is_dir());
            assert!(p.session().is_dir());
            assert!(p.logs().is_dir());
            assert!(p.run().is_dir());
        });
    }
}
