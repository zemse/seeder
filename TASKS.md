# TASKS

Backlog for `seeder`. Milestones mirror PLAN.md; check an item off only when it
is verifiably done (built/tested/observed). See PLAN.md for full detail.

## M0 — Skeleton
- [x] `cargo init` (Rust 2021, `main` branch), `seeder` binary
- [x] `clap` (derive) CLI scaffold — all subcommands stubbed
- [x] `~/.seeder/` layout + `$SEEDER_HOME` override (`paths.rs`)
- [x] Config load/save: TOML round-trip of `config.toml` (`config.rs`, atomic write)
- [x] `tracing` logging scaffold (`logging.rs`; file sink wired in M1)
- [x] **Done:** `seeder --help`, `version`, `config get/set/list` work; config round-trips

## M1 — Daemon + IPC ✅
- [x] `seederd` HTTP/JSON over `axum` + `tokio::net::UnixListener` (`run/seeder.sock`, `0600`)
- [x] Endpoints: add, ls, status, pause/resume, remove, info, share, health, shutdown
- [x] SSE / chunked live-stats stream endpoint
- [x] Auto-start-on-first-command: connect → spawn detached (`setsid`) → readiness poll
- [x] Single-instance lock (flock-on-pidfile)
- [x] Graceful shutdown (`tokio::signal` → `CancellationToken` → unlink socket/PID)
- [x] `seeder daemon start/stop/status/restart`

## M2 — Engine wired through the daemon ✅
- [x] Embed librqbit `Session` (DHT, persistence, `listen_port_range`)
- [x] `add` / `share` / `ls` / `status` / pause / resume / remove(+data)
- [x] Resume across daemon restarts (fastresume)
- [x] Stats sampler → `data/stats.db` (SQLite, reset-safe cumulative down/up)
- [x] `seeder stats` command

## M3 — TUI ✅
- [x] Home: tabs + sidebar + sortable table + inline progress bars
- [x] Detail inspector: Overview / Files / Peers / Trackers
- [x] Full mouse: hit-testing, click-select, header sort, wheel scroll
- [x] Live updates via SSE stats stream
- [x] Add-magnet popup; stats in top bar + Overview chart

## M4 — NAT traversal ✅
- [x] UPnP (`igd-next`) + PCP/NAT-PMP (`crab-nat`) at startup + lease renewal
- [x] Surface mapped port + reachability in UI
- [~] IPv6 dual-stack listener (detection + reporting done; full v6 peer
      listener unblocked by the `librqbit-9-bump` branch — librqbit 9 binds
      dual-stack via `librqbit-dualstack-sockets`. Lands when 9.x stabilises.)
- [x] CGNAT detection (WAN-IP vs public-IP) banner
- [x] Confirm DHT + PEX + LSD active

## M5 — Relay role (public seed) ✅
- [x] `relay start/stop/status` toggling the daemon relay role
- [x] `relay config get/set/list/edit` → `[relay]`
- [x] On enable: bind public + advertise announce_ip, disable UPnP + idle-shutdown
- [x] Apply retention + egress_cap + allow list (egress cap halts seeding;
      allow-list 403s disallowed adds; `relay.retention` expires re-seeded data
      via the sampler — `enforce_retention` + `torrents_completed_before`)

## M6 — Hard-NAT (stretch) — engine unblocked on a branch
- [x] Spike BEP 55 holepunch on librqbit-utp — done: the `librqbit-9-bump`
      branch upgrades to librqbit 9.0.0-rc.0, which integrates `librqbit-utp`
      (BEP 29 µTP) and binds the listener `TcpAndUtp`. Builds, all 60 tests
      pass, live download verified. 9.x is still a PRE-RELEASE → not merged.
- [~] BEP 55 holepunch over µTP — engine prerequisite (µTP) now available on
      the branch; the holepunch/rendezvous layer itself is still a separate
      subsystem to build. See docs/hard-nat-spike.md.
- [~] TURN-style live byte relay — deferred (separate infra; M5 relay covers the practical case)
- [~] Web-seed (BEP 19) — was BLOCKED on librqbit 8.1; revisit on the 9.x
      branch (check url-list support before implementing).

## M7 — Polish ✅
- [x] QR code for magnets + clipboard copy
- [x] Bandwidth limits — global done (live, config.limits); per-torrent partial (librqbit sets per-torrent only at add time)
- [x] Completion notifications
- [x] File-selection UI (per-file priority)
- [x] `ls --filter` stig-style expression language
- [x] Packaging: prebuilt macOS + Linux binaries; whitelist files for crates.io
- [x] README quickstart
- [x] TUI open/reveal: `o` opens the data in the desktop app, `f` reveals it in
      Finder/file manager (`data_path` on `TorrentSummary`; `src/open.rs`)
- [x] TUI row hover highlight (crossterm any-motion → `App::hovered`)

## Backlog — TUI / CLI polish
- [x] **TUI redesign + Explore section** — cohesive `tui/theme.rs` palette
      (rounded panels, source/state colours, fine sub-cell progress bars), two
      top-level sections **Library**/**Explore** with a nav bar (`Tab` to
      switch). Explore browses three **avenues** (TPB / YTS / 1337x) with a
      per-avenue feed rail (TPB Top-100 by category, YTS latest, 1337x Top-100)
      plus avenue-scoped `/` search; stale responses dropped via an epoch
      counter. Added `x1337::Client::top100()` for the 1337x browse feed and a
      `browse()`/`search_one()` layer in `src/search.rs`.
- [x] Surface live **seeding activity** prominently — always-visible `↑ rate`
      per row + an 8-sample upload sparkline + a Ratio column (sortable), and
      share ratio in the detail Overview. Informed by `docs/gui-research.md`.
- [x] `info`/`remove`/`magnet` accept short info-hash prefixes like `add`
      (`Engine::resolve_id`: numeric id, full 40-hex, or unambiguous hex prefix)
- [x] Per-file open/reveal from the Detail → Files tab (`j/k` select a file,
      `o`/`f` act on it; whole-torrent otherwise)
- [x] Peek inside an archive — covered by the OS opener (`o`): Finder /
      Archive Utility lists `.zip`/`.tar` contents safely. Decided against a
      `zip` dependency for an in-TUI lister (not worth the weight).

## Upstream — librqbit
- [x] Filed: public accessor for a torrent's resolved output folder on
      `ManagedTorrent` (`shared().options.output_folder` is `pub(crate)`; still
      so in 9.0.0-rc.0). → ikatson/rqbit#609. Offered to send a PR; follow up
      if they're receptive. Until it lands we reconstruct paths from the
      session download dir (wrong only for per-torrent output_folder overrides).
