# seeder — project notes for Claude

A pure-Rust BitTorrent client (CLI + daemon + TUI) for friend-to-friend
sharing of large files via magnet links. macOS + Linux.

## Orientation

- `PLAN.md` — milestones (M0–M7) and full design.
- `RESEARCH.md` — the design research behind it.
- `TASKS.md` — the live backlog. Check items off only when verifiably done.
- `docs/` — deep-dives (`hard-nat-spike.md`, `gui-research.md`, …).
- Layout: this is a **Cargo workspace**. The `seeder` binary is at the repo
  root (`src/cli.rs` CLI, `src/daemon/` axum-over-Unix-socket daemon,
  `src/engine.rs` librqbit wrapper, `src/tui/` ratatui UI, `src/protocol.rs`
  IPC contract). Library crates live under `crates/`:
  - `crates/apibay` — async, fault-tolerant client for the apibay JSON API
    (the backend behind The Pirate Bay + mirrors). Lenient deserialization so
    API changes degrade to defaults instead of panicking; configurable base URL.
  - `crates/yts` — async client for the YTS/YIFY movie-torrent JSON API
    (`yts.mx/api/v2`); same lenient-typing pattern. Movies only.
  - `crates/1337x` — async client for 1337x (crate name `x1337` — Rust crate
    names can't start with a digit). No JSON API, so it scrapes HTML via
    `scraper`; detects Cloudflare challenges and returns a clean `Blocked`
    error. 1337x is Cloudflare-gated, so it only works from un-gated networks.
  - All three source crates expose `Client::with_base_url(...)` and a
    `.magnet()` builder; designed to feed magnets straight into `seeder`.

## Engine dependency — ikatson/rqbit (librqbit)

The BitTorrent engine is [`librqbit`](https://github.com/ikatson/rqbit). We
embed it as a library and bring our own HTTP/IPC, TUI, NAT layer, and stats.

**We depend on it heavily, so treat it as a place we can give back.** When we
hit a limitation, a missing accessor, a bug, or an API that forces an awkward
workaround in `src/engine.rs`, consider an upstream contribution rather than
just working around it. Follow the global CLAUDE.md "Upstream Contributions"
flow: flag it, explain why it matters, ask before opening anything — and when
we do open a PR there, **no Claude co-author trailer** (public repo).

Prior art: issue [ikatson/rqbit#609](https://github.com/ikatson/rqbit/issues/609)
+ PR [#610](https://github.com/ikatson/rqbit/pull/610) (public `output_folder()`
accessor). The `librqbit-9-bump` branch tracks the librqbit 9.x upgrade that
unblocks µTP (BEP 29) and IPv6.
