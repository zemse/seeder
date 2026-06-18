//! Rendering for the TUI. Every clickable region is recorded into
//! [`super::app::HotZones`] as it is laid out, so mouse hit-testing in `app`
//! stays in sync with what is on screen.
//!
//! The visual language (palette, panels, badges) lives in [`super::theme`];
//! this module only composes it into screens.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Table, Wrap};
use ratatui::Frame;

use crate::nat::Reachability;
use crate::protocol::{TorrentState, TorrentSummary};
use crate::util::{human_bytes, human_eta, progress_bar_fine, ratio, sparkline};

use super::app::{App, DetailTab, ExploreFocus, Filter, SortKey, View, AVENUES};
use super::theme;

/// Render the whole UI for the current frame.
pub fn render(f: &mut Frame, app: &mut App) {
    // Reset hot zones each frame; they are rebuilt below.
    app.hot = Default::default();

    match app.view {
        View::Home => render_home(f, app),
        View::Detail => render_detail(f, app),
        View::Explore => render_explore(f, app),
        View::HitDetail => render_hit_detail(f, app),
    }

    if app.popup.is_some() {
        render_add_popup(f, app);
    }
}

// ── Shared chrome ───────────────────────────────────────────────────────────

/// The top status strip: brand mark, global transfer rates, swarm health.
fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let g = &app.global;
    let dht = g
        .dht_nodes
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into());
    let line = Line::from(vec![
        Span::styled(
            " ● seeder ",
            Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("↓ {}/s", human_bytes(g.down_bps)),
            Style::new().fg(theme::BLUE),
        ),
        Span::raw("  "),
        Span::styled(
            format!("↑ {}/s", human_bytes(g.up_bps)),
            Style::new().fg(theme::PINK),
        ),
        Span::styled(
            format!("    DHT {dht}   torrents {}   ", g.num_torrents),
            Style::new().fg(theme::MUTED),
        ),
        nat_span(app),
        Span::styled(
            format!(
                "    ↕ {} / {} · {}",
                human_bytes(g.all_time_downloaded),
                human_bytes(g.all_time_uploaded),
                ratio(g.all_time_downloaded, g.all_time_uploaded),
            ),
            Style::new().fg(theme::FAINT),
        ),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// The top-level navigation tabs (Library / Explore).
fn render_nav(f: &mut Frame, app: &mut App, area: Rect) {
    let active_label = app.view.nav_label();
    let mut x = area.x + 1;
    for section in View::SECTIONS {
        let label = format!(" {} ", section.nav_label());
        let w = label.chars().count() as u16;
        if x + w > area.right() {
            break;
        }
        let active = section.nav_label() == active_label;
        let style = if active {
            theme::chip(theme::ACCENT)
        } else {
            Style::new().fg(theme::MUTED)
        };
        let rect = Rect {
            x,
            y: area.y,
            width: w,
            height: 1,
        };
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        app.hot.nav.push((rect, section));
        x += w + 2;
    }
}

/// A colored reachability verdict for the header.
fn nat_span(app: &App) -> Span<'static> {
    match &app.nat {
        None => Span::styled("NAT …", Style::new().fg(theme::FAINT)),
        Some(nat) => {
            let (text, color) = match nat.reachability {
                Reachability::Reachable => ("NAT ✓", theme::GREEN),
                Reachability::Cgnat => ("NAT ⚠ CGNAT", theme::YELLOW),
                Reachability::Unknown => ("NAT ?", theme::MUTED),
            };
            Span::styled(text, Style::new().fg(color))
        }
    }
}

fn render_keybar(f: &mut Frame, area: Rect, keys: &[(&str, &str)]) {
    let mut spans = Vec::new();
    for (i, (k, label)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("   ", Style::new().fg(theme::FAINT)));
        }
        spans.push(Span::styled(
            format!(" {k} "),
            Style::new()
                .fg(theme::TEXT)
                .bg(theme::SEL_BG)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}"),
            Style::new().fg(theme::MUTED),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

// ── Library (Home) ──────────────────────────────────────────────────────────

fn render_home(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // header
        Constraint::Length(1), // nav
        Constraint::Length(1), // spacer
        Constraint::Min(0),    // sidebar + table
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    render_header(f, app, rows[0]);
    render_nav(f, app, rows[1]);

    let main = Layout::horizontal([Constraint::Length(20), Constraint::Min(0)]).split(rows[3]);
    render_sidebar(f, app, main[0]);
    render_table(f, app, main[1]);

    render_keybar(f, rows[4], HOME_KEYS);
}

fn render_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    let block = theme::titled_panel("Filters", false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    for (i, filter) in Filter::ALL.iter().enumerate() {
        let count = app
            .torrents
            .iter()
            .filter(|t| filter_matches(*filter, t))
            .count();
        let y = inner.y + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let rect = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: 1,
        };
        let selected = app.filter == *filter;
        let (mark, style) = if selected {
            (
                "▌",
                Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
            )
        } else {
            (" ", Style::new().fg(theme::MUTED))
        };
        let line = Line::from(vec![
            Span::styled(mark, Style::new().fg(theme::ACCENT)),
            Span::styled(format!(" {:<10}", filter.label()), style),
            Span::styled(format!("{count:>3}"), Style::new().fg(theme::FAINT)),
        ]);
        f.render_widget(Paragraph::new(line), rect);
        app.hot.filters.push((rect, *filter));
    }
}

/// Mirror of `Filter::matches` for the sidebar counts.
fn filter_matches(filter: Filter, t: &TorrentSummary) -> bool {
    match filter {
        Filter::All => true,
        Filter::Downloading => t.state == TorrentState::Downloading,
        Filter::Seeding => t.state == TorrentState::Seeding,
        Filter::Completed => t.progress >= 1.0,
        Filter::Paused => t.state == TorrentState::Paused,
    }
}

// (label, sort key, fixed width). Width 0 means "flex" (the Name column).
const COLUMNS: [(&str, SortKey, u16); 6] = [
    ("Name", SortKey::Name, 0),
    ("Size", SortKey::Size, 9),
    ("Progress", SortKey::Progress, 16),
    ("↓ Down", SortKey::Down, 11),
    ("↑ Up", SortKey::Up, 22),
    ("Ratio", SortKey::Ratio, 7),
];

/// Sum of the fixed column widths plus inter-column spacing, used to size the
/// flexible Name column. Keep in sync with `COLUMNS` and the `widths` below.
fn fixed_cols_width() -> u16 {
    let fixed: u16 = COLUMNS.iter().map(|(_, _, w)| *w).sum();
    fixed + (COLUMNS.len() as u16 - 1)
}

fn render_table(f: &mut Frame, app: &mut App, area: Rect) {
    let block = theme::titled_panel("Downloads", false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let indices = app.filtered_indices();

    if indices.is_empty() {
        let hint = if app.torrents.is_empty() {
            "No torrents yet — press  a  to add a magnet, or  Tab  to Explore."
        } else {
            "Nothing matches this filter."
        };
        render_center_hint(f, inner, hint);
        return;
    }

    // Header with sort indicator; record per-cell rects for click-to-sort.
    let mut header_cells = Vec::new();
    let mut x = inner.x;
    for (label, key, w) in COLUMNS {
        let width = if w == 0 {
            inner.width.saturating_sub(fixed_cols_width())
        } else {
            w
        };
        let active = app.sort == key;
        let arrow = if active {
            if app.sort_desc {
                " ↓"
            } else {
                " ↑"
            }
        } else {
            ""
        };
        let style = if active {
            Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme::MUTED).add_modifier(Modifier::BOLD)
        };
        header_cells.push(Cell::from(format!("{label}{arrow}")).style(style));
        let rect = Rect {
            x,
            y: inner.y,
            width,
            height: 1,
        };
        app.hot.headers.push((rect, key));
        x = x.saturating_add(width + 1);
    }

    let rows: Vec<Row> = indices
        .iter()
        .enumerate()
        .map(|(display_idx, &i)| {
            let t = &app.torrents[i];
            let color = theme::state_color(t.state);
            let bar = Line::from(vec![
                Span::styled(progress_bar_fine(t.progress, 8), Style::new().fg(color)),
                Span::styled(
                    format!(" {:>3.0}%", t.progress * 100.0),
                    Style::new().fg(theme::MUTED),
                ),
            ]);

            // Down: rate while downloading, otherwise a state pill so the row
            // never reads blank.
            let down_cell = if t.down_bps > 0 {
                Cell::from(format!("↓ {}/s", human_bytes(t.down_bps)))
                    .style(Style::new().fg(theme::BLUE))
            } else {
                Cell::from(Line::from(vec![
                    theme::state_dot(t.state),
                    Span::styled(format!(" {:?}", t.state), Style::new().fg(color)),
                ]))
            };

            // Up: live upload rate + recent-activity sparkline.
            let up_cell = Cell::from(Line::from(vec![
                Span::styled(
                    format!("↑ {}/s ", human_bytes(t.up_bps)),
                    if t.up_bps > 0 {
                        Style::new().fg(theme::PINK)
                    } else {
                        Style::new().fg(theme::FAINT)
                    },
                ),
                Span::styled(
                    sparkline(&app.up_samples(t.id)),
                    Style::new().fg(if t.up_bps > 0 {
                        theme::PINK
                    } else {
                        theme::FAINT
                    }),
                ),
            ]));

            let row = Row::new(vec![
                Cell::from(t.name.clone()).style(Style::new().fg(theme::TEXT)),
                Cell::from(human_bytes(t.size_bytes)).style(Style::new().fg(theme::MUTED)),
                Cell::from(bar),
                down_cell,
                up_cell,
                Cell::from(ratio(t.downloaded_bytes, t.uploaded_bytes))
                    .style(Style::new().fg(theme::MUTED)),
            ]);
            if app.hovered == Some(display_idx) {
                row.style(Style::new().bg(theme::HOVER_BG))
            } else {
                row
            }
        })
        .collect();

    let widths = [
        Constraint::Min(20),
        Constraint::Length(9),
        Constraint::Length(16),
        Constraint::Length(11),
        Constraint::Length(22),
        Constraint::Length(7),
    ];
    let table = Table::new(rows, widths)
        .header(Row::new(header_cells).bottom_margin(1))
        .row_highlight_style(theme::selection())
        .highlight_symbol(Span::styled("▌ ", Style::new().fg(theme::ACCENT)));

    // Reserve the header (+ its bottom margin) so the body starts two rows down.
    let body = Rect {
        y: inner.y,
        height: inner.height,
        ..inner
    };
    f.render_stateful_widget(table, body, &mut app.table);

    app.hot.table_area = Some(inner);
    app.hot.table_rows_y0 = inner.y + 2; // header row + 1-row bottom margin
}

// ── Explore ─────────────────────────────────────────────────────────────────

fn render_explore(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // header
        Constraint::Length(1), // nav
        Constraint::Length(1), // avenue tabs
        Constraint::Length(1), // search / status line
        Constraint::Min(0),    // rail + results
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    render_header(f, app, rows[0]);
    render_nav(f, app, rows[1]);
    render_explore_avenues(f, app, rows[2]);
    render_explore_statusline(f, app, rows[3]);

    let main = Layout::horizontal([Constraint::Length(22), Constraint::Min(0)]).split(rows[4]);
    render_feed_rail(f, app, main[0]);
    render_results(f, app, main[1]);

    let keys = match app.explore.focus {
        ExploreFocus::Search => EXPLORE_SEARCH_KEYS,
        ExploreFocus::Rail => EXPLORE_RAIL_KEYS,
        ExploreFocus::Results => EXPLORE_RESULTS_KEYS,
    };
    render_keybar(f, rows[5], keys);
}

fn render_explore_avenues(f: &mut Frame, app: &mut App, area: Rect) {
    let mut x = area.x + 1;
    for (idx, source) in AVENUES.iter().enumerate() {
        let active = app.explore.avenue == idx;
        let label = format!(" {} ", source.label());
        let w = label.chars().count() as u16;
        if x + w > area.right() {
            break;
        }
        let style = if active {
            theme::chip(theme::source_color(*source))
        } else {
            Style::new().fg(theme::MUTED)
        };
        let rect = Rect {
            x,
            y: area.y,
            width: w,
            height: 1,
        };
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        app.hot.explore_avenues.push((rect, idx));
        x += w + 2;
    }
}

/// The search box (when focused) or the current browse context + result count.
fn render_explore_statusline(f: &mut Frame, app: &App, area: Rect) {
    let line = if app.explore.focus == ExploreFocus::Search {
        Line::from(vec![
            Span::styled(
                format!("  search {}: ", app.explore.source().label()),
                Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(app.explore.query.clone(), Style::new().fg(theme::TEXT)),
            Span::styled("▏", Style::new().fg(theme::ACCENT)),
        ])
    } else {
        let context = match &app.explore.searching {
            Some(q) => format!("“{q}”"),
            None => app
                .explore
                .feeds()
                .get(app.explore.feed)
                .map(|fd| fd.label.to_string())
                .unwrap_or_default(),
        };
        let status_color = if app.explore.busy {
            theme::YELLOW
        } else {
            theme::FAINT
        };
        Line::from(vec![
            Span::styled(
                format!("  {context}"),
                Style::new().fg(theme::MUTED).add_modifier(Modifier::BOLD),
            ),
            Span::styled("   ·   ", Style::new().fg(theme::FAINT)),
            Span::styled(app.explore.status.clone(), Style::new().fg(status_color)),
        ])
    };
    f.render_widget(Paragraph::new(line), area);
}

fn render_feed_rail(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.explore.focus == ExploreFocus::Rail;
    let block = theme::titled_panel("Browse", focused);
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Record the rail viewport so input routing (which pane the wheel hits) and
    // cursor-visibility clamping stay in sync with what's drawn.
    app.hot.explore_rail_area = Some(inner);
    app.explore.rail_rows = inner.height as usize;

    let feeds = app.explore.feeds();
    let rows = inner.height as usize;
    if rows == 0 || feeds.is_empty() {
        return;
    }
    // Leave a column for the scrollbar when the tree overflows the pane.
    let overflow = feeds.len() > rows;
    let text_w = inner.width.saturating_sub(overflow as u16);
    let offset = app
        .explore
        .rail_offset
        .min(feeds.len().saturating_sub(rows));

    for (row, (i, feed)) in feeds.iter().enumerate().skip(offset).take(rows).enumerate() {
        let rect = Rect {
            x: inner.x,
            y: inner.y + row as u16,
            width: text_w,
            height: 1,
        };
        let loaded = i == app.explore.feed && app.explore.searching.is_none();
        let is_cursor = focused && i == app.explore.rail;
        let style = if is_cursor {
            theme::selection()
        } else if loaded {
            Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)
        } else if feed.section {
            Style::new().fg(theme::TEXT).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme::MUTED)
        };
        // Indent subcategories; mark the loaded feed.
        let mark = if loaded { "▸" } else { " " };
        let pad = if feed.indent > 0 { "  " } else { "" };
        f.render_widget(
            Paragraph::new(Span::styled(format!("{mark}{pad} {}", feed.label), style)),
            rect,
        );
        app.hot.explore_feeds.push((rect, i));
    }

    if overflow {
        draw_scrollbar(f, inner, offset, feeds.len(), rows);
    }
}

