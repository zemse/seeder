//! Rendering for the TUI. Every clickable region is recorded into
//! [`super::app::HotZones`] as it is laid out, so mouse hit-testing in `app`
//! stays in sync with what is on screen.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Table, Wrap};
use ratatui::Frame;

use crate::protocol::{TorrentState, TorrentSummary};
use crate::util::{human_bytes, human_eta, progress_bar, ratio};

use crate::nat::Reachability;

use super::app::{App, DetailTab, Filter, SortKey, View};

/// Render the whole UI for the current frame.
pub fn render(f: &mut Frame, app: &mut App) {
    // Reset hot zones each frame; they are rebuilt below.
    app.hot = Default::default();

    match app.view {
        View::Home => render_home(f, app),
        View::Detail => render_detail(f, app),
    }

    if app.popup.is_some() {
        render_add_popup(f, app);
    }
}

fn render_home(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // top bar
        Constraint::Length(1), // filter tabs
        Constraint::Min(0),    // sidebar + table
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    render_topbar(f, app, rows[0]);
    render_filter_tabs(f, app, rows[1]);

    let main = Layout::horizontal([Constraint::Length(18), Constraint::Min(0)]).split(rows[2]);
    render_sidebar(f, app, main[0]);
    render_table(f, app, main[1]);

    render_keybar(f, rows[3], HOME_KEYS);
}

fn render_topbar(f: &mut Frame, app: &App, area: Rect) {
    let g = &app.global;
    let dht = g
        .dht_nodes
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into());
    let line = Line::from(vec![
        Span::styled(
            " seeder ",
            Style::new().fg(Color::Black).bg(Color::Cyan).bold(),
        ),
        Span::raw("  "),
        Span::styled(
            format!("↓ {}/s", human_bytes(g.down_bps)),
            Style::new().fg(Color::Green),
        ),
        Span::raw("  "),
        Span::styled(
            format!("↑ {}/s", human_bytes(g.up_bps)),
            Style::new().fg(Color::Magenta),
        ),
        Span::raw(format!("   DHT: {dht}   torrents: {}", g.num_torrents)),
        Span::raw("   "),
        nat_span(app),
        Span::raw(format!(
            "   ↕ {} / {} ({})",
            human_bytes(g.all_time_downloaded),
            human_bytes(g.all_time_uploaded),
            ratio(g.all_time_downloaded, g.all_time_uploaded),
        )),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// A colored "NAT: <verdict>" span reflecting reachability.
fn nat_span(app: &App) -> Span<'static> {
    match &app.nat {
        None => Span::styled("NAT: …", Style::new().fg(Color::DarkGray)),
        Some(nat) => {
            let (text, color) = match nat.reachability {
                Reachability::Reachable => ("NAT: ✓ reachable", Color::Green),
                Reachability::Cgnat => ("NAT: ⚠ CGNAT", Color::Yellow),
                Reachability::Unknown => ("NAT: ? unknown", Color::Gray),
            };
            Span::styled(text, Style::new().fg(color))
        }
    }
}

fn render_filter_tabs(f: &mut Frame, app: &mut App, area: Rect) {
    let mut x = area.x;
    for filter in Filter::ALL {
        let label = format!(" {} ", filter.label());
        let w = label.chars().count() as u16;
        let rect = Rect {
            x,
            y: area.y,
            width: w.min(area.right().saturating_sub(x)),
            height: 1,
        };
        let style = if app.filter == filter {
            Style::new().fg(Color::Black).bg(Color::Cyan).bold()
        } else {
            Style::new().fg(Color::Gray)
        };
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        app.hot.filters.push((rect, filter));
        x = x.saturating_add(w + 1);
        if x >= area.right() {
            break;
        }
    }
}

fn render_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::new().borders(Borders::RIGHT).title("Filters");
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
        let style = if selected {
            Style::new().fg(Color::Cyan).bold()
        } else {
            Style::new().fg(Color::Gray)
        };
        let line = format!("{:<11}{:>3}", filter.label(), count);
        f.render_widget(Paragraph::new(Span::styled(line, style)), rect);
        app.hot.filters.push((rect, *filter));
    }
}

