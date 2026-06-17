//! Best-effort desktop notifications (download complete, etc.).
//!
//! Shells out to the platform notifier — `osascript` on macOS, `notify-send`
//! on Linux — rather than pulling a GUI dependency. Failures are silently
//! ignored: a missing notifier must never disrupt the daemon.

use std::process::{Command, Stdio};

/// Fire a notification with `title` and `body`. Non-blocking, fire-and-forget.
pub fn notify(title: &str, body: &str) {
    let _ = spawn(title, body);
}

#[cfg(target_os = "macos")]
fn spawn(title: &str, body: &str) -> std::io::Result<()> {
    // AppleScript string literals: escape backslashes and quotes.
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(title)
    );
    Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "linux")]
fn spawn(title: &str, body: &str) -> std::io::Result<()> {
    Command::new("notify-send")
        .arg(title)
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn spawn(_title: &str, _body: &str) -> std::io::Result<()> {
    Ok(())
}