fn render_results(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.explore.focus == ExploreFocus::Results;
    let title = format!("{} results", app.explore.source().label());
    let block = theme::titled_panel(&title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);

    // The header (+ its 1-row margin) sits above the scrollable rows.
    let body_h = inner.height.saturating_sub(2) as usize;
    app.explore.results_rows = body_h;
    app.hot.table_area = Some(inner);
    app.hot.table_rows_y0 = inner.y + 2;

    if app.explore.hits.is_empty() {
        let msg = if app.explore.busy {
            "loading…".to_string()
        } else if app.explore.status.is_empty() {
            "Press  /  to search, or pick a feed on the left.".to_string()
        } else {
            app.explore.status.clone()
        };
        render_center_hint(f, inner, &msg);
        return;
    }

    let total = app.explore.hits.len();
    let overflow = total > body_h;
    // Reserve a scrollbar column on the right when the list overflows.
    let table_w = inner.width.saturating_sub(overflow as u16);
    let table_area = Rect {
        width: table_w,
        ..inner
    };

    let sel = app.explore.sel;
    let rows: Vec<Row> = app
        .explore
        .hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let gutter = if i == sel { "▌" } else { " " };
            let row = Row::new(vec![
                Cell::from(gutter).style(Style::new().fg(theme::ACCENT)),
                Cell::from(h.name.clone()).style(Style::new().fg(theme::TEXT)),
                Cell::from(h.info.clone().unwrap_or_default())
                    .style(Style::new().fg(theme::FAINT)),
                Cell::from(format!("↑ {}", h.seeders)).style(Style::new().fg(theme::GREEN)),
                Cell::from(format!("↓ {}", h.leechers)).style(Style::new().fg(theme::MUTED)),
                Cell::from(h.size.clone()).style(Style::new().fg(theme::MUTED)),
            ]);
            // Highlight the cursor row (when it's within the scrolled view).
            if i == sel {
                row.style(theme::selection())
            } else {
                row
            }
        })
        .collect();

    let widths = [
        Constraint::Length(1),
        Constraint::Min(20),
        Constraint::Length(14),
        Constraint::Length(9),
        Constraint::Length(8),
        Constraint::Length(11),
    ];
    let table = Table::new(rows, widths).header(
        Row::new(["", "Name", "", "Seeds", "Leech", "Size"])
            .style(Style::new().fg(theme::MUTED).add_modifier(Modifier::BOLD))
            .bottom_margin(1),
    );

    // Drive the viewport from our own scroll offset (selection is decoupled, so
    // the wheel scrolls without moving the cursor). `select(None)` stops ratatui
    // from auto-scrolling the offset back to the selected row.
    let mut state = ratatui::widgets::TableState::default()
        .with_offset(app.explore.results_offset.min(total.saturating_sub(1)));
    f.render_stateful_widget(table, table_area, &mut state);

    if overflow {
        // The scrollbar tracks the body rows only (below the header + margin).
        let track = Rect {
            x: inner.x,
            y: inner.y + 2,
            width: inner.width,
            height: body_h as u16,
        };
        draw_scrollbar(f, track, app.explore.results_offset, total, body_h);
    }
}

