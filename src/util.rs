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

#[cfg(test)]
mod tests {
    use super::*;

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
