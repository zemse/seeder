//! TUI application state, input handling, and the action vocabulary.
//!
//! The state here is pure and synchronous: input handlers mutate view state
//! directly (navigation) and return an [`Action`] for anything that needs to
//! touch the daemon. The event loop in [`super`] performs those actions over
//! the [`crate::client::DaemonClient`] and feeds fresh data back in. Keeping IO
//! out of `App` makes the reducer testable.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use ratatui::widgets::TableState;

use crate::nat::NatStatus;
use crate::protocol::{GlobalStats, TorrentInfo, TorrentState, TorrentSummary};
use crate::search::{Hit, Outcome, Source};

/// Which top-level screen is showing. `Home` is the download library; `Explore`
/// browses/searches torrent sources; `Detail` is the per-torrent inspector;
/// `HitDetail` is the info page for an Explore search result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Detail,
    Explore,
    HitDetail,
}

impl View {
    /// The two switchable top-level sections, in nav-bar order.
    pub const SECTIONS: [View; 2] = [View::Home, View::Explore];

    /// Label shown in the top navigation bar.
    pub fn nav_label(self) -> &'static str {
        match self {
            View::Home | View::Detail => "Library",
            View::Explore | View::HitDetail => "Explore",
        }
    }
}

/// The browse/search sources, in Explore avenue-tab order. The first is the
/// default when Explore opens.
pub const AVENUES: [Source; 3] = [Source::Apibay, Source::Yts, Source::X1337];

/// Which pane of the Explore screen the keys currently drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExploreFocus {
    /// The left feed/category rail.
    Rail,
    /// The results table.
    #[default]
    Results,
    /// The search input line.
    Search,
}

/// State for the Explore screen: a chosen avenue + feed, the loaded results, and
/// a search box scoped to the active avenue. An [`epoch`](Self::epoch) counter
/// lets late-arriving results from a superseded request be dropped.
#[derive(Default)]
pub struct ExploreState {
    /// Index into [`AVENUES`].
    pub avenue: usize,
    /// Index into the active avenue's [`feeds`](crate::search::feeds).
    pub feed: usize,
    /// Highlighted feed in the rail (committed into `feed` on load).
    pub rail: usize,
    /// Top visible feed in the rail (scroll offset, independent of `rail`).
    pub rail_offset: usize,
    /// Rail viewport height in rows, recorded by the renderer for clamping.
    pub rail_rows: usize,
    pub focus: ExploreFocus,
    pub hits: Vec<Hit>,
    /// Highlighted result row (keyboard cursor).
    pub sel: usize,
    /// Top visible result row (scroll offset, independent of `sel` — the wheel
    /// moves this without moving the cursor, like a normal scroll view).
    pub results_offset: usize,
    /// Results viewport height in rows, recorded by the renderer for clamping.
    pub results_rows: usize,
    /// Current search-box contents.
    pub query: String,
    /// `Some(query)` while showing search results (vs. a browse feed).
    pub searching: Option<String>,
    /// A one-line status (`"loading…"`, `"45 items"`, `"1337x: blocked"`).
    pub status: String,
    /// True while a browse/search request is in flight.
    pub busy: bool,
    /// Bumped on every fresh load/search; results tagged with a stale epoch are
    /// ignored. Page fetches within one load reuse the same epoch.
    pub epoch: u64,
    /// Zero-based page of the current feed/search loaded so far.
    pub page: u32,
    /// Whether another page is likely available (drives load-more-on-scroll).
    pub more: bool,
    /// Indices of results already added to the library this result-set (drives
    /// the hit-detail "Download" → "Added to library" toggle). Cleared on every
    /// fresh load/search.
    pub added: HashSet<usize>,
}

impl ExploreState {
    /// The active avenue's source.
    pub fn source(&self) -> Source {
        AVENUES[self.avenue.min(AVENUES.len() - 1)]
    }