/// A 1-column scrollbar painted with cell backgrounds on the right edge of
/// `area` (a glyph bar shows as separate ticks on terminals that pad rows). The
/// thumb's size/position reflect `offset`/`total`/`visible`.
fn draw_scrollbar(f: &mut Frame, area: Rect, offset: usize, total: usize, visible: usize) {
    let track_h = area.height as usize;
    if track_h == 0 || area.width == 0 || total <= visible {
        return;
    }
    let thumb_h = ((track_h * visible) / total).max(1).min(track_h);
    let max_off = total - visible;
    let span = track_h - thumb_h;
    // Round-to-nearest mapping of offset → thumb top; `checked_div` guards the
    // (here unreachable) max_off == 0 case.
    let top = (offset.min(max_off) * span + max_off / 2)
        .checked_div(max_off)
        .unwrap_or(0);
    let x = area.right().saturating_sub(1);
    for i in 0..track_h {
        let in_thumb = i >= top && i < top + thumb_h;
        let style = if in_thumb {
            Style::new().bg(theme::ACCENT_DIM)
        } else {
            Style::new().bg(theme::TRACK)
        };
        f.render_widget(
            Paragraph::new(Span::styled(" ", style)),
            Rect {
                x,
                y: area.y + i as u16,
                width: 1,
                height: 1,
            },
        );
    }
}

