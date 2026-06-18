//! The TUI's visual language: a single cohesive palette plus the reusable
//! building blocks (panels, badges, the brand mark) every screen draws with.
//!
//! Colours are truecolor [`Color::Rgb`] so the look is consistent across
//! terminals that support it (most modern ones do); ratatui falls back to the
//! nearest ANSI colour elsewhere. Keeping every colour here — rather than
//! scattering `Color::Cyan` literals through `view.rs` — means the whole UI can
//! be retinted from one place.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Borders, Padding};

use crate::protocol::TorrentState;
use crate::search::Source;

// ── Core palette ────────────────────────────────────────────────────────────
// A calm slate background family with a teal accent and warm status hues,
// tuned to read well on a dark terminal.

/// Primary brand / focus accent (teal).
pub const ACCENT: Color = Color::Rgb(0x5e, 0xea, 0xd4);
/// Dimmer accent (scrollbar thumb, secondary chrome).
pub const ACCENT_DIM: Color = Color::Rgb(0x2f, 0x7d, 0x74);

/// Default foreground for primary text.
pub const TEXT: Color = Color::Rgb(0xc9, 0xd1, 0xd9);
/// Secondary / label text.
pub const MUTED: Color = Color::Rgb(0x8b, 0x94, 0x9e);
/// Tertiary / hint text and inactive borders.
pub const FAINT: Color = Color::Rgb(0x56, 0x5f, 0x6b);

/// Selection background (a subtle raised slate).
pub const SEL_BG: Color = Color::Rgb(0x21, 0x2b, 0x36);
/// Hover background (one notch below selection).
pub const HOVER_BG: Color = Color::Rgb(0x19, 0x20, 0x29);
/// Filled track for progress bars when no state colour applies.
pub const TRACK: Color = Color::Rgb(0x30, 0x37, 0x42);

// Status hues.
pub const GREEN: Color = Color::Rgb(0x3f, 0xb9, 0x50); // seeding / download done
pub const BLUE: Color = Color::Rgb(0x58, 0xa6, 0xff); // active download
pub const PINK: Color = Color::Rgb(0xdb, 0x61, 0xa2); // upload
pub const YELLOW: Color = Color::Rgb(0xd2, 0x99, 0x22); // warn / initializing
pub const RED: Color = Color::Rgb(0xf8, 0x51, 0x49); // error

// ── Reusable styles ─────────────────────────────────────────────────────────

/// The inverse "chip" used for the active tab / brand mark.
pub fn chip(bg: Color) -> Style {
    Style::new()
        .fg(Color::Rgb(0x0d, 0x11, 0x17))
        .bg(bg)
        .add_modifier(Modifier::BOLD)
}

/// Style for the highlighted row in a list (paired with an accent gutter mark).
pub fn selection() -> Style {
    Style::new().bg(SEL_BG).fg(TEXT).add_modifier(Modifier::BOLD)
}

/// A rounded panel. `focused` brightens the border to the accent so the user
/// always knows which pane has the keys.
pub fn panel(focused: bool) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { ACCENT } else { FAINT }))
        .padding(Padding::horizontal(1))
}

/// A rounded panel carrying a left-aligned title.
pub fn titled_panel(title: &str, focused: bool) -> Block<'static> {
    panel(focused).title(Span::styled(
        format!(" {title} "),
        Style::new()
            .fg(if focused { ACCENT } else { MUTED })
            .add_modifier(Modifier::BOLD),
    ))
}

/// The colour a torrent's lifecycle state is drawn in.
pub fn state_color(state: TorrentState) -> Color {
    match state {
        TorrentState::Downloading => BLUE,
        TorrentState::Seeding => GREEN,
        TorrentState::Paused => MUTED,
        TorrentState::Initializing => YELLOW,
        TorrentState::Error => RED,
    }
}

/// A filled status dot (`●`) coloured by lifecycle state.
pub fn state_dot(state: TorrentState) -> Span<'static> {
    Span::styled("●", Style::new().fg(state_color(state)))
}

/// The brand colour for each search source, used for the Explore avenue tabs.
pub fn source_color(s: Source) -> Color {
    match s {
        Source::Apibay => ACCENT,
        Source::Yts => GREEN,
        Source::X1337 => Color::Rgb(0xe3, 0x8c, 0x3a), // 1337x orange
    }
}
