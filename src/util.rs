//! Small formatting helpers shared by the CLI and the TUI.

/// Format a byte count in binary units (KiB/MiB/…).
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Upload/download ratio as a short string (`∞` when nothing downloaded).
pub fn ratio(down: u64, up: u64) -> String {
    if down == 0 {
        "∞".to_string()
    } else {
        format!("{:.2}", up as f64 / down as f64)
    }
}

/// A fixed-width unicode progress bar like `███████░░░`.
pub fn progress_bar(fraction: f64, width: usize) -> String {
    let frac = fraction.clamp(0.0, 1.0);
    let filled = (frac * width as f64).round() as usize;
    let filled = filled.min(width);
    let mut s = String::with_capacity(width * 3);
    for _ in 0..filled {
        s.push('█');
    }
    for _ in filled..width {
        s.push('░');
    }
    s
}

/// Humanize a duration in seconds as `1h2m`, `14m`, `45s`, or `∞`.
pub fn human_eta(secs: Option<u64>) -> String {
    match secs {
        None => "—".to_string(),
        Some(s) if s == 0 => "0s".to_string(),
        Some(s) => {
            let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
            if h > 0 {
                format!("{h}h{m}m")
            } else if m > 0 {
                format!("{m}m{sec}s")
            } else {
                format!("{sec}s")
            }
        }
    }
}

/// Parse a human size like `"500G"`, `"200GiB"`, `"1.5T"`, `"unlimited"` into
/// bytes. `"unlimited"`/empty → `None` (no limit). Suffixes are binary
/// (K=KiB…); a bare number is bytes.
pub fn parse_size_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("unlimited") || s.eq_ignore_ascii_case("none") {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let digits_end = lower
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(lower.len());
    let (num, unit) = lower.split_at(digits_end);
    let value: f64 = num.parse().ok()?;
    let mult: f64 = match unit.trim() {
        "" | "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024f64.powi(2),
        "g" | "gb" | "gib" => 1024f64.powi(3),
        "t" | "tb" | "tib" => 1024f64.powi(4),
        "p" | "pb" | "pib" => 1024f64.powi(5),
        _ => return None,
    };
    Some((value * mult) as u64)
}

/// Copy `text` to the system clipboard via the platform CLI tool. Returns true
/// on success. Best-effort: no GUI dependency, and a missing tool just fails.
pub fn clipboard_copy(text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    // Candidate clipboard writers in preference order (macOS, Wayland, X11).
    let candidates: &[(&str, &[&str])] = &[
        ("pbcopy", &[]),
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
    ];

    for (cmd, args) in candidates {
        let child = Command::new(cmd)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                if stdin.write_all(text.as_bytes()).is_ok() {
                    drop(stdin);
                    if child.wait().map(|s| s.success()).unwrap_or(false) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_size_units() {
        assert_eq!(parse_size_bytes("unlimited"), None);
        assert_eq!(parse_size_bytes(""), None);
        assert_eq!(parse_size_bytes("512"), Some(512));
        assert_eq!(parse_size_bytes("1K"), Some(1024));
        assert_eq!(parse_size_bytes("500G"), Some(500 * 1024 * 1024 * 1024));
        assert_eq!(parse_size_bytes("1.5M"), Some((1.5 * 1048576.0) as u64));
        assert_eq!(parse_size_bytes("bogus"), None);
    }

    #[test]
    fn human_bytes_scales() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(8 * 1024 * 1024), "8.0 MiB");
    }

    #[test]
    fn progress_bar_fills() {
        assert_eq!(progress_bar(0.0, 4), "░░░░");
        assert_eq!(progress_bar(1.0, 4), "████");
        assert_eq!(progress_bar(0.5, 4), "██░░");
    }

    #[test]
    fn eta_formats() {
        assert_eq!(human_eta(None), "—");
        assert_eq!(human_eta(Some(45)), "45s");
        assert_eq!(human_eta(Some(3720)), "1h2m");
    }
}