/// Mirror of `Filter::matches` for the sidebar counts (kept here to avoid
/// exposing the private method; small and stable).
fn filter_matches(filter: Filter, t: &TorrentSummary) -> bool {
    match filter {
        Filter::All => true,
        Filter::Downloading => t.state == TorrentState::Downloading,
        Filter::Seeding => t.state == TorrentState::Seeding,
        Filter::Completed => t.progress >= 1.0,
        Filter::Paused => t.state == TorrentState::Paused,
    }
}

const COLUMNS: [(&str, SortKey, u16); 5] = [
    ("Name", SortKey::Name, 0),
    ("Size", SortKey::Size, 10),
    ("Progress", SortKey::Progress, 22),
    ("Down", SortKey::Down, 11),
    ("Up", SortKey::Up, 11),
];

fn render_table(f: &mut Frame, app: &mut App, area: Rect) {
    let indices = app.filtered_indices();

    // Header with sort indicator; record per-cell rects for click-to-sort.
    let mut header_cells = Vec::new();
    let mut x = area.x;
    for (label, key, w) in COLUMNS {
        let width = if w == 0 {
            area.width.saturating_sub(10 + 22 + 11 + 11 + 4)
        } else {
            w
        };
        let arrow = if app.sort == key {
            if app.sort_desc {
                " ↓"
            } else {
                " ↑"
            }
        } else {
            ""
        };
        header_cells.push(Cell::from(format!("{label}{arrow}")).style(Style::new().bold()));
        let rect = Rect {
            x,
            y: area.y,
            width,
            height: 1,
        };
        app.hot.headers.push((rect, key));
        x = x.saturating_add(width + 1);
    }

    let rows: Vec<Row> = indices
        .iter()
        .map(|&i| {
            let t = &app.torrents[i];
            let color = state_color(t.state);
            let bar = format!(
                "{} {:>3.0}%",
                progress_bar(t.progress, 10),
                t.progress * 100.0
            );
            Row::new(vec![
                Cell::from(t.name.clone()),
                Cell::from(human_bytes(t.size_bytes)),
                Cell::from(bar).style(Style::new().fg(color)),
                Cell::from(if t.down_bps > 0 {
                    format!("{}/s", human_bytes(t.down_bps))
                } else {
                    format!("{:?}", t.state)
                }),
                Cell::from(if t.up_bps > 0 {
                    format!("{}/s", human_bytes(t.up_bps))
                } else {
                    human_eta(t.eta_secs)
                }),
            ])
        })
        .collect();

    let widths = [
        Constraint::Min(20),
        Constraint::Length(10),
        Constraint::Length(22),
        Constraint::Length(11),
        Constraint::Length(11),
    ];
    let table = Table::new(rows, widths)
        .header(Row::new(header_cells))
        .row_highlight_style(
            Style::new()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    f.render_stateful_widget(table, area, &mut app.table);

    // Body area for row hit-testing (first data row is one below the header).
    app.hot.table_area = Some(area);
    app.hot.table_rows_y0 = area.y + 1;
}

fn render_detail(f: &mut Frame, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Length(1), // title
        Constraint::Length(1), // tabs
        Constraint::Min(0),    // body
        Constraint::Length(1), // keybar
    ])
    .split(f.area());

    let title = app
        .detail
        .as_ref()
        .map(|d| format!(" {} ", d.summary.name))
        .unwrap_or_else(|| " (loading…) ".into());
    f.render_widget(
        Paragraph::new(Span::styled(
            title,
            Style::new().fg(Color::Black).bg(Color::Cyan).bold(),
        )),
        rows[0],
    );

    render_detail_tabs(f, app, rows[1]);

    match app.detail_tab {
        DetailTab::Overview => render_overview(f, app, rows[2]),
        DetailTab::Files => render_files(f, app, rows[2]),
        DetailTab::Peers => render_peers(f, app, rows[2]),
        DetailTab::Trackers => {
            render_placeholder(f, rows[2], "Trackers", "tracker list is not surfaced yet")
        }
    }

    render_keybar(f, rows[3], DETAIL_KEYS);
}