// ── Hit detail (an Explore search result) ───────────────────────────────────

fn render_hit_detail(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // header
        Constraint::Length(1), // nav
        Constraint::Length(1), // title
        Constraint::Min(0),    // details
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    render_header(f, app, rows[0]);
    render_nav(f, app, rows[1]);

    let Some(hit) = app.explore.hits.get(app.explore.sel).cloned() else {
        render_center_hint(f, rows[3], "no result selected");
        render_keybar(f, rows[4], HIT_KEYS);
        return;
    };

    // Title: source badge + name.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                format!(" {} ", hit.source.label()),
                theme::chip(theme::source_color(hit.source)),
            ),
            Span::raw("  "),
            Span::styled(
                hit.name.clone(),
                Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
            ),
        ])),
        rows[2],
    );

    let block = theme::titled_panel("Details", false);
    let inner = block.inner(rows[3]);
    f.render_widget(block, rows[3]);

    let body = Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).split(inner);

    let magnet = match &hit.magnet {
        crate::search::Magnet::Ready(m) => m.clone(),
        crate::search::Magnet::X1337 { .. } => "(resolved from 1337x on download)".to_string(),
    };
    let info = vec![
        kv("source", hit.source.label().to_string()),
        kv("name", hit.name.clone()),
        kv("category", hit.info.clone().unwrap_or_else(|| "—".into())),
        kv("size", hit.size.clone()),
        kv("seeders", hit.seeders.to_string()),
        kv("leechers", hit.leechers.to_string()),
        kv("magnet", magnet),
    ];
    f.render_widget(Paragraph::new(info).wrap(Wrap { trim: true }), body[0]);

    // Download button → flips to "Added to library" once added.
    let added = app.explore.added.contains(&app.explore.sel);
    let (label, style) = if added {
        (" ✓ Added to library ", theme::chip(theme::GREEN))
    } else {
        (" ⤓  Download ", theme::chip(theme::ACCENT))
    };
    let bw = (label.chars().count() as u16).min(body[1].width);
    let brect = Rect {
        x: body[1].x,
        y: body[1].y + 1,
        width: bw,
        height: 1,
    };
    f.render_widget(Paragraph::new(Span::styled(label, style)), brect);
    app.hot.hit_download_button = Some(brect);

    render_keybar(f, rows[4], if added { HIT_ADDED_KEYS } else { HIT_KEYS });
}

