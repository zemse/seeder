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

/// A smooth progress bar with sub-cell precision: full cells are `█`, the
/// leading edge uses one of eight left-aligned partial blocks, and the unfilled
/// track is `░`. At width 4, `0.55` renders as `██▎░`.
pub fn progress_bar_fine(fraction: f64, width: usize) -> String {
    // Left-partial blocks ▏▎▍▌▋▊▉ for the 1/8…7/8 leading edge (index 0 unused).
    const PARTIALS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let frac = fraction.clamp(0.0, 1.0);
    let eighths = (frac * (width * 8) as f64).round() as usize;
    let full = (eighths / 8).min(width);
    let rem = eighths % 8;
    let mut s = String::with_capacity(width * 3);
    for _ in 0..full {
        s.push('█');
    }
    let mut used = full;
    if used < width && rem > 0 {
        s.push(PARTIALS[rem]);
        used += 1;
    }
    for _ in used..width {
        s.push('░');
    }
    s
}

/// Render a sequence of values as a unicode block sparkline (oldest → newest).
/// Empty input yields an empty string; a single non-zero peak still shows. The
/// scale is relative to the window's own max, so a flat line of any height
/// renders as the lowest visible block.
pub fn sparkline(values: &[u64]) -> String {
    const TICKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = values.iter().copied().max().unwrap_or(0);
    if max == 0 {
        // No activity in the window: show flat baseline dots, not blank.
        return "▁".repeat(values.len());
    }
    values
        .iter()
        .map(|&v| {
            let idx = ((v as f64 / max as f64) * (TICKS.len() - 1) as f64).round() as usize;
            TICKS[idx.min(TICKS.len() - 1)]
        })
        .collect()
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
    fn fine_progress_bar_fills_with_partials() {
        assert_eq!(progress_bar_fine(0.0, 4), "░░░░");
        assert_eq!(progress_bar_fine(1.0, 4), "████");
        assert_eq!(progress_bar_fine(0.5, 4), "██░░"); // exactly two cells
        // 0.55 of 4 cells = 17.6 eighths → round 18 → 2 full + 2/8 partial.
        assert_eq!(progress_bar_fine(0.55, 4), "██▎░");
        assert_eq!(progress_bar_fine(2.0, 4), "████"); // clamped
    }

    #[test]
    fn sparkline_scales_and_handles_edges() {
        assert_eq!(sparkline(&[]), "");
        assert_eq!(sparkline(&[0, 0, 0]), "▁▁▁"); // idle → flat baseline
        assert_eq!(sparkline(&[0, 100]), "▁█"); // min → max
        let s = sparkline(&[0, 2, 4, 8]);
        assert_eq!(s.chars().count(), 4);
        assert!(s.starts_with('▁') && s.ends_with('█')); // min baseline → peak
    }

    #[test]
    fn eta_formats() {
        assert_eq!(human_eta(None), "—");
        assert_eq!(human_eta(Some(45)), "45s");
        assert_eq!(human_eta(Some(3720)), "1h2m");
    }
}