fn render_detail_tabs(f: &mut Frame, app: &mut App, area: Rect) {
    let mut x = area.x;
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
            Style::new().fg(Color::Black).bg(Color::Cyan).bold()
        } else {
            Style::new().fg(Color::Gray)
        };
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        app.hot.detail_tabs.push((rect, tab));
        x = x.saturating_add(w + 1);
    }
}

fn render_overview(f: &mut Frame, app: &App, area: Rect) {
    let Some(d) = &app.detail else {
        return;
    };
    let s = &d.summary;
    let parts = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).split(area);

    let gauge = Gauge::default()
        .gauge_style(Style::new().fg(state_color(s.state)))
        .ratio(s.progress.clamp(0.0, 1.0))
        .label(format!("{:.1}%", s.progress * 100.0))
        .block(Block::new().borders(Borders::BOTTOM));
    f.render_widget(gauge, parts[0]);

    let lines = vec![
        kv("state", format!("{:?}", s.state)),
        kv("info-hash", s.info_hash.clone()),
        kv("size", human_bytes(s.size_bytes)),
        kv("downloaded", human_bytes(s.downloaded_bytes)),
        kv("uploaded", human_bytes(s.uploaded_bytes)),
        kv(
            "down / up",
            format!("{}/s  {}/s", human_bytes(s.down_bps), human_bytes(s.up_bps)),
        ),
        kv(
            "peers",
            format!("{} connected / {} seen", s.peers.connected, s.peers.total),
        ),
        kv("eta", human_eta(s.eta_secs)),
        kv("magnet", d.magnet.clone()),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), parts[1]);
}

fn render_files(f: &mut Frame, app: &App, area: Rect) {
    let Some(d) = &app.detail else {
        return;
    };
    if d.files.is_empty() {
        render_placeholder(f, area, "Files", "no file metadata yet");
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
            Row::new(vec![
                Cell::from(format!("{:>3}", file.index)),
                Cell::from(format!("{} {:>3.0}%", progress_bar(frac, 8), frac * 100.0)),
                Cell::from(human_bytes(file.size_bytes)),
                Cell::from(file.path.clone()),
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
    .header(Row::new(["#", "Progress", "Size", "Path"]).style(Style::new().bold()));
    f.render_widget(table, area);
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
    let block = Block::new().borders(Borders::ALL).title(title.to_string());
    f.render_widget(
        Paragraph::new(body.to_string())
            .block(block)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn render_add_popup(f: &mut Frame, app: &App) {
    let area = centered_rect(70, 3, f.area());
    f.render_widget(Clear, area);
    let buf = app.popup.as_deref().unwrap_or("");
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Add magnet / URL / .torrent  (Enter to add, Esc to cancel) ")
        .border_style(Style::new().fg(Color::Cyan));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(format!("{buf}▏")), inner);
}

fn render_keybar(f: &mut Frame, area: Rect, keys: &str) {
    f.render_widget(
        Paragraph::new(Span::styled(keys, Style::new().fg(Color::DarkGray))),
        area,
    );
}

const HOME_KEYS: &str =
    " a add  p pause/resume  r remove  R +data  M magnet  s sort  Tab filter  Enter details  q quit ";
const DETAIL_KEYS: &str = " Tab switch tab  p pause/resume  M magnet  Esc back  q quit ";

fn kv(key: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:>12}  "), Style::new().fg(Color::Gray)),
        Span::raw(value),
    ])
}

fn state_color(state: TorrentState) -> Color {
    match state {
        TorrentState::Downloading => Color::Blue,
        TorrentState::Seeding => Color::Green,
        TorrentState::Paused => Color::Gray,
        TorrentState::Initializing => Color::Yellow,
        TorrentState::Error => Color::Red,
    }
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