// ── Detail ──────────────────────────────────────────────────────────────────

fn render_detail(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // header
        Constraint::Length(1), // nav
        Constraint::Length(1), // title
        Constraint::Length(1), // tabs
        Constraint::Min(0),    // body
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    render_header(f, app, rows[0]);
    render_nav(f, app, rows[1]);

    let title = app
        .detail
        .as_ref()
        .map(|d| d.summary.name.clone())
        .unwrap_or_else(|| "(loading…)".into());
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  ", Style::new()),
            Span::styled(title, Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        ])),
        rows[2],
    );

    render_detail_tabs(f, app, rows[3]);

    match app.detail_tab {
        DetailTab::Overview => render_overview(f, app, rows[4]),
        DetailTab::Files => render_files(f, app, rows[4]),
        DetailTab::Peers => render_peers(f, app, rows[4]),
        DetailTab::Trackers => {
            render_placeholder(f, rows[4], "Trackers", "tracker list is not surfaced yet")
        }
    }

    render_keybar(f, rows[5], DETAIL_KEYS);
}

fn render_detail_tabs(f: &mut Frame, app: &mut App, area: Rect) {
    let mut x = area.x + 1;
    for tab in DetailTab::ALL {
        let label = format!(" {} ", tab.label());
        let w = label.chars().count() as u16;
        let rect = Rect {
            x,
            y: area.y,
            width: w,
            height: 1,
        };
        let style = if app.detail_tab == tab {
            theme::chip(theme::ACCENT)
        } else {
            Style::new().fg(theme::MUTED)
        };
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        app.hot.detail_tabs.push((rect, tab));
        x = x.saturating_add(w + 2);
    }
}

