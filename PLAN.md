# PLAN — `seeder`

A pure-Rust BitTorrent client for **easy friend-to-friend sharing of large files** (photo
libraries, drone footage, >10 GB) via magnet links — no paid host. Ships as a single binary
`seeder` with a **background daemon** + a **thin CLI** + a **mouse-driven TUI**.

See `RESEARCH.md` for the protocol, NAT, GUI-design, and daemon-architecture research behind
these choices.

> **Status:** M0–M5 and M7 implemented and verified; M6 (hard-NAT) delivered as a
> scoping spike with the engine-blocked items deferred (`docs/hard-nat-spike.md`).
> Engine pinned to **librqbit 8.1.1** (TCP-only; no µTP/BEP55/BEP19 — see spike).
> 52 unit tests; two-instance transfers, stats persistence, NAT/STUN, relay
> egress-cap, and the TUI all verified end-to-end. See `TASKS.md` for the
> per-item checklist.

---

## Product shape

`seeder` is one binary that behaves as three things:

1. **CLI** — `seeder add/ls/status/pause/...` for quick scripted/one-shot actions.
2. **Daemon** — a long-lived background process that owns the librqbit `Session` (peers, DHT,
   disk, seeding). It keeps torrents alive after the CLI/TUI exits.
3. **TUI** — `seeder` with no args opens a full-screen, mouse-driven UI over the daemon.

**The magic line:** `seeder <magnet>` "just works" — if the daemon isn't running, the CLI
**auto-starts it in the background**, then adds the magnet and starts downloading. The user
never thinks about the daemon.

### Goal / non-goals
- **Goal:** `seeder share ~/DroneShots/` → prints a magnet + seeds; friend runs
  `seeder <magnet>` → downloads, NAT handled as transparently as possible.
- **Non-goals (v1):** public-tracker discovery UX, RSS/automation, media streaming, BitTorrent
  v2, IPFS, an operated relay (deferred/optional later).
- **Platforms (v1):** macOS + Linux only. Windows out of scope (smaller NAT/socket/terminal
  surface; lets us use `tokio::net::UnixListener` natively).
- **Engine (locked):** **librqbit 8.1.x** embedded as a library; our own ratatui TUI. librqbit
  is library-first, so we drive its `Session` and own all UX + the NAT layer it doesn't cover.

---

## Architecture: daemon + thin client

The proven pattern across transmission/deluge/rqbit/tailscale is a **daemon + thin client**.
We adopt the modern rqbit/tailscale variant: **HTTP/JSON over a Unix domain socket.**

```
   seeder CLI ─┐                         ┌─ owns librqbit Session (peers, DHT, disk, seeding)
   seeder TUI ─┼─► Unix socket (HTTP) ─► │  + NAT manager (UPnP/PCP, CGNAT detect)
   (thin)      ┘   seeder.sock           └─ seederd (daemon)
                   + SSE live-stats stream
```

- **IPC:** `axum` HTTP/JSON served on `tokio::net::UnixListener` at
  `$XDG_RUNTIME_DIR/seeder/seeder.sock` (macOS fallback: cache/temp dir — keep path <104 chars).
  Local-only, secured by file permissions (`0600`), no open TCP port, no firewall prompt.
  A **Server-Sent-Events / chunked endpoint** pushes live stats so the TUI/`status` get real-time
  speeds without polling. (Rust-to-Rust alternative considered: `tarpc` over the socket — we pick
  HTTP for curl-ability/debuggability.)
- **Auto-start on first command (ollama/rqbit style):** every CLI invocation first *tries to
  connect* to the socket. On failure, re-exec our own binary as a hidden `seeder __daemon`
  subcommand, **detached** (`std::process::Command` + `pre_exec(setsid)`, stdio → log file; or the
  `daemonize` crate), then **poll the socket for readiness** (~1–3 s backoff) and proceed. Liveness
  is tested by connecting, not by trusting a PID file.
- **Single-instance lock:** flock-on-pidfile (`single-instance` / `pidfile-rs`): held lock ⇒
  running; stale file with free lock ⇒ crashed, safe to reclaim.