    /// The feeds offered by the active avenue.
    pub fn feeds(&self) -> &'static [crate::search::Feed] {
        crate::search::feeds(self.source())
    }

    /// Largest valid results scroll offset for the current viewport.
    fn max_results_offset(&self) -> usize {
        self.hits.len().saturating_sub(self.results_rows.max(1))
    }

    /// Scroll the results just enough to keep the cursor (`sel`) on screen —
    /// used after keyboard moves (the wheel scrolls without calling this).
    fn reveal_sel(&mut self) {
        let rows = self.results_rows.max(1);
        if self.sel < self.results_offset {
            self.results_offset = self.sel;
        } else if self.sel >= self.results_offset + rows {
            self.results_offset = self.sel + 1 - rows;
        }
        self.results_offset = self.results_offset.min(self.max_results_offset());
    }

    /// Largest valid rail scroll offset for the current viewport.
    fn max_rail_offset(&self) -> usize {
        self.feeds().len().saturating_sub(self.rail_rows.max(1))
    }

    /// Keep the rail cursor (`rail`) on screen after a keyboard move.
    fn reveal_rail(&mut self) {
        let rows = self.rail_rows.max(1);
        if self.rail < self.rail_offset {
            self.rail_offset = self.rail;
        } else if self.rail >= self.rail_offset + rows {
            self.rail_offset = self.rail + 1 - rows;
        }
        self.rail_offset = self.rail_offset.min(self.max_rail_offset());
    }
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
    /// Load one page of a browse feed for an avenue. `epoch` tags the request so
    /// a stale response (the user moved on) can be discarded.
    Browse {
        epoch: u64,
        source: Source,
        feed: usize,
        page: u32,
    },
    /// Search one page of one avenue for `query`.
    ExploreSearch {
        epoch: u64,
        source: Source,
        query: String,
        page: u32,
    },
    /// Add the Explore result at this index (resolving its magnet first).
    AddHit(usize),
}