fn render_overview(f: &mut Frame, app: &App, area: Rect) {
    let Some(d) = &app.detail else {
        return;
    };
    let s = &d.summary;
    let block = theme::panel(false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let parts = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).split(inner);

    let gauge = Gauge::default()
        .gauge_style(Style::new().fg(theme::state_color(s.state)).bg(theme::TRACK))
        .ratio(s.progress.clamp(0.0, 1.0))
        .label(format!("{:.1}%", s.progress * 100.0))
        .block(Block::new().borders(Borders::BOTTOM).border_style(Style::new().fg(theme::FAINT)));
    f.render_widget(gauge, parts[0]);

    let lines = vec![
        kv("state", format!("{:?}", s.state)),
        kv("info-hash", s.info_hash.clone()),
        kv("size", human_bytes(s.size_bytes)),
        kv("downloaded", human_bytes(s.downloaded_bytes)),
        kv("uploaded", human_bytes(s.uploaded_bytes)),
        kv("share ratio", ratio(s.downloaded_bytes, s.uploaded_bytes)),
        kv(
            "down / up",
            format!(
                "↓ {}/s   ↑ {}/s",
                human_bytes(s.down_bps),
                human_bytes(s.up_bps)
            ),
        ),
        kv(
            "peers",
            format!("{} connected / {} seen", s.peers.connected, s.peers.total),
        ),
        kv("eta", human_eta(s.eta_secs)),
        kv("magnet", d.magnet.clone()),
    ];
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }),
        parts[1],
    );
}

