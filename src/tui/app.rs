//! TUI application state, input handling, and the action vocabulary.
//!
//! The state here is pure and synchronous: input handlers mutate view state
//! directly (navigation) and return an [`Action`] for anything that needs to
//! touch the daemon. The event loop in [`super`] performs those actions over
//! the [`crate::client::DaemonClient`] and feeds fresh data back in. Keeping IO
//! out of `App` makes the reducer testable.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use ratatui::widgets::TableState;

use crate::nat::NatStatus;
use crate::protocol::{GlobalStats, TorrentInfo, TorrentState, TorrentSummary};

/// Which top-level screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Detail,
    Search,
}

/// Where keystrokes go within the Search view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchFocus {
    /// Editing the query line.
    #[default]
    Input,
    /// Navigating the results list.
    Results,
}

/// State for the multi-source search view.
#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub focus: SearchFocus,
    pub hits: Vec<crate::search::Hit>,
    pub table: TableState,
    /// A one-line summary (`"searching…"`, `"24 results  (TPB: 24, YTS: blocked)"`).
    pub status: String,
    /// True while a search is in flight.
    pub busy: bool,
}

/// Status filter (tabs + sidebar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Downloading,
    Seeding,
    Completed,
    Paused,
}

impl Filter {
    pub const ALL: [Filter; 5] = [
        Filter::All,
        Filter::Downloading,
        Filter::Seeding,
        Filter::Completed,
        Filter::Paused,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Downloading => "Downloading",
            Filter::Seeding => "Seeding",
            Filter::Completed => "Completed",
            Filter::Paused => "Paused",
        }
    }

    fn matches(self, t: &TorrentSummary) -> bool {
        match self {
            Filter::All => true,
            Filter::Downloading => t.state == TorrentState::Downloading,
            Filter::Seeding => t.state == TorrentState::Seeding,
            Filter::Completed => t.progress >= 1.0,
            Filter::Paused => t.state == TorrentState::Paused,
        }
    }
}

/// Sort column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Progress,
    Down,
    Up,
    Ratio,
}

impl SortKey {
    fn next(self) -> SortKey {
        match self {
            SortKey::Name => SortKey::Size,
            SortKey::Size => SortKey::Progress,
            SortKey::Progress => SortKey::Down,
            SortKey::Down => SortKey::Up,
            SortKey::Up => SortKey::Ratio,
            SortKey::Ratio => SortKey::Name,
        }
    }
}

/// Share ratio = bytes uploaded / bytes we hold. `0` denominator → 0 for a
/// stable sort ordering (the UI renders that case as `∞`).
pub fn share_ratio(t: &TorrentSummary) -> f64 {
    if t.downloaded_bytes == 0 {
        0.0
    } else {
        t.uploaded_bytes as f64 / t.downloaded_bytes as f64
    }
}

/// Detail inspector tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Overview,
    Files,
    Peers,
    Trackers,
}

impl DetailTab {
    pub const ALL: [DetailTab; 4] = [
        DetailTab::Overview,
        DetailTab::Files,
        DetailTab::Peers,
        DetailTab::Trackers,
    ];
    pub fn label(self) -> &'static str {
        match self {
            DetailTab::Overview => "Overview",
            DetailTab::Files => "Files",
            DetailTab::Peers => "Peers",
            DetailTab::Trackers => "Trackers",
        }
    }
    fn next(self) -> DetailTab {
        match self {
            DetailTab::Overview => DetailTab::Files,
            DetailTab::Files => DetailTab::Peers,
            DetailTab::Peers => DetailTab::Trackers,
            DetailTab::Trackers => DetailTab::Overview,
        }
    }
}

/// A daemon-touching action produced by an input handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Pause(String),
    Resume(String),
    Remove {
        id: String,
        with_data: bool,
    },
    Add(String),
    OpenDetail(String),
    CopyMagnet(String),
    /// Open the torrent's data in the desktop environment (file → its app,
    /// folder → file manager).
    OpenPath(String),
    /// Reveal the torrent's data in the file manager.
    RevealPath(String),
    /// Run a multi-source search for the given query.
    Search(String),
    /// Add the search result at this index (resolving its magnet first).
    AddSearchHit(usize),
}