- **Graceful lifecycle:** `tokio::signal` (SIGINT/SIGTERM) → `CancellationToken` → stop torrent
  tasks → persist session → remove socket + PID. Optional **idle auto-shutdown**: exit after N min
  with no connected clients and no active torrents (configurable; off by default so seeding persists).
- **Single app directory `~/.seeder/`** (override with `$SEEDER_HOME`), same path on macOS and
  Linux. We use one home-dir dotfolder — the cargo / rustup / ollama / aws / docker convention —
  rather than split XDG dirs, so everything is in one predictable, easy-to-sync place:
  ```
  ~/.seeder/                      ($SEEDER_HOME to override)
  ├── config.toml                 # settings; daemon is sole writer, atomic rewrite (no CLI↔daemon race)
  ├── data/
  │   ├── stats.db                # SQLite: per-torrent + global down/up totals + time-series (see Stats)
  │   └── session/                # librqbit fastresume / session persistence
  ├── logs/
  │   └── seederd.log
  └── run/
      ├── seeder.sock             # Unix socket (or $XDG_RUNTIME_DIR/seeder/ if set, for tmpfs cleanup)
      └── seederd.pid
  ```
  Config is **TOML** (Rust-ecosystem default). The daemon is the single writer; `config set` /
  `relay config set` send the change over the socket and the daemon rewrites `config.toml`
  atomically.

### Config file shape (`~/.seeder/config.toml`)
```toml
download_dir   = "~/Downloads"        # defaults to the OS Downloads folder
listen_ports   = "4240-4250"
idle_shutdown  = "off"            # off keeps seeding; or e.g. "30m"
[limits]
download = "unlimited"
upload   = "unlimited"
[stats]
sample_interval = "10s"           # how often the daemon samples down/up counters
retention       = "raw:7d,hourly" # keep raw samples 7d, then hourly rollups (lifetime totals kept forever)
[nat]
upnp = true                       # auto off when relay mode is on
[relay]                           # see "Relay mode"
enabled      = false
announce_ip  = ""                 # public / Elastic IP to advertise
bind         = "0.0.0.0"
retention    = "keep"             # keep | "after:2-copies" | "max:200G" | "ttl:7d"
egress_cap   = "unlimited"        # cost guard, e.g. "500G"
allow        = []                 # info-hashes / friend keys permitted (empty = open to anyone who has the magnet)
```

---

## CLI surface

`seeder [GLOBAL] <SUBCOMMAND>`. Built with `clap` (derive). Anything that needs the engine
auto-starts the daemon first.

```
seeder <magnet|url|.torrent>     # shorthand for `add` + start — "just works", auto-starts daemon
seeder                           # no args → open the TUI

# core
seeder add <src> [--paused] [--dir <path>] [--files <regex>]   # add (magnet/url/file); start unless --paused
seeder ls [--filter <expr>] [--sort <key>] [--json]            # list torrents (table or JSON)
seeder status [<id>] [--watch]                                 # overall daemon + per-torrent status; --watch streams
seeder pause <id|all>
seeder resume <id|all>
seeder remove <id> [--with-data]                               # forget; --with-data deletes files
seeder info <id>                                               # detailed: files, peers, trackers, hashes
seeder stats [<id>] [--since <dur>] [--json]                   # down/up totals, ratio, throughput (all-time + session)
seeder magnet <id>                                             # print the magnet link (copy/share)
seeder recheck <id>                                            # force hash recheck
seeder files <id> [--only <regex>] [--priority <id:level>...]  # list/select files & priorities

# sharing
seeder share <path> [--name <n>] [--tracker <url>...] [--no-seed]  # create torrent → print magnet → seed

# relay (turn a public host, e.g. EC2, into an always-on seed/relay)
seeder relay start                       # enable the relay role in the daemon (auto-starts daemon if down)
seeder relay stop                        # disable the relay role; daemon keeps running
seeder relay status                      # relay role: on/off, announce IP, relayed torrents, egress used
seeder relay config get|set|list|edit    # relay-specific settings (announce-ip, retention, egress cap, allowlist…)

# daemon control & config
seeder daemon start|stop|status|restart
seeder config get|set|list|edit          # download dir, listen ports, limits, NAT, idle-shutdown…
seeder version
```

