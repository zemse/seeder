//! Open a downloaded file/folder in the desktop environment, or reveal it in
//! the file manager. Local-only by design: the TUI and the daemon share a host
//! (they talk over a Unix socket), so the opener runs where the data lives.
//!
//! Like [`crate::notify`], this shells out to the platform tool rather than
//! pulling a GUI dependency, and detaches stdio so the spawned app can never
//! corrupt the TUI's alternate screen.

use std::process::{Command, Stdio};

/// Open `path` with the OS default handler — a file opens in its associated
/// app (a PDF in Preview, a `.zip` in the archiver), a folder in the file
/// manager.
pub fn open(path: &str) -> std::io::Result<()> {
    spawn_open(path)
}

/// Reveal `path` in the file manager, selecting the item where the platform
/// supports it (macOS Finder does; on Linux we open the containing folder).
pub fn reveal(path: &str) -> std::io::Result<()> {
    spawn_reveal(path)
}

#[cfg(target_os = "macos")]
fn spawn_open(path: &str) -> std::io::Result<()> {
    detached(Command::new("open").arg(path))
}

#[cfg(target_os = "macos")]
fn spawn_reveal(path: &str) -> std::io::Result<()> {
    // `-R` reveals and selects the item in a Finder window.
    detached(Command::new("open").arg("-R").arg(path))
}

#[cfg(target_os = "linux")]
fn spawn_open(path: &str) -> std::io::Result<()> {
    detached(Command::new("xdg-open").arg(path))
}

#[cfg(target_os = "linux")]
fn spawn_reveal(path: &str) -> std::io::Result<()> {
    // No portable "reveal & select"; open the containing directory instead.
    let dir = std::path::Path::new(path)
        .parent()
        .unwrap_or_else(|| std::path::Path::new(path));
    detached(Command::new("xdg-open").arg(dir))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn spawn_open(_path: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn spawn_reveal(_path: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn detached(cmd: &mut Command) -> std::io::Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