/// Clickable regions captured at render time for hit-testing on mouse down.
#[derive(Default)]
pub struct HotZones {
    /// Filter tabs / sidebar entries → the filter they select.
    pub filters: Vec<(ratatui::layout::Rect, Filter)>,
    /// Table header cells → the sort key they set.
    pub headers: Vec<(ratatui::layout::Rect, SortKey)>,
    /// The table body area + the y of its first data row, for row hit-testing.
    pub table_area: Option<ratatui::layout::Rect>,
    pub table_rows_y0: u16,
    /// Detail inspector tabs.
    pub detail_tabs: Vec<(ratatui::layout::Rect, DetailTab)>,
}

pub struct App {
    pub torrents: Vec<TorrentSummary>,
    pub global: GlobalStats,
    pub nat: Option<NatStatus>,
    pub view: View,
    pub filter: Filter,
    pub sort: SortKey,
    pub sort_desc: bool,
    pub table: TableState,
    pub detail_tab: DetailTab,
    pub detail: Option<TorrentInfo>,
    /// Selected row in the Detail → Files tab (for per-file open/reveal).
    pub detail_file: usize,
    /// `Some(buffer)` while the add-magnet popup is open.
    pub popup: Option<String>,
    pub status: Option<(String, Instant)>,
    pub should_quit: bool,
    pub hot: HotZones,
    /// Display-row index (into `filtered_indices`) the mouse is hovering over on
    /// the Home table, for hover highlighting. `None` when off the table.
    pub hovered: Option<usize>,
    /// Recent upload-rate samples per torrent id (oldest → newest), for the
    /// per-row seeding sparkline. One sample is pushed each poll tick.
    pub up_history: HashMap<usize, VecDeque<u64>>,
    /// Multi-source search view state.
    pub search: SearchState,
}

/// How many upload-rate samples to retain per torrent for the sparkline
/// (one per ~1s poll → an 8-second activity window).
const SPARK_LEN: usize = 8;

impl App {
    pub fn new() -> Self {
        let mut table = TableState::default();
        table.select(Some(0));
        Self {
            torrents: Vec::new(),
            global: GlobalStats::default(),
            nat: None,
            view: View::Home,
            filter: Filter::All,
            sort: SortKey::Name,
            sort_desc: false,
            table,
            detail_tab: DetailTab::Overview,
            detail: None,
            detail_file: 0,
            popup: None,
            status: None,
            should_quit: false,
            hot: HotZones::default(),
            hovered: None,
            up_history: HashMap::new(),
            search: SearchState::default(),
        }
    }

    /// Replace the torrent list (from a poll), keeping the selection in range
    /// and recording one upload-rate sample per torrent for the sparkline.
    pub fn set_torrents(&mut self, torrents: Vec<TorrentSummary>) {
        for t in &torrents {
            let ring = self.up_history.entry(t.id).or_default();
            ring.push_back(t.up_bps);
            while ring.len() > SPARK_LEN {
                ring.pop_front();
            }
        }
        // Drop history for torrents that are gone.
        let live: std::collections::HashSet<usize> = torrents.iter().map(|t| t.id).collect();
        self.up_history.retain(|id, _| live.contains(id));

        self.torrents = torrents;
        let n = self.filtered_indices().len();
        let sel = self.table.selected().unwrap_or(0);
        self.table
            .select(Some(if n == 0 { 0 } else { sel.min(n - 1) }));
    }

