# Torrent client UI research

Design teardown of established BitTorrent clients, to inform seeder's TUI — what
they lay out, what data they surface, and the philosophy behind each. Based on
firsthand inspection of current screenshots (uTorrent 3.6, qBittorrent 5.0.1,
Transmission 4.0.5, stig). Screenshots kept locally under
`docs/research-shots/` (third-party, gitignored).

## The shared skeleton

Almost every desktop client converges on the same four-zone layout:

1. **Top** — menu + icon toolbar (add, start, pause, remove, settings) + search.
2. **Left sidebar** — faceted filters with live counts (status / category / tag /
   tracker). Optional; minimalist clients drop it for a dropdown.
3. **Center** — the torrent list. Either a dense sortable **table** (uTorrent,
   qBittorrent, stig) or a multi-line **card list** (Transmission).
4. **Bottom** — a per-torrent **detail pane** with tabs (Info/General, Files,
   Peers, Trackers, Speed/Graph) + a global **status bar** (DHT health, total
   ↓/↑ throughput) pinned to the very bottom.

The constant across all of them: **current ↓ and ↑ speed are always on screen
twice** — per-torrent (column or inline) and globally (status bar). Speed is
treated as the primary signal of liveness, never buried.

## Per-client

### uTorrent 3.6 — dense Windows utilitarian
- Table columns: `# · Name · Size · Status · Down Speed · Up Speed · ETA ·
  Seeds/Peers`. Status is text ("Downloading 3.5%").
- Sidebar = simple category tree (Torrents, Labels, Feeds, Devices) with counts.
- Bottom Info tab is data-dense: a Transfer block (Time Elapsed, Remaining,
  Downloaded, Uploaded, Seeds, Peers, **Up/Down Speed**, **Share Ratio**, Wasted)
  and a General block (Save As, Total Size, Pieces, Created On/By).
- Status bar: `DHT: 765 nodes · D: 3.0 MB/s T: 107 MB · U: 16.6 KB/s T: 1.2 MB`
  — note it shows **current rate AND cumulative session total** side by side.
- Philosophy: cram everything useful into one window; assume a power user who
  reads tables. Information density over whitespace.

### qBittorrent 5.0.1 — info-maximal, faceted
- Richest of all. Sidebar has four labelled sections — **STATUS** (All,
  Downloading, Seeding, Completed, Resumed, Paused, Active, Inactive, Stalled,
  Stalled Up/Down, Checking, Moving, Errored), **CATEGORIES**, **TAGS**,
  **TRACKERS** — every entry with a live count.
- Table: `Name · Size · Progress(bar+%) · Status · Seeds · Peers · Down · Up ·
  ETA`, rows color-coded by state (green=down, blue=complete).
- Detail tabs: General / Trackers / Peers / HTTP Sources / Content. General
  shows a **piece-availability map** (red/green bar) plus Transfer
  (Time Active, Down/Up Speed, **Share Ratio**, Popularity, Reannounce,
  Connections, Seeds/Peers, Wasted, Last Seen Complete) and Information
  (Total Size, Added On, **Info Hash v1/v2**, Save Path, Pieces, Created).
- Philosophy: expose every BitTorrent-level fact; let users slice the swarm by
  any dimension. Built for seeders/ratio-watchers and large libraries.

### Transmission 4.0.5 — minimalist card list
- No table, no sidebar tree. Each torrent is a **multi-line cell**: bold name →
  `160.5 MB of 977.6 MB (16.4%) - 1 minute left` → progress bar →
  `Downloading from 115 webseeds - 44.38 MB/s ▼ 0 kB/s ▲`.
- Top: tiny toolbar (Open, ▶, ⏸, −, Properties) + a single `Show: [All ▾]`
  filter + search. Status bar: turtle/hare speed-limit toggles, global
  `↓ 44.38 MB/s · ↑ 0 kB/s · Ratio 0.00`.
- Philosophy: progressive disclosure. Show the one-line story per torrent
  (name, progress, ETA, live rates) and hide everything else behind Properties.
  Calm, legible, Mac/GNOME-native.

### stig — TUI (the model closest to ours)
- Title bar = server id + **keybinding hints** (`<:> Prompt  <q> Quit  <F1>
  Help`), vim-style `:` command prompt.
- A row of **filter tabs with counts** (active, complete, downloading,
  stopped…) — these are saved filter expressions, the same idea as our
  `--filter` language and tab bar.
- Sortable columns with `↑/↓` indicators: `Size · Dn · Up · Seeds · Peers ·
  Status · ETA · ↓B/s · ↑B/s · Name`, progress drawn as a bar behind Name.
- Status bar: `torrents: 1 downloading, 1 stopped · Free: 16.7 GB · <global
  speed>`.
- Philosophy: keyboard-first, expression-driven, dense but flat (no mouse
  needed). Disk-free space is surfaced — a nice touch for large-file sharing.

## Cross-cutting takeaways

- **Speed = liveness.** Up/down rate appears per-row and globally everywhere.
  A seeding torrent uploading right now must *read* as active, not idle.
- **Share ratio** is a first-class seeding metric in every full client
  (uTorrent, qBittorrent, Transmission status bar). Seeders care about it.
- **Counts on filters.** Sidebar/tab entries always show `(n)` so you see the
  shape of your library at a glance.
- **Two-level detail.** Scannable list up top, deep per-torrent facts in a
  tabbed pane below — never one giant flat view.
- **Color encodes state**, not decoration: green downloading, blue/grey done,
  red error. Consistent across clients.
- **Status bar is sacred**: DHT node count + aggregate throughput (+ free disk
  in TUIs) pinned bottom, always visible.
- **Progress is visual** (a bar), never just a number.

## Implications for seeder's TUI

Where we already align: filter tabs + sidebar counts, sortable table, inline
progress bars, bottom detail tabs (Overview/Files/Peers/Trackers), a status top
bar with DHT + global ↓/↑ — this matches the converged skeleton well.

Gaps worth closing (highest-value first):
1. **Make seeding activity legible (see `TASKS.md`).** Today the table shows the
   Up column only when `up_bps > 0` and otherwise reuses the Down column for the
   word "Seeding", so an idle-but-ready seed and an actively-uploading seed look
   alike. Follow the field: a dedicated, always-present **Up Speed** reading per
   row (e.g. `↑ 8.6 KB/s` while seeding, `↑ 0 B/s` when idle) + a short upload
   **sparkline / recent history**, plus per-torrent + session upload totals like
   uTorrent's `U: rate T: total`.
2. **Surface share ratio** per torrent (have the bytes already) — the headline
   metric for a seed-focused tool.
3. **Availability / piece map** in the detail Overview (qBittorrent-style) once
   the engine exposes it.
4. **Free disk space** in the status bar (stig) — apt for big-file sharing.
5. Keep our keybind hint bar and `a`/`o`/`f` discoverability — that's the stig
   strength.

Design stance for seeder: lean **Transmission-calm by default, qBittorrent-deep
on demand**. The Home table stays scannable (name, progress, state, ↓, ↑, ratio);
everything heavy lives one keystroke away in the detail pane. We're a
friend-to-friend *sharing* tool, so the upload/seeding story should be at least
as prominent as the download story — the opposite of the leech-centric default
most clients ship with.