/// Clickable regions captured at render time for hit-testing on mouse down.
#[derive(Default)]
pub struct HotZones {
    /// Top navigation tabs → the section they switch to.
    pub nav: Vec<(ratatui::layout::Rect, View)>,
    /// Filter tabs / sidebar entries → the filter they select.
    pub filters: Vec<(ratatui::layout::Rect, Filter)>,
    /// Table header cells → the sort key they set.
    pub headers: Vec<(ratatui::layout::Rect, SortKey)>,
    /// The table body area + the y of its first data row, for row hit-testing.
    pub table_area: Option<ratatui::layout::Rect>,
    pub table_rows_y0: u16,
    /// Detail inspector tabs.
    pub detail_tabs: Vec<(ratatui::layout::Rect, DetailTab)>,
    /// Explore avenue tabs → avenue index.
    pub explore_avenues: Vec<(ratatui::layout::Rect, usize)>,
    /// Explore feed-rail entries → feed index.
    pub explore_feeds: Vec<(ratatui::layout::Rect, usize)>,
    /// The Explore feed-rail inner area, for routing the wheel to the rail.
    pub explore_rail_area: Option<ratatui::layout::Rect>,
    /// The hit-detail Download button.
    pub hit_download_button: Option<ratatui::layout::Rect>,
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
    /// Explore (browse + search) screen state.
    pub explore: ExploreState,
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
            explore: ExploreState::default(),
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
            View::Explore => self.on_key_explore(key),
            View::HitDetail => self.on_key_hit_detail(key),
        }
    }

    fn on_key_home(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('a') => self.popup = Some(String::new()),
            // Tab / Shift+Tab switch top-level section → Explore.
            KeyCode::Tab | KeyCode::BackTab => return self.enter_explore(false),
            KeyCode::Char('/') => return self.enter_explore(true),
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

    fn toggle_pause_selected(&mut self) -> Action {
        match self.selected() {
            Some(t) if t.state == TorrentState::Paused => Action::Resume(t.id.to_string()),
            Some(t) => Action::Pause(t.id.to_string()),
            None => Action::None,
        }
    }

    // ── Explore ─────────────────────────────────────────────────────────────

    /// Switch to the Explore screen and kick off a load of the current avenue's
    /// default feed. `search` puts the keys in the search box; otherwise the
    /// results pane is focused.
    pub(crate) fn enter_explore(&mut self, search: bool) -> Action {
        self.view = View::Explore;
        self.explore.focus = if search {
            ExploreFocus::Search
        } else {
            ExploreFocus::Results
        };
        // Load the active feed so there's content immediately (idempotent if
        // we're already showing it).
        self.explore_load_feed(self.explore.feed)
    }

    /// Begin loading feed `feed` of the active avenue from page 0: bump the
    /// epoch, clear any search mode, mark busy, and return the first
    /// [`Action::Browse`] to perform.
    fn explore_load_feed(&mut self, feed: usize) -> Action {
        let n = self.explore.feeds().len();
        let feed = feed.min(n.saturating_sub(1));
        self.explore.feed = feed;
        self.explore.rail = feed;
        self.explore.searching = None;
        self.explore.busy = true;
        self.explore.epoch += 1;
        self.explore.page = 0;
        self.explore.more = false;
        self.explore.added.clear();
        self.explore.status = "loading…".into();
        Action::Browse {
            epoch: self.explore.epoch,
            source: self.explore.source(),
            feed,
            page: 0,
        }
    }

    /// Fetch the next page of the current feed/search and append it. No-op while
    /// a request is in flight or when no further pages exist. Reuses the current
    /// epoch so the appended page isn't treated as stale.
    fn explore_next_page(&mut self) -> Action {
        if self.explore.busy || !self.explore.more {
            return Action::None;
        }
        self.explore.busy = true;
        self.explore.page += 1;
        let page = self.explore.page;
        let source = self.explore.source();
        match self.explore.searching.clone() {
            Some(query) => Action::ExploreSearch {
                epoch: self.explore.epoch,
                source,
                query,
                page,
            },
            None => Action::Browse {
                epoch: self.explore.epoch,
                source,
                feed: self.explore.feed,
                page,
            },
        }
    }

    /// Move the results selection down one, fetching the next page when the
    /// cursor reaches the end of what's loaded.
    fn explore_move_down(&mut self) -> Action {
        self.move_explore(1);
        let n = self.explore.hits.len();
        if n > 0 && self.explore.sel == n - 1 {
            return self.explore_next_page();
        }
        Action::None
    }

    /// Switch to avenue `idx` (wrapping) and load its default feed.
    fn explore_set_avenue(&mut self, idx: usize) -> Action {
        self.explore.avenue = idx % AVENUES.len();
        self.explore.focus = ExploreFocus::Results;
        self.explore_load_feed(0)
    }

    fn on_key_explore(&mut self, key: KeyEvent) -> Action {
        // Ctrl-C always quits.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Action::Quit;
        }
        match self.explore.focus {
            ExploreFocus::Search => self.on_key_explore_search(key),
            ExploreFocus::Rail => self.on_key_explore_rail(key),
            ExploreFocus::Results => self.on_key_explore_results(key),
        }
    }

    fn on_key_explore_search(&mut self, key: KeyEvent) -> Action {
        match key.code {
            // Esc abandons the search box, back to the results pane.
            KeyCode::Esc => self.explore.focus = ExploreFocus::Results,
            KeyCode::Enter => {
                let q = self.explore.query.trim().to_string();
                if q.is_empty() {
                    // Empty query → reload the browse feed.
                    return self.explore_load_feed(self.explore.feed);
                }
                self.explore.busy = true;
                self.explore.searching = Some(q.clone());
                self.explore.focus = ExploreFocus::Results;
                self.explore.epoch += 1;
                self.explore.page = 0;
                self.explore.more = false;
                self.explore.added.clear();
                self.explore.status = format!("searching “{q}” …");
                return Action::ExploreSearch {
                    epoch: self.explore.epoch,
                    source: self.explore.source(),
                    query: q,
                    page: 0,
                };
            }
            KeyCode::Backspace => {
                self.explore.query.pop();
            }
            KeyCode::Char(c) => self.explore.query.push(c),
            _ => {}
        }
        Action::None
    }

    fn on_key_explore_rail(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => self.view = View::Home,
            KeyCode::Esc => self.explore.focus = ExploreFocus::Results,
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('/') => self.explore.focus = ExploreFocus::Search,
            KeyCode::Char('j') | KeyCode::Down => self.move_rail(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_rail(-1),
            KeyCode::Char(']') => return self.explore_set_avenue(self.explore.avenue + 1),
            KeyCode::Char('[') => {
                return self.explore_set_avenue(self.explore.avenue + AVENUES.len() - 1)
            }
            KeyCode::Char(c @ '1'..='3') => {
                return self.explore_set_avenue(c as usize - '1' as usize)
            }
            // Enter / l / → load the highlighted feed and jump to results.
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                return self.explore_load_feed(self.explore.rail)
            }
            _ => {}
        }
        Action::None
    }

    fn on_key_explore_results(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => self.view = View::Home,
            KeyCode::Esc => self.view = View::Home,
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('/') => self.explore.focus = ExploreFocus::Search,
            KeyCode::Char('h') | KeyCode::Left => self.explore.focus = ExploreFocus::Rail,
            KeyCode::Char('j') | KeyCode::Down => return self.explore_move_down(),
            KeyCode::Char('k') | KeyCode::Up => self.move_explore(-1),
            KeyCode::Char('g') => {
                self.explore.sel = 0;
                self.explore.reveal_sel();
            }
            KeyCode::Char('G') => {
                let n = self.explore.hits.len();
                if n > 0 {
                    self.explore.sel = n - 1;
                    self.explore.reveal_sel();
                }
            }
            KeyCode::Char(']') => return self.explore_set_avenue(self.explore.avenue + 1),
            KeyCode::Char('[') => {
                return self.explore_set_avenue(self.explore.avenue + AVENUES.len() - 1)
            }
            KeyCode::Char(c @ '1'..='3') => {
                return self.explore_set_avenue(c as usize - '1' as usize)
            }
            // Enter opens the result's info page (no longer adds directly).
            KeyCode::Enter => self.open_hit_detail(),
            _ => {}
        }
        Action::None
    }

    /// Open the info page for the highlighted result, if any.
    fn open_hit_detail(&mut self) {
        if self.explore.sel < self.explore.hits.len() {
            self.view = View::HitDetail;
        }
    }

    /// The hit-detail info page: a Download button (→ "Added to library") plus
    /// back/quit.
    fn on_key_hit_detail(&mut self, key: KeyEvent) -> Action {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Action::Quit;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Backspace | KeyCode::Left => {
                self.view = View::Explore;
            }
            KeyCode::Tab | KeyCode::BackTab => self.view = View::Home,
            KeyCode::Char('q') => return Action::Quit,
            // Download — only while not already added.
            KeyCode::Enter | KeyCode::Char('d') => {
                let sel = self.explore.sel;
                if sel < self.explore.hits.len() && !self.explore.added.contains(&sel) {
                    return Action::AddHit(sel);
                }
            }
            _ => {}
        }
        Action::None
    }

    fn move_rail(&mut self, delta: isize) {
        let n = self.explore.feeds().len();
        if n == 0 {
            return;
        }
        let cur = self.explore.rail as isize;
        self.explore.rail = (cur + delta).clamp(0, n as isize - 1) as usize;
        self.explore.reveal_rail();
    }

    /// Scroll the rail viewport by `delta` rows without moving the cursor.
    fn scroll_rail(&mut self, delta: isize) {
        let max = self.explore.max_rail_offset() as isize;
        self.explore.rail_offset = (self.explore.rail_offset as isize + delta).clamp(0, max) as usize;
    }

    fn move_explore(&mut self, delta: isize) {
        let n = self.explore.hits.len();
        if n == 0 {
            return;
        }
        let cur = self.explore.sel as isize;
        self.explore.sel = (cur + delta).clamp(0, n as isize - 1) as usize;
        self.explore.reveal_sel();
    }

    /// Scroll the results viewport by `delta` rows without moving the cursor,
    /// fetching the next page when scrolling reaches the end of loaded content.
    fn scroll_results(&mut self, delta: isize) -> Action {
        let max = self.explore.max_results_offset() as isize;
        self.explore.results_offset =
            (self.explore.results_offset as isize + delta).clamp(0, max) as usize;
        let rows = self.explore.results_rows.max(1);
        if delta > 0
            && self.explore.results_offset + rows >= self.explore.hits.len()
            && self.explore.more
            && !self.explore.busy
        {
            return self.explore_next_page();
        }
        Action::None
    }

    /// Fold one page of a single-source outcome into the results list — replacing
    /// on page 0, appending on later pages (in source order, which is already
    /// meaningful: Top-100 by seeders, Recent/Latest by date). Results tagged
    /// with a superseded epoch are dropped, so a slow source that resolves after
    /// the user moved on can't clobber the view.
    pub fn set_explore_results(&mut self, epoch: u64, page: u32, outcome: Outcome) {
        if epoch != self.explore.epoch {
            return; // stale — the user switched avenue/feed/search since.
        }
        let label = outcome.source.label();
        self.explore.busy = false;
        self.explore.more = outcome.error.is_none() && outcome.more;

        if let Some(e) = &outcome.error {
            if page == 0 {
                self.explore.hits.clear();
                self.explore.sel = 0;
                self.explore.results_offset = 0;
            }
            self.explore.status = format!("{label}: {}", short_error(e));
            return;
        }

        if page == 0 {
            self.explore.hits = outcome.hits;
            self.explore.sel = 0;
            self.explore.results_offset = 0;
        } else {
            self.explore.hits.extend(outcome.hits);
        }

        let n = self.explore.hits.len();
        self.explore.status = if n == 0 {
            "no results".into()
        } else {
            let noun = if self.explore.searching.is_some() {
                "results"
            } else {
                "items"
            };
            if self.explore.more {
                format!("{n} {noun} · more on scroll")
            } else {
                format!("{n} {noun}")
            }
        };
    }

    /// Handle a mouse event using the hot zones captured at the last render.
    pub fn on_mouse(&mut self, m: MouseEvent) -> Action {
        let pos = Position {
            x: m.column,
            y: m.row,
        };
        // Wheel scrolls 3 rows at a time, routed to whichever Explore pane the
        // pointer is over (the rail on the left, the results on the right).
        const STEP: isize = 3;
        match m.kind {
            MouseEventKind::ScrollDown => {
                if self.view == View::Explore {
                    return self.explore_scroll(pos, STEP);
                }
                self.move_selection(1);
                Action::None
            }
            MouseEventKind::ScrollUp => {
                if self.view == View::Explore {
                    return self.explore_scroll(pos, -STEP);
                }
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

    /// Route a wheel scroll to whichever Explore pane the pointer is over: the
    /// feed rail on the left, otherwise the results pane.
    fn explore_scroll(&mut self, pos: Position, delta: isize) -> Action {
        if let Some(area) = self.hot.explore_rail_area {
            if area.contains(pos) {
                self.scroll_rail(delta);
                return Action::None;
            }
        }
        self.scroll_results(delta)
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
        // Top navigation tabs (Library / Explore) — available on every screen.
        for (rect, target) in self.hot.nav.clone() {
            if rect.contains(pos) {
                return match target {
                    // From the hit-detail page, the Explore tab just steps back.
                    View::Explore if self.view == View::HitDetail => {
                        self.view = View::Explore;
                        Action::None
                    }
                    View::Explore if self.view != View::Explore => self.enter_explore(false),
                    View::Explore => Action::None,
                    _ => {
                        self.view = View::Home;
                        Action::None
                    }
                };
            }
        }

        // Hit-detail page: the Download button.
        if self.view == View::HitDetail {
            if let Some(rect) = self.hot.hit_download_button {
                if rect.contains(pos) {
                    let sel = self.explore.sel;
                    if sel < self.explore.hits.len() && !self.explore.added.contains(&sel) {
                        return Action::AddHit(sel);
                    }
                }
            }
            return Action::None;
        }

        // Explore screen: avenue tabs, feed rail, result rows.
        if self.view == View::Explore {
            for (rect, idx) in self.hot.explore_avenues.clone() {
                if rect.contains(pos) {
                    return self.explore_set_avenue(idx);
                }
            }
            for (rect, idx) in self.hot.explore_feeds.clone() {
                if rect.contains(pos) {
                    self.explore.rail = idx;
                    return self.explore_load_feed(idx);
                }
            }
            if let Some(area) = self.hot.table_area {
                if area.contains(pos) && pos.y >= self.hot.table_rows_y0 {
                    // Visible row → absolute index via the scroll offset.
                    let visible = (pos.y - self.hot.table_rows_y0) as usize;
                    let idx = self.explore.results_offset + visible;
                    if idx < self.explore.hits.len() {
                        // First click selects; a second click on the same row
                        // opens its info page (double-click to open).
                        let already = self.explore.sel == idx;
                        self.explore.sel = idx;
                        self.explore.focus = ExploreFocus::Results;
                        if already {
                            self.open_hit_detail();
                        }
                    }
                }
            }
            return Action::None;
        }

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
    fn tab_enters_explore_and_loads_default_feed() {
        let mut app = sample_app();
        assert_eq!(app.view, View::Home);
        // Tab switches section → Explore, kicking off a browse of avenue 0's
        // first feed.
        let action = app.on_key(key(KeyCode::Tab));
        assert_eq!(app.view, View::Explore);
        assert_eq!(
            action,
            Action::Browse {
                epoch: 1,
                source: AVENUES[0],
                feed: 0,
                page: 0,
            }
        );
        // Tab again returns to the Library.
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.view, View::Home);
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

    fn hit(src: Source, seeders: u64) -> Hit {
        Hit {
            source: src,
            name: "x".into(),
            seeders,
            leechers: 0,
            size: "1 GiB".into(),
            info: None,
            magnet: crate::search::Magnet::Ready("magnet:?x".into()),
        }
    }

    fn outcome(hits: Vec<Hit>, more: bool) -> Outcome {
        Outcome {
            source: Source::Apibay,
            hits,
            error: None,
            more,
        }
    }

    #[test]
    fn explore_browse_loads_and_drops_stale() {
        let mut app = App::new();

        // `/` opens Explore in search-input focus and loads the default feed
        // (epoch 1, avenue 0, feed 0, page 0).
        let action = app.on_key(key(KeyCode::Char('/')));
        assert_eq!(app.view, View::Explore);
        assert_eq!(app.explore.focus, ExploreFocus::Search);
        assert_eq!(
            action,
            Action::Browse {
                epoch: 1,
                source: AVENUES[0],
                feed: 0,
                page: 0,
            }
        );

        // Results arrive for epoch 1 in source order (no re-sort).
        app.set_explore_results(
            1,
            0,
            outcome(vec![hit(Source::Apibay, 5), hit(Source::Apibay, 50)], false),
        );
        assert_eq!(app.explore.hits.len(), 2);
        assert_eq!(app.explore.hits[0].seeders, 5); // preserved source order
        assert!(app.explore.status.contains("2 items"));
        assert!(!app.explore.busy);

        // A late response from a superseded epoch is ignored.
        app.set_explore_results(0, 0, outcome(vec![hit(Source::Apibay, 999)], false));
        assert_eq!(app.explore.hits.len(), 2); // unchanged
    }

    #[test]
    fn explore_paginates_on_scroll_to_bottom() {
        let mut app = App::new();
        app.enter_explore(false); // epoch 1, page 0
                                  // Page 0 with `more` → another page is available.
        app.set_explore_results(1, 0, outcome(vec![hit(Source::Apibay, 9)], true));
        assert!(app.explore.more);
        assert!(app.explore.status.contains("more"));

        // Cursor is on the only (last) row; pressing j fetches page 1.
        let action = app.on_key(key(KeyCode::Char('j')));
        assert_eq!(
            action,
            Action::Browse {
                epoch: 1, // same epoch — an append, not a fresh load
                source: AVENUES[0],
                feed: 0,
                page: 1,
            }
        );
        assert!(app.explore.busy);

        // Page 1 appends (no further pages).
        app.set_explore_results(1, 1, outcome(vec![hit(Source::Apibay, 4)], false));
        assert_eq!(app.explore.hits.len(), 2);
        assert!(!app.explore.more);

        // At the end with no more pages, j just stops — no fetch.
        app.explore.sel = 1;
        assert_eq!(app.on_key(key(KeyCode::Char('j'))), Action::None);
    }

    #[test]
    fn explore_wheel_scrolls_offset_not_cursor_and_routes_by_pane() {
        use ratatui::layout::Rect;
        let mut app = App::new();
        app.enter_explore(false); // TPB; rail = full category tree
        app.explore.hits = (0..30).map(|i| hit(Source::Apibay, i)).collect();
        app.explore.sel = 2;
        app.explore.results_rows = 5;
        app.explore.rail_rows = 5;
        // Left rail vs right results panes (as the renderer would record them).
        app.hot.explore_rail_area = Some(Rect::new(0, 4, 20, 10));
        app.hot.table_area = Some(Rect::new(30, 4, 40, 10));

        let wheel_down_at = |col: u16| MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: col,
            row: 6,
            modifiers: KeyModifiers::NONE,
        };

        // Wheel over the results pane scrolls the results offset, cursor stays.
        app.on_mouse(wheel_down_at(40));
        assert_eq!(app.explore.results_offset, 3); // STEP = 3
        assert_eq!(app.explore.sel, 2); // cursor unmoved
        assert_eq!(app.explore.rail_offset, 0); // rail untouched

        // Wheel over the left rail scrolls the rail, not the results.
        app.on_mouse(wheel_down_at(5));
        assert_eq!(app.explore.rail_offset, 3);
        assert_eq!(app.explore.results_offset, 3); // results untouched
        assert_eq!(app.explore.rail, 0); // rail cursor unmoved
    }

    #[test]
    fn explore_search_within_avenue_and_add_hit() {
        let mut app = App::new();
        app.enter_explore(true); // Explore, search focus, epoch 1
        for c in "linux".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        // Enter dispatches a search scoped to the active avenue (epoch bumps).
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::ExploreSearch {
                epoch: 2,
                source: AVENUES[0],
                query: "linux".into(),
                page: 0,
            }
        );
        assert_eq!(app.explore.focus, ExploreFocus::Results);

        app.set_explore_results(2, 0, outcome(vec![hit(Source::Apibay, 7)], false));
        assert!(app.explore.status.contains("1 results"));

        // Enter on a result opens its info page (does NOT add directly).
        assert_eq!(app.on_key(key(KeyCode::Enter)), Action::None);
        assert_eq!(app.view, View::HitDetail);

        // On the info page, Enter/Download adds it to the library.
        assert_eq!(app.on_key(key(KeyCode::Enter)), Action::AddHit(0));
        // Once recorded as added, Download is a no-op.
        app.explore.added.insert(0);
        assert_eq!(app.on_key(key(KeyCode::Enter)), Action::None);

        // Esc returns to the results, then back to the Library.
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.view, View::Explore);
    }

    #[test]
    fn explore_double_click_opens_hit_detail() {
        let mut app = App::new();
        app.enter_explore(false);
        app.explore.hits = vec![hit(Source::Apibay, 1), hit(Source::Apibay, 2)];
        app.explore.results_rows = 8;
        app.hot.table_area = Some(ratatui::layout::Rect::new(0, 0, 40, 12));
        app.hot.table_rows_y0 = 2;

        let click = |row: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row,
            modifiers: KeyModifiers::NONE,
        };
        // First click selects row 1 (no detail).
        app.on_mouse(click(3)); // visible row 1 → idx 1
        assert_eq!(app.explore.sel, 1);
        assert_eq!(app.view, View::Explore);
        // Second click on the same row opens its info page.
        app.on_mouse(click(3));
        assert_eq!(app.view, View::HitDetail);
    }

    #[test]
    fn explore_avenue_switch_resets_feed() {
        let mut app = App::new();
        app.enter_explore(false);
        // `]` advances to avenue 1 (YTS), loading its feed 0 with a fresh epoch.
        let action = app.on_key(key(KeyCode::Char(']')));
        assert_eq!(app.explore.avenue, 1);
        assert_eq!(
            action,
            Action::Browse {
                epoch: 2,
                source: AVENUES[1],
                feed: 0,
                page: 0,
            }
        );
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