fn render_files(f: &mut Frame, app: &App, area: Rect) {
    let Some(d) = &app.detail else {
        return;
    };
    let block = theme::titled_panel("Files", false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if d.files.is_empty() {
        render_center_hint(f, inner, "no file metadata yet");
        return;
    }
    let rows: Vec<Row> = d
        .files
        .iter()
        .map(|file| {
            let frac = if file.size_bytes > 0 {
                file.downloaded_bytes as f64 / file.size_bytes as f64
            } else {
                0.0
            };
            let bar = Line::from(vec![
                Span::styled(progress_bar_fine(frac, 8), Style::new().fg(theme::GREEN)),
                Span::styled(format!(" {:>3.0}%", frac * 100.0), Style::new().fg(theme::MUTED)),
            ]);
            Row::new(vec![
                Cell::from(format!("{:>3}", file.index)).style(Style::new().fg(theme::FAINT)),
                Cell::from(bar),
                Cell::from(human_bytes(file.size_bytes)).style(Style::new().fg(theme::MUTED)),
                Cell::from(file.path.clone()).style(Style::new().fg(theme::TEXT)),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(4),
            Constraint::Length(14),
            Constraint::Length(10),
            Constraint::Min(10),
        ],
    )
    .header(
        Row::new(["#", "Progress", "Size", "Path"])
            .style(Style::new().fg(theme::MUTED).add_modifier(Modifier::BOLD)),
    )
    .row_highlight_style(theme::selection())
    .highlight_symbol(Span::styled("▌ ", Style::new().fg(theme::ACCENT)));

    let sel = app.detail_file.min(d.files.len().saturating_sub(1));
    let mut state = ratatui::widgets::TableState::default();
    state.select(Some(sel));
    f.render_stateful_widget(table, inner, &mut state);
}

fn render_peers(f: &mut Frame, app: &App, area: Rect) {
    let count = app
        .detail
        .as_ref()
        .map(|d| d.summary.peers)
        .unwrap_or_default();
    let body = format!(
        "{} peers connected, {} seen.\n\nPer-peer detail (IP, client, flags, rates) is not \
         surfaced by the engine yet.",
        count.connected, count.total
    );
    render_placeholder(f, area, "Peers", &body);
}

fn render_placeholder(f: &mut Frame, area: Rect, title: &str, body: &str) {
    let block = theme::titled_panel(title, false);
    f.render_widget(
        Paragraph::new(body.to_string())
            .style(Style::new().fg(theme::MUTED))
            .block(block)
            .wrap(Wrap { trim: true }),
        area,
    );
}

/// Center a single dim hint line inside `area`.
fn render_center_hint(f: &mut Frame, area: Rect, msg: &str) {
    if area.height == 0 {
        return;
    }
    let y = area.y + area.height / 2;
    let rect = Rect {
        x: area.x,
        y,
        width: area.width,
        height: 1,
    };
    f.render_widget(
        Paragraph::new(Span::styled(msg.to_string(), Style::new().fg(theme::MUTED)))
            .alignment(Alignment::Center),
        rect,
    );
}

fn render_add_popup(f: &mut Frame, app: &App) {
    let area = centered_rect(72, 3, f.area());
    f.render_widget(Clear, area);
    let buf = app.popup.as_deref().unwrap_or("");
    let block = theme::titled_panel("Add magnet · URL · .torrent", true);
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(buf.to_string(), Style::new().fg(theme::TEXT)),
            Span::styled("▏", Style::new().fg(theme::ACCENT)),
        ])),
        inner,
    );
}

