# seeder

[![crates.io](https://img.shields.io/crates/v/seeder.svg)](https://crates.io/crates/seeder)
[![license](https://img.shields.io/crates/l/seeder.svg)](./LICENSE)

**Send big files to a friend, peer-to-peer, with no cloud in the middle.**

`seeder` is a pure-Rust BitTorrent client built for one job: sharing large files
— photo libraries, drone footage, datasets, anything too big to email — directly
between people. You `share` a folder, it prints a magnet link, your friend pastes
that link, and the bytes flow straight from your disk to theirs. **No account, no
upload to a third-party host, no size limit.** The magnet link *is* the share.

One binary, three faces: a **CLI**, a background **daemon**, and a mouse-driven
**TUI**. macOS + Linux.

```sh
# You:
seeder share ~/DroneShots/          # → prints a magnet link, starts seeding

# Your friend:
seeder "magnet:?xt=urn:btih:…"      # → downloads it, then re-seeds
```

---

## Install

```sh
cargo install seeder
```

That's it — `seeder` is now on your `PATH`. (Needs a [Rust toolchain](https://rustup.rs).)

<details>
<summary>Other ways</summary>

```sh
# From a checkout
cargo install --path .

# Prebuilt macOS + Linux binaries are attached to each GitHub release.
```
</details>

## Quick start

The whole flow is two people and two commands.

**1. Share** a file or folder — `seeder` makes a torrent, prints its magnet link,
and starts seeding from where the data already sits (nothing is copied):

```sh
seeder share ~/DroneShots/
# magnet:?xt=urn:btih:…&dn=DroneShots
```

Send that magnet link to your friend however you like (chat, email, a QR code —
`seeder magnet <id> --qr`).

**2. Download** — your friend pastes the link. The background daemon auto-starts
on the first command; there's nothing to set up:

```sh
seeder "magnet:?xt=urn:btih:…"
```

**3. Watch** it go:

```sh
seeder ls                 # one-line table of every torrent
seeder status --watch     # live throughput, refreshing
seeder                    # …or open the full-screen TUI
```

When the download finishes, your friend keeps seeding too, so the more people
share a file, the faster it gets.

## The TUI

Run `seeder` with no arguments for a full-screen, mouse-and-keyboard interface.
It has two top-level sections — **Library** and **Explore** — switched with
`Tab` (or by clicking the nav tabs).

**Library** — your downloads:

- A **sortable table** with live progress bars, and — because this is a
  *sharing* tool — an always-visible **upload rate, a recent-activity sparkline,
  and share ratio** per row, so a torrent that's actively seeding reads as busy,
  not idle.
- A **sidebar** of status filters (All / Downloading / Seeding / Completed /
  Paused) with live counts.
- A status strip with global up/down speed, DHT health, and your **NAT
  reachability**.
- `Enter` opens a **detail inspector** (Overview / Files / Peers / Trackers).

**Explore** — browse and search torrent sources across three **avenues**
(The Pirate Bay, YTS, 1337x), switched with `[` / `]` or `1` `2` `3`:

- Each avenue opens a **browse feed** in the left rail. For TPB this is the
  full category tree — six sections (Audio / Video / Applications / Games /
  Porn / Other), each with its subcategories — plus a **Recent** stream, exactly
  like the site's Browse menu. YTS lists the latest movies; 1337x shows its
  Top-100 boards. Pick a feed with `j`/`k`, load it with `Enter`.
- **Scroll to load more**: feeds that paginate (TPB Recent, YTS, 1337x search)
  fetch and append the next page as you reach the bottom. A specific TPB
  category is a single Top-100 list — apibay exposes no deeper pages for it.
- Press **`/` to search** the active avenue. Click a result to select it;
  **double-click or `Enter`** opens its **info page** (source, size, seeders,
  category, magnet) with a **Download** button — pressing `Enter`/`d` or clicking
  it adds the torrent and the button turns into **✓ Added to library** (1337x
  magnets are resolved on demand).
- A source that's down (an unreachable YTS, a Cloudflare-gated 1337x) shows as
  `blocked`/`unreachable` and never sinks the rest of Explore.

Full mouse throughout: click nav/avenue/feed tabs, rows, and column headers to
sort; scroll to navigate; hover to highlight.

| Key | Action | | Key | Action |
|----|----|----|----|----|
| `Tab` | switch Library ⇄ Explore | | `o` | **open** the file/folder |
| `j` `k` / ↑ ↓ | move | | `f` | reveal in file manager |
| `Enter` | details / open result | | `M` | copy magnet link |
| `a` | add a magnet | | `s` | cycle sort column |
| `/` | **search the avenue** | | `[` `]` | switch avenue |
| `p` | pause / resume | | `1`–`5` | pick status filter |
| `r` | remove | | `q` | quit |

In the detail **Files** tab, `j`/`k` pick a file and `o`/`f` open or reveal just
that one.

## Where are my files?

Two separate places:

| What | Where (default) | Change it with |
|------|-----------------|----------------|
| **Downloaded content** (the actual files) | your **Downloads** folder (`~/Downloads`, or the XDG download dir on Linux) | `seeder config set download_dir <path>` |
| App state (config, stats, resume data, socket) | `~/.seeder/` | `$SEEDER_HOME` env var |

So the bytes you download and seed land in your Downloads folder (each torrent in
its own subfolder, like a browser download); everything *about* your torrents
(KB-scale metadata, how the daemon remembers them across restarts) lives under
`~/.seeder/`. In the TUI, press `o` on a torrent to open
its file, or `f` to reveal it in Finder / your file manager.

## Command reference

```sh
seeder add <magnet|url|.torrent> [--paused] [--dir P] [--files REGEX] [--peer ADDR]
seeder ls   [--filter "seeds>5 & ratio<1"] [--sort size] [--json]
seeder info <id>                             # files, peers, trackers, hashes
seeder files <id> [--only REGEX]             # list / select which files to fetch
seeder magnet <id> [--qr] [--copy]           # print / show QR / copy to clipboard
seeder stats [<id>]                          # durable all-time down/up + ratio
seeder pause|resume <id|all>
seeder remove <id> [--with-data]             # --with-data also deletes the files
seeder share <path> [--name N] [--tracker U] # make a torrent + seed it
seeder daemon start|stop|status|restart
seeder config get|set|list|edit
```

`<id>` accepts a numeric id, a full info-hash, or any **unambiguous prefix** of
one (e.g. `seeder info c8d35c9e`).

The `ls --filter` flag understands a small expression language over `name`,
`state`, `size`, `progress`, `down`, `up`, `seeds`, `peers`, and `ratio`, using
`> < >= <= = != ~` with `&` / `|` — e.g. `--filter "state=seeding & ratio<1"`.

## How it works

`seeder` runs a small background **daemon** (`seederd`) that owns the torrent
engine, DHT, peers, and disk. The CLI and TUI are thin clients that talk to it
over a Unix domain socket (HTTP/JSON, mode `0600`, no open TCP port). The daemon
**auto-starts on your first command** — you never manage it directly, though you
can with `seeder daemon …`.

### Getting through your router (NAT)

Home connections usually aren't reachable from the outside, so `seeder` layers
the standard fixes and tells you exactly where you stand (`seeder daemon status`
or the TUI top bar):

- **UPnP-IGD** + **NAT-PMP/PCP** to open a port automatically (auto-renewed).
- **STUN** to discover your public IP and detect **CGNAT / double-NAT** — the
  case a port-forward can't fix.
- **DHT + PEX + LSD** for trackerless peer discovery; the magnet is all you need.
- A plain verdict: `✓ reachable`, `⚠ CGNAT`, or `? unknown`.

### Relay mode (for the hard CGNAT case)

If both friends are behind CGNAT and can't reach each other directly, run the
same binary on any cheap public host (a VPS, an EC2 box). With a public IP it
becomes an always-on **store-and-forward seed** that both sides reach via
outbound connections — and it **decouples your online times**: you upload and go
offline, your friend downloads later.

```sh
seeder relay config set announce_ip 52.x.x.x
seeder relay config set egress_cap 500G     # cloud egress costs money — cap it
seeder relay config set retention 7d        # auto-delete re-seeded data after a week
seeder relay start
seeder "magnet:?xt=urn:btih:…"              # the relay joins the swarm and re-seeds
```

It disables UPnP (the cloud firewall is the gate), enforces the egress cap (halts
seeding when hit), honours an `allow` list so it isn't an open relay, and expires
re-seeded data per `retention`. Open the `listen_ports` range (TCP **and** UDP)
in the security group.

## Configuration

Settings live in `~/.seeder/config.toml` (or `$SEEDER_HOME/config.toml`). Read or
change them without editing the file:

```sh
seeder config list
seeder config set download_dir ~/Media
seeder config set limits.upload 2M          # throttle upload to 2 MiB/s
```

Set `$SEEDER_LOG` (e.g. `SEEDER_LOG=seeder=debug`) for verbose diagnostics.

## Built on librqbit

The BitTorrent engine is [`librqbit`](https://github.com/ikatson/rqbit) — `seeder`
wraps it with its own IPC, TUI, NAT-traversal layer, durable stats, and relay
role. If you're embedding BitTorrent in Rust, look at librqbit directly.

## License

[Apache-2.0](./LICENSE)
