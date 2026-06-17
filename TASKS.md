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
- [~] IPv6 dual-stack listener (detection + reporting done; full v6 peer listener pending librqbit support)
- [x] CGNAT detection (WAN-IP vs public-IP) banner
- [x] Confirm DHT + PEX + LSD active

## M5 — Relay role (public seed) ✅
- [x] `relay start/stop/status` toggling the daemon relay role
- [x] `relay config get/set/list/edit` → `[relay]`
- [x] On enable: bind public + advertise announce_ip, disable UPnP + idle-shutdown
- [ ] Apply retention + egress_cap + allow list

## M6 — Hard-NAT (stretch) — spike done, impl deferred
- [ ] Spike BEP 55 holepunch on librqbit-utp
- [~] BEP 55 holepunch over µTP — BLOCKED on engine (no µTP in 8.1). See docs/hard-nat-spike.md
- [~] TURN-style live byte relay — deferred (separate infra; M5 relay covers the practical case)
- [~] Web-seed (BEP 19) — BLOCKED: librqbit 8.1 has no url-list support. See spike.

## M7 — Polish ✅
- [x] QR code for magnets + clipboard copy
- [x] Bandwidth limits — global done (live, config.limits); per-torrent partial (librqbit sets per-torrent only at add time)
- [x] Completion notifications
- [x] File-selection UI (per-file priority)
- [x] `ls --filter` stig-style expression language
- [x] Packaging: prebuilt macOS + Linux binaries; whitelist files for crates.io
- [x] README quickstart