    /// Recent upload-rate samples for a torrent (oldest → newest), for its
    /// sparkline. Empty if we have no history yet.
    pub fn up_samples(&self, id: usize) -> Vec<u64> {
        self.up_history
            .get(&id)
            .map(|r| r.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    /// Indices into `torrents` that pass the active filter, in sorted order.
    pub fn filtered_indices(&self) -> Vec<usize> {
        let mut idx: Vec<usize> = self
            .torrents
            .iter()
            .enumerate()
            .filter(|(_, t)| self.filter.matches(t))
            .map(|(i, _)| i)
            .collect();
        idx.sort_by(|&a, &b| {
            let (ta, tb) = (&self.torrents[a], &self.torrents[b]);
            let ord = match self.sort {
                SortKey::Name => ta.name.to_lowercase().cmp(&tb.name.to_lowercase()),
                SortKey::Size => ta.size_bytes.cmp(&tb.size_bytes),
                SortKey::Progress => ta
                    .progress
                    .partial_cmp(&tb.progress)
                    .unwrap_or(std::cmp::Ordering::Equal),
                SortKey::Down => ta.down_bps.cmp(&tb.down_bps),
                SortKey::Up => ta.up_bps.cmp(&tb.up_bps),
                SortKey::Ratio => share_ratio(ta)
                    .partial_cmp(&share_ratio(tb))
                    .unwrap_or(std::cmp::Ordering::Equal),
            };
            // Stable secondary sort by name to keep order deterministic.
            let ord = ord.then_with(|| ta.name.cmp(&tb.name));
            if self.sort_desc {
                ord.reverse()
            } else {
                ord
            }
        });
        idx
    }

    /// The currently-selected torrent summary, if any.
    pub fn selected(&self) -> Option<&TorrentSummary> {
        let idx = self.filtered_indices();
        let sel = self.table.selected()?;
        idx.get(sel).map(|&i| &self.torrents[i])
    }

    fn selected_id(&self) -> Option<String> {
        self.selected().map(|t| t.id.to_string())
    }

    /// On-disk path of the selected torrent's data, if metadata has resolved.
    fn selected_data_path(&self) -> Option<String> {
        self.selected()
            .map(|t| t.data_path.clone())
            .filter(|p| !p.is_empty())
    }

    fn move_selection(&mut self, delta: isize) {
        let n = self.filtered_indices().len();
        if n == 0 {
            return;
        }
        let cur = self.table.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, n as isize - 1);
        self.table.select(Some(next as usize));
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

/// Condense a source error into a short status word for the results header.
fn short_error(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("cloudflare") {
        "blocked".into()
    } else if lower.contains("dns")
        || lower.contains("resolve")
        || lower.contains("connect")
        || lower.contains("sending request")
    {
        "unreachable".into()
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "timeout".into()
    } else {
        "error".into()
    }
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

impl App {
    /// Handle a key press, returning any daemon action to perform.
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        // Popup captures all input while open.
        if let Some(buf) = self.popup.as_mut() {
            match key.code {
                KeyCode::Esc => self.popup = None,
                KeyCode::Enter => {
                    let src = self.popup.take().unwrap_or_default();
                    let src = src.trim().to_string();
                    if !src.is_empty() {
                        return Action::Add(src);
                    }
                }
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char(c) => buf.push(c),
                _ => {}
            }
            return Action::None;
        }

        match self.view {
            View::Home => self.on_key_home(key),
            View::Detail => self.on_key_detail(key),
            View::Search => self.on_key_search(key),
        }
    }

    fn on_key_home(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('a') => self.popup = Some(String::new()),
            KeyCode::Char('/') => {
                self.view = View::Search;
                self.search.focus = SearchFocus::Input;
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(-1),
            KeyCode::Char('g') => self.table.select(Some(0)),
            KeyCode::Char('G') => {
                let n = self.filtered_indices().len();
                if n > 0 {
                    self.table.select(Some(n - 1));
                }
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                if let Some(id) = self.selected_id() {
                    return Action::OpenDetail(id);
                }
            }
            KeyCode::Char('s') => {
                // Cycle sort key; same key again toggles direction handled by header click.
                self.sort = self.sort.next();
            }
            KeyCode::Char('S') => self.sort_desc = !self.sort_desc,
            KeyCode::Tab => self.cycle_filter(),
            KeyCode::Char(c @ '1'..='5') => {
                let i = c as usize - '1' as usize;
                self.filter = Filter::ALL[i];
                self.table.select(Some(0));
            }
            KeyCode::Char('p') => return self.toggle_pause_selected(),
            KeyCode::Char('r') => {
                if let Some(id) = self.selected_id() {
                    return Action::Remove {
                        id,
                        with_data: false,
                    };
                }
            }
            KeyCode::Char('R') => {
                if let Some(id) = self.selected_id() {
                    return Action::Remove {
                        id,
                        with_data: true,
                    };
                }
            }
            KeyCode::Char('M') => {
                if let Some(id) = self.selected_id() {
                    return Action::CopyMagnet(id);
                }
            }
            KeyCode::Char('o') => {
                if let Some(path) = self.selected_data_path() {
                    return Action::OpenPath(path);
                }
                self.set_status("no data on disk yet");
            }
            KeyCode::Char('f') => {
                if let Some(path) = self.selected_data_path() {
                    return Action::RevealPath(path);
                }
                self.set_status("no data on disk yet");
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit
            }
            _ => {}
        }
        Action::None
    }

    fn on_key_detail(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Esc | KeyCode::Char('h') => {
                self.view = View::Home;
                self.detail = None;
            }
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Tab | KeyCode::Char('l') => self.detail_tab = self.detail_tab.next(),
            KeyCode::Char('j') | KeyCode::Down if self.detail_tab == DetailTab::Files => {
                self.move_detail_file(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.detail_tab == DetailTab::Files => {
                self.move_detail_file(-1)
            }
            KeyCode::Char('p') => {
                if let Some(d) = &self.detail {
                    let id = d.summary.id.to_string();
                    return if d.summary.state == TorrentState::Paused {
                        Action::Resume(id)
                    } else {
                        Action::Pause(id)
                    };
                }
            }
            KeyCode::Char('M') => {
                if let Some(d) = &self.detail {
                    return Action::CopyMagnet(d.summary.id.to_string());
                }
            }
            KeyCode::Char('o') => {
                if let Some(path) = self.detail_target_path() {
                    return Action::OpenPath(path);
                }
                self.set_status("no data on disk yet");
            }
            KeyCode::Char('f') => {
                if let Some(path) = self.detail_target_path() {
                    return Action::RevealPath(path);
                }
                self.set_status("no data on disk yet");
            }
            _ => {}
        }
        Action::None
    }

    fn move_detail_file(&mut self, delta: isize) {
        let n = self.detail.as_ref().map(|d| d.files.len()).unwrap_or(0);
        if n == 0 {
            return;
        }
        let cur = self.detail_file as isize;
        self.detail_file = (cur + delta).clamp(0, n as isize - 1) as usize;
    }

    /// What `o`/`f` act on in the Detail view: the selected file when the Files
    /// tab is open (and the torrent has multiple files), otherwise the whole
    /// torrent's data path.
    fn detail_target_path(&self) -> Option<String> {
        let d = self.detail.as_ref()?;
        let base = (!d.summary.data_path.is_empty()).then(|| d.summary.data_path.clone())?;
        if self.detail_tab == DetailTab::Files && d.files.len() > 1 {
            // `base` is the torrent's folder; join the selected file's relative
            // path. (Single-file torrents already point `base` at the file.)
            let rel = d.files.get(self.detail_file).map(|f| f.path.as_str())?;
            Some(format!("{}/{}", base.trim_end_matches('/'), rel))
        } else {
            Some(base)
        }
    }

    fn cycle_filter(&mut self) {
        let cur = Filter::ALL
            .iter()
            .position(|&f| f == self.filter)
            .unwrap_or(0);
        self.filter = Filter::ALL[(cur + 1) % Filter::ALL.len()];
        self.table.select(Some(0));
    }

    fn toggle_pause_selected(&mut self) -> Action {
        match self.selected() {
            Some(t) if t.state == TorrentState::Paused => Action::Resume(t.id.to_string()),
            Some(t) => Action::Pause(t.id.to_string()),
            None => Action::None,
        }
    }

    fn on_key_search(&mut self, key: KeyEvent) -> Action {
        match self.search.focus {
            SearchFocus::Input => match key.code {
                KeyCode::Esc => self.view = View::Home,
                KeyCode::Enter => {
                    let q = self.search.query.trim().to_string();
                    if !q.is_empty() {
                        self.search.busy = true;
                        self.search.status = format!("searching “{q}” …");
                        return Action::Search(q);
                    }
                }
                KeyCode::Backspace => {
                    self.search.query.pop();
                }
                KeyCode::Down | KeyCode::Tab if !self.search.hits.is_empty() => {
                    self.search.focus = SearchFocus::Results;
                    self.search.table.select(Some(0));
                }
                KeyCode::Char(c) => self.search.query.push(c),
                _ => {}
            },
            SearchFocus::Results => match key.code {
                KeyCode::Esc => self.search.focus = SearchFocus::Input,
                KeyCode::Char('q') => return Action::Quit,
                KeyCode::Char('/') => self.search.focus = SearchFocus::Input,
                KeyCode::Char('j') | KeyCode::Down => self.move_search(1),
                KeyCode::Char('k') | KeyCode::Up => {
                    if self.search.table.selected() == Some(0) {
                        self.search.focus = SearchFocus::Input;
                    } else {
                        self.move_search(-1);
                    }
                }
                KeyCode::Enter => {
                    if let Some(i) = self.search.table.selected() {
                        if i < self.search.hits.len() {
                            return Action::AddSearchHit(i);
                        }
                    }
                }
                _ => {}
            },
        }
        Action::None
    }

    fn move_search(&mut self, delta: isize) {
        let n = self.search.hits.len();
        if n == 0 {
            return;
        }
        let cur = self.search.table.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, n as isize - 1);
        self.search.table.select(Some(next as usize));
    }

    /// Fold per-source search outcomes into the flat, seeders-sorted result
    /// list plus a one-line status summarising counts and any source errors.
    pub fn set_search_results(&mut self, outcomes: Vec<crate::search::Outcome>) {
        let mut hits = Vec::new();
        let mut notes = Vec::new();
        for o in outcomes {
            let label = o.source.label();
            match &o.error {
                Some(e) => notes.push(format!("{label}: {}", short_error(e))),
                None => notes.push(format!("{label}: {}", o.hits.len())),
            }
            hits.extend(o.hits);
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.seeders)); // most seeders first
        self.search.busy = false;
        self.search.status = format!("{} results  ({})", hits.len(), notes.join(", "));
        self.search.focus = if hits.is_empty() {
            SearchFocus::Input
        } else {
            SearchFocus::Results
        };
        self.search.table.select((!hits.is_empty()).then_some(0));
        self.search.hits = hits;
    }

    /// Handle a mouse event using the hot zones captured at the last render.
    pub fn on_mouse(&mut self, m: MouseEvent) -> Action {
        let pos = Position {
            x: m.column,
            y: m.row,
        };
        match m.kind {
            MouseEventKind::ScrollDown => {
                self.move_selection(1);
                Action::None
            }
            MouseEventKind::ScrollUp => {
                self.move_selection(-1);
                Action::None
            }
            MouseEventKind::Down(MouseButton::Left) => self.on_click(pos),
            MouseEventKind::Moved => {
                self.update_hover(pos);
                Action::None
            }
            _ => Action::None,
        }
    }

    /// Track which Home table row the pointer is over, for hover highlighting.
    fn update_hover(&mut self, pos: Position) {
        self.hovered = None;
        if self.view != View::Home {
            return;
        }
        if let Some(area) = self.hot.table_area {
            if area.contains(pos) && pos.y >= self.hot.table_rows_y0 {
                let row = (pos.y - self.hot.table_rows_y0) as usize;
                if row < self.filtered_indices().len() {
                    self.hovered = Some(row);
                }
            }
        }
    }

    fn on_click(&mut self, pos: Position) -> Action {
        // Filter tabs / sidebar.
        for (rect, f) in &self.hot.filters {
            if rect.contains(pos) {
                self.filter = *f;
                self.table.select(Some(0));
                return Action::None;
            }
        }
        // Detail tabs.
        for (rect, t) in &self.hot.detail_tabs {
            if rect.contains(pos) {
                self.detail_tab = *t;
                return Action::None;
            }
        }
        // Header cells → sort (toggle direction if same key).
        for (rect, key) in &self.hot.headers {
            if rect.contains(pos) {
                if self.sort == *key {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort = *key;
                    self.sort_desc = false;
                }
                return Action::None;
            }
        }
        // Table rows → select; second click on the selected row opens detail.
        if let Some(area) = self.hot.table_area {
            if area.contains(pos) && pos.y >= self.hot.table_rows_y0 {
                let row = (pos.y - self.hot.table_rows_y0) as usize;
                let n = self.filtered_indices().len();
                if row < n {
                    let already = self.table.selected() == Some(row);
                    self.table.select(Some(row));
                    if already && self.view == View::Home {
                        if let Some(id) = self.selected_id() {
                            return Action::OpenDetail(id);
                        }
                    }
                }
            }
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PeerCount;

    fn summary(id: usize, name: &str, state: TorrentState, progress: f64) -> TorrentSummary {
        TorrentSummary {
            id,
            info_hash: format!("{id:040x}"),
            name: name.to_string(),
            size_bytes: 1000 * (id as u64 + 1),
            progress,
            state,
            down_bps: 0,
            up_bps: 0,
            seeds: PeerCount::default(),
            peers: PeerCount::default(),
            eta_secs: None,
            downloaded_bytes: 0,
            fetched_bytes: 0,
            uploaded_bytes: 0,
            error: None,
            data_path: format!("/tmp/seeder/{name}"),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sample_app() -> App {
        let mut app = App::new();
        app.set_torrents(vec![
            summary(0, "charlie", TorrentState::Downloading, 0.5),
            summary(1, "alpha", TorrentState::Seeding, 1.0),
            summary(2, "bravo", TorrentState::Paused, 0.2),
        ]);
        app
    }

    #[test]
    fn filter_selects_matching_states() {
        let mut app = sample_app();
        app.filter = Filter::Seeding;
        let idx = app.filtered_indices();
        assert_eq!(idx.len(), 1);
        assert_eq!(app.torrents[idx[0]].name, "alpha");

        app.filter = Filter::Completed;
        assert_eq!(app.filtered_indices().len(), 1); // alpha is 100%
    }

    #[test]
    fn sort_by_name_then_reverse() {
        let mut app = sample_app();
        app.sort = SortKey::Name;
        let names: Vec<_> = app
            .filtered_indices()
            .iter()
            .map(|&i| app.torrents[i].name.as_str())
            .collect();
        assert_eq!(names, ["alpha", "bravo", "charlie"]);

        app.sort_desc = true;
        let names: Vec<_> = app
            .filtered_indices()
            .iter()
            .map(|&i| app.torrents[i].name.as_str())
            .collect();
        assert_eq!(names, ["charlie", "bravo", "alpha"]);
    }

    #[test]
    fn add_popup_captures_input_and_emits_action() {
        let mut app = sample_app();
        assert_eq!(app.on_key(key(KeyCode::Char('a'))), Action::None);
        assert!(app.popup.is_some());
        for c in "magnet:x".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        let action = app.on_key(key(KeyCode::Enter));
        assert_eq!(action, Action::Add("magnet:x".to_string()));
        assert!(app.popup.is_none());
    }

    #[test]
    fn pause_key_targets_selected_state() {
        let mut app = sample_app();
        app.sort = SortKey::Name; // alpha(seed), bravo(paused), charlie(down)
        app.table.select(Some(1)); // bravo is paused → resume
        assert_eq!(
            app.on_key(key(KeyCode::Char('p'))),
            Action::Resume("2".into())
        );
        app.table.select(Some(0)); // alpha seeding → pause
        assert_eq!(
            app.on_key(key(KeyCode::Char('p'))),
            Action::Pause("1".into())
        );
    }

    #[test]
    fn enter_opens_detail_of_selected() {
        let mut app = sample_app();
        app.sort = SortKey::Name;
        app.table.select(Some(2)); // charlie, id 0
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::OpenDetail("0".into())
        );
    }

    #[test]
    fn tab_cycles_filter() {
        let mut app = sample_app();
        assert_eq!(app.filter, Filter::All);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.filter, Filter::Downloading);
    }

    #[test]
    fn click_filter_tab_sets_filter() {
        let mut app = sample_app();
        let rect = ratatui::layout::Rect::new(0, 0, 10, 1);
        app.hot.filters.push((rect, Filter::Paused));
        let action = app.on_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(action, Action::None);
        assert_eq!(app.filter, Filter::Paused);
    }

    #[test]
    fn quit_key() {
        let mut app = sample_app();
        assert_eq!(app.on_key(key(KeyCode::Char('q'))), Action::Quit);
    }

    #[test]
    fn search_flow_folds_and_sorts_results() {
        use crate::search::{Hit, Magnet, Outcome, Source};
        let mut app = App::new();

        // `/` opens search; type a query; Enter dispatches a Search action.
        app.on_key(key(KeyCode::Char('/')));
        assert_eq!(app.view, View::Search);
        for c in "linux".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::Search("linux".into())
        );

        // Fold results from two sources (one errored).
        let hit = |src, seeders| Hit {
            source: src,
            name: "x".into(),
            seeders,
            leechers: 0,
            size: "1 GiB".into(),
            magnet: Magnet::Ready("magnet:?x".into()),
        };
        app.set_search_results(vec![
            Outcome {
                source: Source::Apibay,
                hits: vec![hit(Source::Apibay, 5), hit(Source::Apibay, 50)],
                error: None,
            },
            Outcome {
                source: Source::Yts,
                hits: vec![],
                error: Some("error sending request for url".into()),
            },
        ]);
        assert_eq!(app.search.hits.len(), 2);
        assert_eq!(app.search.hits[0].seeders, 50); // sorted desc
        assert_eq!(app.search.focus, SearchFocus::Results);
        assert!(app.search.status.contains("2 results"));
        assert!(app.search.status.contains("YTS: unreachable")); // DNS-style → unreachable

        // Enter on a result adds it; Esc walks back to Home.
        assert_eq!(app.on_key(key(KeyCode::Enter)), Action::AddSearchHit(0));
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.search.focus, SearchFocus::Input);
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.view, View::Home);
    }

    #[test]
    fn open_and_reveal_keys_emit_path_of_selected() {
        let mut app = sample_app();
        app.sort = SortKey::Name; // alpha, bravo, charlie
        app.table.select(Some(0)); // alpha
        assert_eq!(
            app.on_key(key(KeyCode::Char('o'))),
            Action::OpenPath("/tmp/seeder/alpha".into())
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('f'))),
            Action::RevealPath("/tmp/seeder/alpha".into())
        );
    }

    #[test]
    fn open_key_noops_without_data_path() {
        let mut app = sample_app();
        // Clear the path: nothing on disk yet (metadata unresolved).
        for t in &mut app.torrents {
            t.data_path.clear();
        }
        assert_eq!(app.on_key(key(KeyCode::Char('o'))), Action::None);
        assert!(app.status.is_some()); // surfaced a hint instead
    }

    #[test]
    fn detail_files_tab_targets_selected_file() {
        use crate::protocol::{FileEntry, TorrentInfo};
        let mut s = summary(0, "multi", TorrentState::Seeding, 1.0);
        s.data_path = "/dl/multi".into(); // multi-file → folder
        let mut app = sample_app();
        app.detail = Some(TorrentInfo {
            summary: s,
            magnet: "magnet:x".into(),
            files: vec![
                FileEntry {
                    index: 0,
                    path: "a.txt".into(),
                    size_bytes: 1,
                    downloaded_bytes: 1,
                },
                FileEntry {
                    index: 1,
                    path: "sub/b.txt".into(),
                    size_bytes: 1,
                    downloaded_bytes: 1,
                },
            ],
        });
        app.view = View::Detail;
        app.detail_tab = DetailTab::Files;

        app.on_key(key(KeyCode::Char('j'))); // select second file
        assert_eq!(app.detail_file, 1);
        assert_eq!(
            app.on_key(key(KeyCode::Char('o'))),
            Action::OpenPath("/dl/multi/sub/b.txt".into())
        );

        // Outside the Files tab, o/f act on the whole torrent.
        app.detail_tab = DetailTab::Overview;
        assert_eq!(
            app.on_key(key(KeyCode::Char('f'))),
            Action::RevealPath("/dl/multi".into())
        );
    }

    #[test]
    fn mouse_move_sets_hovered_row() {
        let mut app = sample_app();
        app.hot.table_area = Some(ratatui::layout::Rect::new(0, 2, 40, 10));
        app.hot.table_rows_y0 = 3; // first data row
        let moved = |row: u16| MouseEvent {
            kind: MouseEventKind::Moved,
            column: 5,
            row,
            modifiers: KeyModifiers::NONE,
        };
        app.on_mouse(moved(4)); // second data row → display index 1
        assert_eq!(app.hovered, Some(1));
        app.on_mouse(moved(0)); // above the table → cleared
        assert_eq!(app.hovered, None);
    }
}