- **`relay start/stop`** are thin calls to the running daemon that toggle a **relay role** (see
  "Relay mode" below) — they do **not** spawn a second process. If the daemon isn't running,
  `relay start` auto-starts it (same readiness-poll path as every other command) and then enables
  the role.
- **`config`** edits the global config; **`relay config`** edits the `[relay]` section. Both persist
  to the same on-disk config file (below) so settings survive daemon restarts.

- **`id`** accepts a numeric id (from `ls`) or an info-hash (librqbit `TorrentIdOrHash`).
- **`ls --filter`** uses a small expression language inspired by `stig`
  (`seeds>5 & ratio<1`, `name~drone`, `size>1G`) — power feature, can land after a basic
  status/name filter.
- All commands are thin: they make one HTTP call to the daemon and render the JSON response.

---

## TUI design

Mouse-driven, keyboard-first, modeled on **qBittorrent** (the gold-standard layout) distilled
to a terminal. ratatui + crossterm with `EnableMouseCapture`.

### Layout — Home (torrent list)

```
┌ seeder ──────────────────────────────────────────────────── ↓ 12.4 MB/s  ↑ 3.1 MB/s ┐
│ [ All ] Downloading  Seeding  Completed  Paused          ⟳ DHT: 412 nodes   ⚡ NAT: ok │  ← Tabs (click) + status bar
├──────────┬───────────────────────────────────────────────────────────────────────────┤
│ Filters  │  Name              Size    Progress           ↓        ↑    Seeds  Peers ETA │  ← sortable header (click)
│ ───────  │ ▸drone-shots-may  31.2 G  ███████░░░ 68%   11.2M/s   2.1M/s  3(7)  5(12) 14m │
│ All   42 │  family-photos    8.4 G   ██████████ 100% seeding   1.0M/s  —     2(4)   —  │
│ Active 5 │  ubuntu-24.04.iso 5.7 G   ███░░░░░░░ 31%    980k/s   120k/s  9(40) 8(60) 1h2m│  ← row select / click
│ Seeding 3│  …                                                                          │
│ Paused 1 │                                                                             │
│ ──────── │                                                                             │
│ Trackers │                                                                             │
│  dht  40 │                                                                             │
│  lan   2 │                                                                             │
├──────────┴───────────────────────────────────────────────────────────────────────────┤
│ a add  p pause  r remove  M magnet  / search  s sort  Enter details  ? help  q quit    │  ← keybar (clickable)
└────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Top bar:** global ↓/↑ speed, DHT node count, NAT/reachability indicator (✓ reachable / ⚠ CGNAT).
- **Tabs:** All / Downloading / Seeding / Completed / Paused (click or `1..5` / `Tab`).
- **Left sidebar (collapsible):** status counts + tracker groups (qBittorrent-style filter rail).
- **Table columns (default):** Name · Size · Progress(bar+%) · State · ↓ · ↑ · Seeds(X(Y)) ·
  Peers(X(Y)) · ETA. Columns toggleable; **click header to sort, click again to reverse**
  (stable secondary sort). `Seeds/Peers` shown as `connected(total)`.
- **Progress** rendered as an inline `Gauge`/`LineGauge` bar, color-coded by state.

### Layout — Torrent detail (drill-in on Enter / double-click)

Tabbed inspector (the convergent qBittorrent/Transmission/tremc set):

- **Overview** — pieces-downloaded bar + availability bar; time active, ETA, connections,
  seeds/peers, down/up speed, ratio, save path, sizes, info-hash, added/completed dates,
  a `Sparkline`/`Chart` speed graph.
- **Files** — tree with per-file progress bar + cyclable **priority** (Skip/Normal/High/Max),
  multi-select (visual + regex, tremc-style). Drives librqbit `update_only_files`.
- **Peers** — IP · Client · Flags · Progress · ↓ · ↑.
- **Trackers** — URL · Status · Seeds/Peers · Message.
- **Pieces** (optional) — piece map.
- Controls inline: pause/resume, recheck, copy magnet, set limits, remove(+data).

### Mouse support (the explicit ask)

- `EnableMouseCapture`; handle `MouseEventKind::{Down,Up,Drag,ScrollUp,ScrollDown}`; **ignore
  `Moved`** (it floods).
- **Hit-testing (ratatui idiom):** at render time, store each clickable region's `Rect` in app
  state (tabs, sidebar entries, table area, header cells, keybar, popup). On `Down`, test
  `Rect::contains(Position{x:col,y:row})` and dispatch.
- **Click-to-select row:** `row_idx = mouse.row − table_area.y − header_rows + TableState::offset()`.
- **Scroll wheel** over the list scrolls/`select_next`, updates `ScrollbarState`.
- **Click header cell** → sort by that column; **click tab/sidebar/keybar** → switch view/run action.

### Keybindings (vi/tremc-flavored)

`j/k`↕ · `g/G` top/bottom · `Enter`/`l` details · `Esc`/`h` back · `Space` select · `a` add ·
`p` pause/resume · `r` remove · `R` remove+data · `s` sort menu · `f` filter · `/` search ·
`M` copy magnet · `c` recheck · `←/→` file priority · `Tab` switch tab · `?` help · `q` quit.
Optional `:` command prompt (stig-style) for discoverability/scripting later.

### Widgets (all built into ratatui)
`Tabs`; stateful `Table` + `Scrollbar`; `Gauge`/`LineGauge` (progress); `Sparkline`/`Chart`
(speed graphs); `List`/`ListState` (sidebar); `Clear`+`Block`+`tui-input` (add-magnet popup).

### State / async architecture
Event task: `crossterm::event::EventStream` + `tokio::time::interval` tick via `tokio::select!`
→ `mpsc` → reducer-style `update(Action)` → `view(&app, frame)`. A separate task consumes the
daemon's **SSE stats stream** and pushes `Action::DataUpdate`. Redraw on input **and** on tick
(~250 ms–1 s) so live speeds refresh; never redraw on `Moved`. Render is fully separated from I/O.

---

## Verified librqbit API (8.1.1) — what the daemon codes against

Requires **tokio**. `Session::new*` and control methods are `async`; snapshot methods are
**sync and cheap** (safe each TUI/stats tick).

```rust
let session: Arc<Session> = Session::new_with_opts(download_dir, SessionOptions {
    disable_dht: false, persistence: Some(/* JSON folder */),
    enable_upnp_port_forwarding: true, listen_port_range: Some(4240..4250),
    ..Default::default()
}).await?;

