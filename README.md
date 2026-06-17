# seeder

A pure-Rust BitTorrent client for **easy friend-to-friend sharing of large
files** — photo libraries, drone footage, anything over a few GB — via magnet
links, with no paid host in the middle. One binary that is a **CLI**, a
background **daemon**, and a mouse-driven **TUI**.

Built on [`librqbit`](https://github.com/ikatson/rqbit) for the BitTorrent
engine, with our own NAT-traversal layer, durable stats, a relay role, and a
ratatui terminal UI.

> Platforms: **macOS + Linux**. See `PLAN.md` / `RESEARCH.md` for the full
> design and `docs/` for deep-dives.

## Quickstart

```sh
# Share a folder or file → prints a magnet link and starts seeding
seeder share ~/DroneShots/
# magnet:?xt=urn:btih:…&dn=DroneShots

# Your friend fetches it (the daemon auto-starts on first use)
seeder "magnet:?xt=urn:btih:…"

# Watch progress
seeder ls
seeder status --watch

# Open the full-screen TUI (mouse + keyboard)
seeder
```

That's the whole flow: **no account, no upload to a third party.** The data
stays on your disk and is pulled peer-to-peer; the magnet link *is* the share.

## How it works

`seeder` runs a small background **daemon** (`seederd`) that owns the torrent
engine, DHT, peers, and disk. The CLI and TUI are thin clients that talk to it
over a Unix domain socket (HTTP/JSON, `0600`, no open TCP port). The daemon
**auto-starts on first command** — you never manage it directly, though you can:

```sh
seeder daemon start|stop|status|restart
```

### NAT traversal

Home users usually aren't publicly reachable. `seeder` layers the standard
mitigations and tells you where you stand (`seeder daemon status`, or the TUI
top bar):

- **UPnP-IGD** + **NAT-PMP/PCP** port mapping at startup (auto-renewed).
- **STUN** public-IP discovery to detect **CGNAT / double-NAT** (the case that
  can't be port-forwarded).
- **DHT + PEX + LSD** for trackerless discovery — the magnet is all you need.
- A reachability verdict: `✓ reachable`, `⚠ CGNAT`, or `? unknown`.

For the hard case (both friends behind CGNAT), run a **relay** on any public
host (see below). Live UDP hole-punching is scoped but deferred — see
`docs/hard-nat-spike.md`.

### Relay mode (optional, for the CGNAT case)

The same binary on a public host (e.g. a cheap VPS or EC2) becomes an always-on
store-and-forward seed. Because it has a public IP, both NAT'd friends reach it
via outbound connections, and it **decouples their online times** (A uploads,
goes offline; B downloads later).

```sh
seeder relay config set announce_ip 52.x.x.x
seeder relay config set egress_cap 500G     # cloud egress costs money — cap it
seeder relay start
seeder "magnet:?xt=urn:btih:…"               # relay joins the swarm and re-seeds
seeder relay status
```

It disables UPnP (the cloud firewall is the gate), enforces the egress cap
(halts seeding when reached), and honours an `allow` list so it isn't an open
relay. Open the `listen_ports` range (TCP **and** UDP) in the security group.

## Common commands

```sh
seeder add <magnet|url|.torrent> [--paused] [--dir P] [--files REGEX] [--peer ADDR]
seeder ls [--filter "seeds>5 & ratio<1"] [--sort size] [--json]
seeder info <id>
seeder files <id> [--only REGEX] [--priority IDX:skip|normal]
seeder magnet <id> [--qr] [--copy]          # print / show QR / copy to clipboard
seeder stats [<id>]                          # durable all-time down/up + ratio
seeder pause|resume <id|all>
seeder remove <id> [--with-data]
seeder config get|set|list|edit
```

`ls --filter` understands a small expression language over `name`, `state`,
`size`, `progress`, `down`, `up`, `seeds`, `peers`, `ratio` with
`> < >= <= = != ~` and `&` / `|`.

## TUI

Run `seeder` with no arguments. Home shows a sortable table with live progress
bars, filter tabs/sidebar, and a top bar with global speeds, DHT nodes, NAT
status, and all-time totals. `Enter` opens a detail inspector
(Overview / Files / Peers / Trackers). Full mouse support: click tabs, rows,
and column headers to sort; scroll wheel; `a` adds a magnet.

Keys: `j/k` move · `Enter` details · `Esc` back · `a` add · `p` pause/resume ·
`r` remove · `M` magnet · `s` sort · `Tab` filter · `q` quit.

## Config

Everything lives under `~/.seeder/` (override with `$SEEDER_HOME`):
`config.toml`, `data/` (stats.db + session state), `logs/`, `run/`. Set
`$SEEDER_LOG` (e.g. `seeder=debug`) for diagnostics.

## Install

```sh
cargo install --path .      # from a checkout
```

Prebuilt macOS + Linux binaries are attached to GitHub releases.

## License

Apache-2.0