// (key, description) pairs for the footer keybars.
const HOME_KEYS: &[(&str, &str)] = &[
    ("a", "add"),
    ("Tab", "explore"),
    ("Enter", "details"),
    ("p", "pause"),
    ("r", "remove"),
    ("o", "open"),
    ("s", "sort"),
    ("q", "quit"),
];
const EXPLORE_RESULTS_KEYS: &[(&str, &str)] = &[
    ("Enter", "open"),
    ("/", "search"),
    ("h", "feeds"),
    ("[ ]", "avenue"),
    ("Tab", "library"),
    ("Esc", "back"),
];
const EXPLORE_RAIL_KEYS: &[(&str, &str)] = &[
    ("j/k", "feed"),
    ("Enter", "load"),
    ("l", "results"),
    ("/", "search"),
    ("[ ]", "avenue"),
];
const EXPLORE_SEARCH_KEYS: &[(&str, &str)] =
    &[("type", "query"), ("Enter", "search"), ("Esc", "cancel")];
const HIT_KEYS: &[(&str, &str)] = &[
    ("Enter", "download"),
    ("d", "download"),
    ("Esc", "back"),
    ("q", "quit"),
];
const HIT_ADDED_KEYS: &[(&str, &str)] = &[
    ("Esc", "back to results"),
    ("Tab", "library"),
    ("q", "quit"),
];
const DETAIL_KEYS: &[(&str, &str)] = &[
    ("Tab", "tab"),
    ("j/k", "file"),
    ("p", "pause"),
    ("o", "open"),
    ("f", "reveal"),
    ("Esc", "back"),
];

fn kv(key: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:>12}  "), Style::new().fg(theme::FAINT)),
        Span::styled(value, Style::new().fg(theme::TEXT)),
    ])
}

/// A centered rect `width` columns wide and `height` rows tall.
fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{PeerCount, TorrentState, TorrentSummary};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn seeding_torrent() -> TorrentSummary {
        let mib = 1024 * 1024;
        TorrentSummary {
            id: 0,
            info_hash: "abc".into(),
            name: "demo.iso".into(),
            size_bytes: mib,
            progress: 1.0,
            state: TorrentState::Seeding,
            down_bps: 0,
            up_bps: 90_000, // ~87.9 KiB/s
            seeds: PeerCount::default(),
            peers: PeerCount::default(),
            eta_secs: None,
            downloaded_bytes: mib,
            fetched_bytes: mib,
            uploaded_bytes: 2 * mib, // share ratio = 2.00
            error: None,
            data_path: String::new(),
        }
    }

    /// Render one frame at a given size and flatten the cell buffer to a string.
    fn render_text(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(f, app)).unwrap();
        let buf = term.backend().buffer();
        let area = *buf.area();
        let mut s = String::new();
        for y in 0..area.height {
            for x in 0..area.width {
                s.push_str(buf[(x, y)].symbol());
            }
        }
        s
    }

    #[test]
    fn seeding_row_shows_live_upload_ratio_and_sparkline() {
        let mut app = App::new();
        // Two polls so the upload-history ring has samples for the sparkline.
        app.set_torrents(vec![seeding_torrent()]);
        app.set_torrents(vec![seeding_torrent()]);
        let text = render_text(&mut app, 150, 14);

        assert!(text.contains("↑ Up"), "up-speed column header missing");
        assert!(text.contains("Ratio"), "ratio column header missing");
        assert!(text.contains("87.9 KiB/s"), "live upload rate missing");
        assert!(text.contains("2.00"), "share ratio (2.00) missing");
        let sparks = "▁▂▃▄▅▆▇█";
        assert!(
            text.chars().any(|c| sparks.contains(c)),
            "upload sparkline missing"
        );
    }

    #[test]
    fn explore_renders_avenue_tabs_and_feeds() {
        let mut app = App::new();
        app.enter_explore(false);
        let text = render_text(&mut app, 120, 18);
        // Avenue tabs.
        assert!(text.contains("TPB"), "TPB avenue tab missing");
        assert!(text.contains("YTS"), "YTS avenue tab missing");
        assert!(text.contains("1337x"), "1337x avenue tab missing");
        // Default (TPB) feed rail labels.
        assert!(text.contains("Recent"), "TPB feed 'Recent' missing");
        assert!(text.contains("Movies"), "TPB feed 'Movies' missing");
        // Nav shows both sections.
        assert!(text.contains("Library") && text.contains("Explore"));
    }
}