// GET: friend's magnet auto-downloads (opts None = start now)
let h = session.add_torrent(AddTorrent::from_url(magnet), None).await?.into_handle().unwrap();
// AddTorrentResponse: Added(id,h) | AlreadyManaged(id,h) | ListOnly(..)

// SHARE: create + seed from a folder
let res = create_torrent(path, CreateTorrentOptions { trackers, ..Default::default() }).await?;
let magnet = format!("magnet:?xt=urn:btih:{}", res.info_hash());
session.add_torrent(AddTorrent::from_bytes(res.as_bytes()?),
    Some(AddTorrentOptions { output_folder: Some(parent), overwrite: true, ..Default::default() })).await?;

// TUI/stats tick (sync)
session.with_torrents(|it| for (id,h) in it {
    let s = h.stats(); // TorrentStats{ state, progress_bytes, total_bytes, uploaded_bytes, finished, error, live }
});

// control (async)
session.pause(&h).await?; session.unpause(&h).await?;
session.delete(id_or_hash, /*delete_files=*/false).await?;     // false=forget, true=delete data
session.update_only_files(&h, &set).await?;                    // file selection
```

Locked-in notes: magnet **auto-starts** with `opts=None`; **no single listen port** (use
`listen_port_range`); librqbit has **built-in UPnP** (our NAT layer adds PCP/NAT-PMP + CGNAT
detect + holepunch); `LiveStats` speed field names unconfirmed in docs — verify via `cargo doc`,
**fallback = compute speed from `progress_bytes` deltas per tick**; optional serde `Api` facade
(`api_torrent_list`/`api_stats_v1`/`api_torrent_action_*`) is handy to wrap behind the HTTP layer.

---

## Relay mode

A **relay** is the same `seeder` binary run on a public, always-reachable host (e.g. an EC2
instance) acting as an **always-on seed/super-peer**. Because it has a public IP, both NAT'd
friends reach it via plain outbound connections — it sidesteps NAT entirely and, crucially,
**decouples online times** (friend A uploads then goes offline; friend B downloads later). This
is store-and-forward, which fits large-file friend sharing better than a live TURN relay (which
needs both friends online at once; that's the M5 stretch).

**It's a role, not a separate process.** `seeder relay start` flips the daemon into relay
behavior via the socket API; `relay stop` flips it back. The daemon keeps running either way.

When the relay role is **on**, the daemon:
- binds `relay.bind` (`0.0.0.0`) and advertises `relay.announce_ip` (the public/Elastic IP) so
  peers and DHT see the right address;
- **disables UPnP** (no home router — the cloud firewall/security-group is the gate);
- **disables idle auto-shutdown** (a relay must stay up to keep seeding);
- applies `retention` (keep the data, or drop it `after:N-copies` / `max:<size>` / `ttl:<dur>`)
  and the `egress_cap` cost guard (stop uploading once the cap is hit);
- honors `allow` (info-hashes / friend keys) so it isn't an open relay for the whole internet —
  empty means "anyone with the magnet."

**Operator flow on a public host:**
```
seeder relay config set announce_ip 52.x.x.x     # the Elastic IP
seeder relay config set egress_cap 500G          # AWS egress costs ~$0.09/GB — cap it
seeder relay start                                # daemon comes up if needed, role enabled
seeder <magnet>                                   # relay joins the swarm, downloads, re-seeds
seeder relay status                               # mode, announce IP, torrents, egress used
```
Requires the security group to open the `listen_ports` range for **both TCP and UDP** (µTP/DHT
are UDP). See RESEARCH.md §9 for the EC2 setup checklist (Elastic IP, EBS sizing, egress cost).

## Stats & metrics

Durably record cumulative **downloaded (leeched)** and **uploaded (seeded)** bytes — per torrent
and globally — surviving daemon restarts *and* torrent removal, with enough granularity to show
the user today and to bolt on new measurement instruments later.

**Why our own store** (not librqbit's counters): `TorrentStats.uploaded_bytes`/`progress_bytes`
are per-session — they reset on restart and vanish when a torrent is removed. All-time accounting
needs independent, durable bookkeeping.

**How — a stats sampler in the daemon** (~every 5–10 s):
1. read `session.with_torrents()` → `stats()` for each torrent;
2. compute deltas since the last sample, **reset-safe**: if `current < last`, the engine counter
   reset (restart / re-add) → rebaseline and count `current` as the delta;
3. accumulate deltas into durable cumulative counters and append a time-series sample.

**Store — a single `~/.seeder/data/stats.db`** (SQLite via `rusqlite`, bundled): one file (matches
"a stats file"), queryable, time-series friendly, and extensible without schema churn. Wrapped
behind a `StatsStore` trait so the backend can change. Initial schema:
- `torrents(info_hash PK, name, size, added_at, completed_at, downloaded, uploaded, …)` — per-torrent
  lifetime totals + metadata; **kept even after the torrent is removed** from the session.
- `samples(ts, info_hash, cum_downloaded, cum_uploaded)` — periodic time-series for speed graphs and
  historical "data seeded over time."
- `totals(key, value)` — global all-time downloaded/uploaded since install (session figures derived
  at runtime).

**Surfaced via:**
- `seeder stats [--torrent <id>] [--since <dur>] [--json]` — totals, ratio, per-torrent breakdown,
  recent throughput.
- `seeder status` top line: session + all-time ↓/↑ and ratio.
- TUI: global ↓/↑/ratio in the top bar; per-torrent down/up/ratio in detail → Overview; a speed
  `Chart` fed from `samples`.
- **Future instruments** (peers-over-time, per-tracker contribution, relay egress/cost estimate,
  per-friend transfer) just add tables/queries — existing data is untouched.

**Retention:** lifetime totals kept forever (tiny). Optionally down-sample the high-frequency
`samples` table (e.g. raw for 7 days, hourly rollups beyond) to bound size — config `stats.retention`.

## Crate dependencies (initial)

```
# engine
librqbit                 # session, add/create/seed/magnet/DHT/persistence
librqbit-utp             # µTP transport (NAT / holepunch basis)
tokio                    # async runtime

