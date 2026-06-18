# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-06-18

First release.

A pure-Rust BitTorrent client for friend-to-friend sharing of large files via
magnet links. CLI + auto-starting daemon + mouse-driven TUI. macOS + Linux.

### Added

- **Share → magnet → download** flow: `seeder share` creates a torrent and seeds
  in place; paste a magnet link to fetch it.
- Background **daemon** (`seederd`) over a Unix domain socket; auto-starts on the
  first command.
- **TUI**: sortable live table with progress bars, **seeding activity** (upload
  rate + recent-activity sparkline + share ratio), filter tabs/sidebar, a detail
  inspector (Overview / Files / Peers / Trackers), open/reveal downloads, and
  full mouse support.
- **NAT traversal**: UPnP-IGD + NAT-PMP/PCP port mapping, STUN-based CGNAT
  detection, DHT + PEX + LSD discovery, and a plain reachability verdict.
- **Relay role** for the CGNAT case: a store-and-forward public seed with an
  egress cap, an allow-list, and a retention TTL.
- Durable all-time stats (down/up + ratio), an `ls --filter` expression
  language, magnet QR codes + clipboard copy, per-file selection, and
  desktop completion notifications.

Install with `cargo install seeder`.

[0.1.0]: https://github.com/zemse/seeder/releases/tag/v0.1.0