# daemon / IPC
axum                     # HTTP/JSON over Unix socket (+ SSE stats stream)
hyper / reqwest          # client side of the socket (Unix connector)
daemonize                # detach background process (or std Command + setsid)
single-instance          # flock-based single-instance lock
directories              # XDG/macOS config/data/runtime dirs

# TUI
ratatui + crossterm      # UI + mouse
tui-input                # text input for add-magnet popup

# NAT (beyond librqbit's built-in UPnP)
igd-next                 # UPnP-IGD port mapping
crab-nat                 # NAT-PMP + PCP

# stats
rusqlite                 # bundled SQLite for ~/.seeder/data/stats.db (down/up totals + time-series)

# misc
clap                     # CLI (derive)
serde + serde_json + toml  # config (TOML), IPC payloads, session state
anyhow + thiserror       # errors
tracing + tracing-subscriber  # logs → file (never stdout; TUI owns terminal)
```
(Add `lava_torrent` only if we want torrent creation independent of librqbit; `mainline` only if
replacing librqbit's bundled DHT. Don't pull speculatively.)

---

## Milestones

### M0 — Skeleton ✅
- [x] `cargo init` (Rust 2021, `main` branch), `seeder` binary
- [x] `clap` (derive) CLI scaffold — all subcommands stubbed
- [x] `~/.seeder/` layout + `$SEEDER_HOME` override (config/data/logs/run dirs)
- [x] Config load/save: TOML round-trip of `config.toml`
- [x] `tracing` scaffold (`logging.rs`; `~/.seeder/logs/seederd.log` file sink wired in M1)
- [x] **Done:** `seeder --help` works; config round-trips on disk

### M1 — Daemon + IPC
- [ ] `seederd` HTTP/JSON over `axum` + `tokio::net::UnixListener` (`run/seeder.sock`, `0600`)
- [ ] Endpoints: add, ls, status, pause/resume, remove, info, share, health, shutdown
- [ ] SSE / chunked **live-stats stream** endpoint
- [ ] **Auto-start-on-first-command**: connect → spawn detached (`setsid`/`daemonize`) → readiness poll
- [ ] Single-instance lock (flock-on-pidfile)
- [ ] Graceful shutdown (`tokio::signal` → `CancellationToken` → unlink socket/PID)
- [ ] `seeder daemon start/stop/status/restart`
- [ ] **Done:** `daemon start/status/stop` work; a second `seeder ls` reuses the running daemon

### M2 — Engine wired through the daemon ✅
- [x] Embed librqbit `Session` (DHT on, persistence → `data/session/`, `listen_port_range`)
- [x] `add` — magnet/url/file auto-download (`AddTorrent` + `opts=None`)
- [x] `share` — `create_torrent` → print magnet → seed (overwrite existing data)
- [x] `ls` / `status` from `stats()`; pause / resume / remove(+data)
- [x] Resume across daemon restarts (fastresume)
- [x] **Stats sampler** → `data/stats.db` (SQLite, reset-safe cumulative down/up, per-torrent + global)
- [x] `seeder stats` command (totals, ratio, throughput)
- [ ] **Done:** `seeder <magnet>` downloads & `seeder share <dir>` seeds between two LAN machines;
      all-time down/up totals survive a daemon restart

### M3 — TUI ✅
- [x] Home: tabs + collapsible sidebar + sortable table + inline progress bars
- [x] Detail inspector: Overview / Files / Peers / Trackers tabs
- [x] **Full mouse**: `Rect`-store hit-testing, click-to-select row, header-click sort, wheel scroll,
      clickable tabs/sidebar/keybar
- [x] Live updates via the SSE stats stream
- [x] Add-magnet popup (`Clear`+`Block`+`tui-input`)
- [x] Surface stats: global ↓/↑/ratio in top bar; per-torrent down/up/ratio + speed `Chart` in Overview
- [ ] **Done:** entire share/get/manage flow driveable from the TUI with mouse + keyboard

### M4 — NAT traversal ✅
- [x] UPnP (`igd-next`) + PCP/NAT-PMP (`crab-nat`) port mapping in parallel at startup + lease renewal
- [x] Surface mapped port + reachability in the UI
- [~] IPv6 dual-stack listener (detection + reporting done; full v6 peer listener pending librqbit support)
- [x] **CGNAT detection** (WAN-IP vs public-IP) with a clear banner
- [x] Confirm DHT + PEX + LSD active (trackerless discovery)
- [ ] **Done:** two peers behind different single-NAT home routers transfer with no manual
      port-forwarding; CGNAT correctly detected/reported

### M5 — Relay role (public seed) ✅
- [x] `seeder relay start/stop/status` toggling the daemon relay role (no second process)
- [x] `seeder relay config get/set/list/edit` → `[relay]` in `config.toml`
- [ ] On enable: bind public + advertise `announce_ip`, disable UPnP + idle-shutdown
- [ ] Apply `retention` (keep / after:N-copies / max / ttl) + `egress_cap` cost guard + `allow` list
- [ ] **Done:** a `seeder` on EC2 (Elastic IP, ports open) seeds a magnet two NAT'd friends both
      download from, with the egress cap enforced

### M6 — Hard-NAT (stretch / later) — spike done, impl deferred
- [x] Spike: scope BEP 55 holepunch surgery (see docs/hard-nat-spike.md)
- [~] BEP 55 holepunch over µTP — BLOCKED: librqbit 8.1 is TCP-only (no µTP); needs librqbit 9.x + upstream hooks. See spike.
- [~] TURN-style live byte relay — deferred (separate infra; M5 store-and-forward relay covers the practical case)
- [~] Web-seed (BEP 19) — BLOCKED: librqbit 8.1 has no url-list support. See spike.
- [~] **Done (practical):** double-NAT covered by the M5 relay; live holepunch/TURN deferred (see spike)

### M7 — Polish ✅
- [x] QR code for magnets + clipboard copy
- [x] Bandwidth limits — global done (live, config.limits); per-torrent partial (librqbit sets per-torrent only at add time)
- [x] Completion notifications
- [x] File-selection UI (per-file priority)
- [x] `ls --filter` stig-style expression language
- [x] Packaging: prebuilt macOS + Linux binaries; whitelist files for any crates.io publish
- [x] README quickstart

---

## Decisions locked
- **Name:** `seeder` (single binary; CLI + daemon + TUI). ✓
- **Engine:** librqbit 8.1.x embedded. ✓  **Platforms:** macOS + Linux. ✓
- **IPC:** HTTP/JSON over a Unix socket via `axum`, with auto-start-on-first-command. ✓
- **`seeder <magnet>` auto-starts the daemon and downloads.** ✓  **Bare `seeder` opens the TUI.** ✓
- **On-disk layout:** single `~/.seeder/` app folder (`$SEEDER_HOME` override) holding `config.toml`,
  `data/` (stats.db + session), `logs/`, `run/`. Daemon is sole config writer. ✓
- **Stats:** durable down/up totals (per-torrent + global, restart-safe) in `~/.seeder/data/stats.db`
  (SQLite), sampled by the daemon, time-series ready for future instruments. ✓
- **Relay = a role inside the daemon**, toggled by `seeder relay start/stop`; store-and-forward public
  seed (M5). A live TURN-style relay is the harder M6 stretch. App stays fully useful P2P-only without
  any relay.

## Open questions
1. **Idle auto-shutdown** of the daemon — on by default (saves resources) or off (keeps seeding for
   friends)? Leaning **off by default**, configurable.
2. **`ls --filter` expression language** in v1, or start with a simple status/name filter and add the
   stig-style grammar in M6?
3. Per-torrent **default seed ratio / seeding time** limits in config — needed for v1 or later?

## Suggested next steps
1. Build **M0 + M1**: skeleton + daemon-over-socket with auto-start (no torrents yet) — get the
   client↔daemon plumbing solid first, since everything else rides on it.
2. Then **M2**: wire librqbit; prove `seeder <magnet>` and `seeder share` between two machines.
3. Then **M3** TUI on top of the SSE stats stream.
