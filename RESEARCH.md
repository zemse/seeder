# RESEARCH — Local TUI Torrent Client

Research backing a Rust TUI BitTorrent client for **friend-to-friend sharing of large
files** (photo libraries, drone footage, >10 GB) via easily-created magnet links —
avoiding paid file-transfer providers. IPFS is a possible later add-on; this document
covers the BitTorrent network only.

---

## 1. Why BitTorrent fits this use case

The goal is "I have 30 GB of drone shots, I want 3 friends to get a copy without
uploading to Dropbox/WeTransfer/Google." BitTorrent is a near-perfect fit:

- **No central storage / no paid host.** The data lives on the sender's disk; friends
  pull it peer-to-peer.
- **Multi-peer acceleration.** Once one friend has parts, others pull from them too —
  upload load is shared, which matters for 10 GB+.
- **Integrity built in.** Every piece is hash-verified, so a 30 GB transfer can't
  silently corrupt.
- **Resumable by design.** Interrupted transfers continue from where they stopped —
  essential at this size.
- **A magnet link is the entire "share".** One short string, sent over any chat app,
  is enough for a friend to fetch everything.

The one genuinely hard problem is **NAT** (Section 4): home users are usually not
publicly reachable, and two friends both behind home routers can't directly connect
without help. This is the core engineering challenge of the project.

---

## 2. How BitTorrent works (the parts we must understand)

### 2.1 Metainfo (.torrent) files — BEP 3
- **Bencoding**: simple format — strings (`4:spam`), ints (`i42e`), lists (`l…e`),
  dicts (`d…e`). Dict keys must be sorted by raw bytes. Used for .torrent files, tracker
  responses, and DHT messages.
- A `.torrent` has an `info` dict: `name`, `piece length` (power of 2, typically
  256 KiB–4 MiB; larger for big files to keep the piece list small), `pieces`
  (concatenation of 20-byte **SHA-1** digests, one per piece), and either `length`
  (single file) or `files` (list for multi-file).
- **info-hash** = SHA-1 over the *bencoded bytes of the `info` dict exactly as they
  appear*. This 20-byte hash is the swarm's identity — it's what goes in a magnet link
  and what you look up in the DHT.

### 2.2 BitTorrent v2 — BEP 52
- Per-file **Merkle trees** with **SHA-256**, 16 KiB leaf blocks; new `file tree`,
  `pieces root`, `piece layers`, `meta version: 2`. v2 info-hash is SHA-256 (truncated
  where a 20-byte field is needed).
- **Hybrid** torrents carry both v1 and v2 structures → two info-hashes; require padding
  files (BEP 47) to align v1 pieces to file boundaries.
- **Decision for us:** v1 is universally supported and is what the mature Rust engine
  (`librqbit`) implements. v2 buys per-file dedup and stronger hashing but costs maturity.
  **Ship v1 first; treat v2 as a later option.**

### 2.3 Magnet links — BEP 9
- Form: `magnet:?xt=urn:btih:<infohash>&dn=<name>&tr=<tracker>&ws=<webseed>`
  (`urn:btmh:` for v2). Info-hash is 40-hex or 32-char base32.
- Given *only* an info-hash, a client first finds peers (tracker/DHT), then downloads the
  `info` dictionary from those peers via the **`ut_metadata` extension** (BEP 9 / BEP 10),
  in 16 KiB chunks, verifying it against the info-hash. After that it proceeds as if it
  had the .torrent all along.
- **This is the heart of "easy sharing":** the sender creates a torrent, starts seeding,
  and hands over one magnet string. No file upload anywhere.

### 2.4 Trackers
- **HTTP/HTTPS announce**: client GETs the tracker with info-hash, peer-id, and progress;
  gets back an `interval` and a compact (6-byte-per-peer) list.
- **UDP trackers (BEP 15)**: connect → announce → scrape handshake; lighter weight, common
  on public trackers.
- Trackers are optional — see DHT. For a private friend swarm we can run an **embedded
  tracker** or skip trackers entirely.

### 2.5 DHT — BEP 5 (Kademlia)
- A global, trackerless, UDP distributed hash table. 160-bit node IDs, XOR distance,
  k-buckets. Bootstraps off well-known nodes (`router.bittorrent.com:6881`,
  `dht.transmissionbt.com:6881`, `router.utorrent.com:6881`).
- `get_peers(info_hash)` iteratively walks toward nodes responsible for that hash;
  `announce_peer` (gated by a `token`) registers that you're in the swarm.
- **Why it matters for us:** friends can find each other with *no server we operate* —
  just the magnet link. This is the default discovery mechanism for the project.

### 2.6 Peer Exchange (PEX) — BEP 11
- Once connected to ≥1 peer, peers gossip their peer lists (`ut_pex` extension). It can't
  find the *first* peer (DHT/tracker/LSD does that) but rapidly fills out the swarm
  afterward and reduces DHT/tracker load. Cheap to support, big payoff in small swarms.

### 2.7 Peer wire protocol
- **Handshake** (68 bytes): `0x13` + `"BitTorrent protocol"` + 8 reserved bytes
  (feature flags: extension protocol, DHT, fast extension) + info-hash + peer-id.
- Then length-prefixed messages: `choke`/`unchoke`/`interested`/`not interested`,
  `have`, `bitfield`, `request`/`piece`/`cancel`. Blocks are 16 KiB (2^14).
- **Piece selection: rarest-first** (download the least-available piece to keep the swarm
  healthy); **endgame mode** near completion (request remaining blocks from everyone, then
  cancel duplicates) to avoid a slow final piece.
- **Choking**: each peer uploads to its ~4 best reciprocating peers (recomputed every
  10 s) plus one **optimistic unchoke** (every 30 s) to discover new good peers and bootstrap
  newcomers.

### 2.8 Seeding & being a healthy seed for big files
- A **seed** has the complete data (`left=0`) and only uploads. For a 30 GB share the
  sender is the *initial seed* and must stay online until at least one friend (ideally
  more) has a full copy.
- **Super-seeding (BEP 16)**: an initial-seed mode that hands out pieces strategically
  (spoofing `have` messages) so the swarm reconstructs a second full copy faster, instead
  of N friends all pulling the same pieces from the one seed. Useful when one sender feeds
  several friends at once.

### 2.9 Web seeds — BEP 19 (GetRight)
- `url-list` in the metainfo lets clients pull pieces from a plain HTTP server via Range
  requests — no BitTorrent logic on the server side. Optional fallback: if the sender also
  parks the data on any static HTTP host (or a cheap VPS), friends can fetch from it when no
  peer is online. (BEP 17 is the older Hoffman CGI-style variant — ignore.)

### 2.10 Encryption (MSE/PE) & ISP throttling
- **MSE/PE** (Message Stream Encryption) obfuscates the wire protocol (DH key exchange +
  RC4). It is *obfuscation*, not strong security — its purpose is to defeat naive
  DPI-based ISP throttling of BitTorrent, not to provide confidentiality. Worth supporting
  for connectivity, but it does **not** make a private share confidential. (For real
  privacy among friends, rely on the data being uninteresting + optional payload encryption,
  or run over a VPN/WireGuard — out of scope for v1.)

---

## 3. Rust crate landscape (verified June 2026)

### Recommended engine: `librqbit` (ikatson/rqbit)
The clear winner for "don't reinvent the engine."

| Aspect | Detail |
|---|---|
| Latest | `9.0.0-rc.0` (2026-06-03); stable `8.x` also published |
| License | Apache-2.0 |
| Maintenance | Very active — 2000+ commits, desktop (Tauri) app + Python bindings maintained alongside |
| Library-first | Yes — the `rqbit` binary is a thin wrapper; core type is `Session` |
| API | `Session::new(download_dir)`, `add_torrent(AddTorrent, Option<AddTorrentOptions>)` (magnet / HTTP URL / local .torrent / raw bytes), `create_torrent()` (build + seed), pause/resume, selective files, streaming-with-seek, fastresume persistence, an `Api` facade over serializable types (ideal to drive a TUI) |
| BEPs | 3, 5, 7, 9, 10, 11, 12, 14, 15, 20, 23, 27, 29, 32, 47, 53 |
| Gaps | **No BEP 52 (v2)** — v1 only. No built-in BEP 55 holepunch or relay. |

Companion crates from the same author:
- **`librqbit-utp` 0.7.0** (2026-02-14, Apache-2.0) — async **µTP / BEP 29** (UDP transport),
  inspired by smoltcp. The only current, production-used Rust µTP library. (The old `utp` /
  `rust-utp` crate is abandoned since ~2017/2018 — **do not use**.)
- **`librqbit-core`** — infohash, magnet parsing, peer IDs, metainfo primitives (usable standalone).
- **`librqbit-upnp` 1.0.0** — UPnP port-forward leasing.
- **`librqbit-dualstack-sockets`** — IPv4+IPv6 dual-stack listener.

### Alternative engine: `fx-torrent` (yoep)
`0.9.1` (2026-05-10, Apache-2.0). New (created 2025-12), low adoption (~1.8k downloads) but
actively developed; ~41k SLOC modeled on libtorrent. Supports magnet, DHT, µTP, PEX, resume,
multi-file **and WIP BitTorrent v2 (BEP 52)** — currently the *only* general Rust engine
targeting v2. **Use only if v2 is mandatory**; otherwise `librqbit` is far more proven.

### Building blocks (if assembling from parts instead of using librqbit)
| Need | Crate | Notes |
|---|---|---|
| Bencode | **`bendy` 0.6.1** (2025-11, BSD-3) | Actively maintained; prefer over `serde_bencode` 0.2.4 (unmaintained since 2023) |
| DHT (BEP 5) | **`mainline` 7.0.0** (2026-06, MIT) | Very active, ~333k downloads, sync `Dht` + optional `AsyncDht`; alternatively use librqbit's bundled `dht` crate |
| µTP (BEP 29) | **`librqbit-utp`** | See above |
| Create .torrent + magnet from a dir | **`lava_torrent` 0.11.1** (2023-05, MIT/Apache) | Clean pure-library option, v1 only, stable but not recently updated. Or just use `librqbit::create_torrent()`. |

### Avoid as dependencies
- **`cratetorrent`** — educational only, v1, Linux-only, last touched 2020. Good *reading*, not a dep.
- **`synapse`** — a daemon with RPC, not published/structured as an embeddable library.
- **`imdl`/`intermodal`** — actively maintained but a CLI binary with no public library API; shell out if needed, don't depend.

### TUI framework
- **`ratatui`** (the maintained successor to `tui-rs`) + **`crossterm`** backend — the de-facto
  standard for Rust TUIs, cross-platform (the target use is macOS + likely Linux). Pair with an
  async runtime (**`tokio`**, which librqbit already uses) and an event/channel bridge between
  the torrent engine and the UI.

**Bottom line:** build on **`librqbit`** + **`librqbit-utp`**, render with **`ratatui`/`crossterm`**
on **`tokio`**. Add NAT crates (below) ourselves, since the engine doesn't fully cover NAT.

---

## 4. The NAT problem (the core challenge) & how to solve it

### 4.1 Why NAT breaks peer-to-peer
A host behind a home router has **no inbound reachability**: the router holds no
port-forward entry pointing at it, so unsolicited inbound packets are dropped.
**Outbound works fine** — a NATed leecher can connect *out* to a public seeder and download.
The hard case is **both friends behind NAT**: neither can accept the other's connection, so
without help they never connect. If *nobody* in a swarm can accept inbound connections,
BitTorrent simply doesn't work. Real clients layer several mitigations:

### 4.2 Mitigation ladder (priority order for this project)

| # | Technique | What it solves | Rust crate |
|---|---|---|---|
| 1 | **Port mapping: UPnP-IGD + NAT-PMP/PCP** | Auto-opens an inbound port on a cooperative single-NAT home router → makes the sender a reachable seeder | `igd-next` 0.17.1 (UPnP, live), `crab-nat` 0.7.6 (NAT-PMP **and** PCP, live) |
| 2 | **DHT (BEP 5) + PEX (BEP 11)** | Trackerless discovery — friends find each other from just the magnet, no server we run | librqbit `dht` / `mainline` |
| 3 | **µTP (BEP 29)** | UDP transport; prerequisite for hole punching and gentler on links for 10 GB+ | `librqbit-utp` |
| 4 | **BEP 55 Holepunch** | Two NATed friends connect via a mutually-reachable third peer as rendezvous (the realistic both-home case) | none mature — build on `librqbit-utp` |
| 5 | **IPv6 dual-stack** | If the ISP offers IPv6, NAT often disappears entirely — cleanest path for big files | `librqbit-dualstack-sockets` |
| 6 | **Relay / TURN-style fallback** | Both peers behind **symmetric NAT or CGNAT** — punching is impossible, so relay the bytes | roll our own (small VPS); no torrent-native crate |
| 7 | **LSD / Local Service Discovery (BEP 14)** | Friends on the same LAN connect instantly, zero NAT | implement (small, multicast) |

### 4.3 Port mapping (UPnP-IGD / NAT-PMP / PCP)
All three implement the same primitive: *"gateway, forward WAN port X to my lan-ip:port."*
The client requests a leased inbound port at startup and renews it periodically. Limitations:
not all routers support it; often disabled by policy (historic UPnP CVEs); and crucially they
**only program the home router** — under double-NAT/CGNAT they map the wrong layer and the port
never reaches the real public IP. Strategy: try UPnP (`igd-next`) and PCP/NAT-PMP (`crab-nat`)
in parallel at startup, keep whichever succeeds, renew the lease.

### 4.4 UDP hole punching & BEP 55
**Mechanism:** both peers simultaneously send UDP packets to each other's public endpoint;
each outbound packet opens a return mapping in its own NAT, so the other side's inbound packet
finds an existing hole. Works for full-/restricted-/port-restricted-cone NATs. For harder NATs,
the birthday-paradox trick (probe ~256 random ports) raises success odds.

**BEP 55** standardizes the coordination over µTP, with three roles:
- **initiator** (NATed) → sends `rendezvous` to a **relay** (a peer connected to both),
- relay → sends `connect` to **both** peers carrying each other's endpoints,
- both peers fire µTP connects simultaneously → the punch succeeds.

The relay here only *brokers the introduction*; data still flows peer-to-peer afterward
(unlike TURN, which relays the data itself).

### 4.5 CGNAT — the case we can't punch through
Increasingly common (IPv4 exhaustion): the ISP puts a **second NAT** in front of the customer
router, using shared address space `100.64.0.0/10` (RFC 6598). The customer's "public" WAN IP
is actually private.
- **Port forwarding is impossible** — UPnP/PCP only touch the home router, not the carrier NAT.
- **Hole punching usually fails** — carrier CGNATs are often symmetric (double-symmetric defeats punching).
- **Detection:** compare the router's WAN IP (from the UPnP/PCP response) against the real public
  IP (via a STUN-like echo); a `100.64.x` WAN IP or a WAN-IP ≠ public-IP mismatch signals CGNAT.
- **Workarounds:** prefer **IPv6 end-to-end** (NAT vanishes if the ISP provides it); otherwise
  **relay via a small VPS** (a TURN equivalent). For non-technical friends, a relay is the only
  path that reliably delivers.

### 4.6 STUN/TURN/ICE vs BitTorrent's own tools
Classic BitTorrent doesn't use the WebRTC stack; it substitutes equivalents: DHT/trackers do the
*signalling* (endpoint exchange), BEP 55 is a minimal *ICE* (candidate exchange + connectivity
check), and there is **no standard BT relay** — TURN-style relaying is the gap we'd fill ourselves
for the CGNAT case. We can get our public endpoint cheaply from the UPnP/PCP response or by having
the rendezvous peer echo what it sees (a lightweight STUN substitute).

---

## 5. Pragmatic connectivity strategy for a friend-to-friend client

1. **Discovery:** default to **DHT + PEX**; the magnet link is the whole share. Optionally let
   the host run an **embedded tracker** for a fully private swarm, and enable **LSD** so friends
   on the same LAN connect instantly.
2. **Reachability at startup:** attempt **UPnP** + **PCP/NAT-PMP** in parallel; also bring up an
   **IPv6 dual-stack listener** — for many home users IPv6 sidesteps NAT entirely and is the best
   10 GB+ path. If any succeeds, the host is a reachable seeder.
3. **Both-NATed case:** use **µTP + BEP 55 holepunch** with any mutually-connected peer as rendezvous.
4. **CGNAT / symmetric fallback:** detect CGNAT; when punching can't work, **relay through a small
   VPS** we operate (optional, opt-in). This is the only guaranteed path for the worst case.
5. **Last resort:** **web seed** the data from any static HTTP host so friends can still pull when no
   peer is reachable at all.

Most home-to-home transfers will succeed with steps 1–3. Steps 4–5 are the "it still works for my
non-technical friend on a locked-down ISP" insurance and can land in a later phase.

---

## 6. Open questions / risks

- **librqbit's NAT coverage** is partial — we likely build BEP 55 holepunch and any relay on top
  of `librqbit-utp` ourselves. Need to confirm how much of the engine's internals we must touch
  (extension messages, peer source plumbing) vs. drive from outside.
- **Relay infrastructure** means operating a VPS — a cost/ops commitment. Keep it optional and
  opt-in; the app must be fully useful without it.
- **BEP 52 (v2):** defer. Revisit if per-file dedup/SHA-256 becomes a real requirement, weighing
  `fx-torrent` (v2 but immature) vs. waiting for librqbit v2 support.
- **Encryption ≠ privacy.** MSE/PE only defeats DPI throttling. If friends need confidentiality,
  that's a separate layer (payload encryption or VPN) — scope it explicitly later.
- **IPFS integration** (future): IPFS solves content-addressed storage/discovery but has its own
  NAT story (libp2p AutoNAT/relay/hole-punching). Revisit once the BitTorrent core is solid; the
  NAT lessons here transfer.

---

## 7. UI/UX design inspiration from popular torrent clients

Researched qBittorrent, Transmission, Deluge, and TUI clients (`tremc`, `stig`, rqbit web UI)
to inform `seeder`'s TUI (see PLAN.md for the concrete layout).

### List view (qBittorrent is the gold standard)
- **Default columns:** Name, Size, Progress, Status, ETA — with Down/Up speed, Seeds, Peers,
  Ratio, Added-On commonly enabled. 37 columns total, toggleable via header right-click.
- **Progress** = custom inline bar with state-based color. **Seeds/Peers** shown as
  `connected(total)` e.g. `1 (9)`.
- **Left filter sidebar** (collapsible), stacked groups: Status (All/Downloading/Seeding/
  Completed/Paused/Stalled/Checking/Errored…), Categories, Tags, Trackers (by host), Tracker status.
- **Sort:** click header to sort, second click reverses, stable secondary sub-sort, type-aware comparators.

### Detail view — convergent tab set to copy
qBittorrent's 6 tabs (General, Trackers, Peers, HTTP Sources, Content/Files, Speed) ≈
Transmission's 5 (Info, Peers, Trackers, Files, Options) ≈ tremc's 5 (Overview, Files, Peers,
Trackers, Chunks). **Adopt: Overview · Files(per-file progress+priority) · Peers · Trackers ·
(optional) Pieces map · (optional) Speed graph.**
- **General/Overview:** downloaded-pieces bar + availability bar; time active, ETA, connections,
  seeds/peers, speeds, ratio, save path, info-hash, dates, sizes.
- **Files:** tree with per-file progress + priority (Skip/Normal/High/Max), pattern/regex select.
- **Peers:** Country, IP, Port, Conn type (BT/µTP/Web), Flags, Client, Progress, Down, Up.
- **Trackers:** URL, Tier, Status (Working/Updating/Not contacted/Not working), Peers/Seeds, Message.

### Keybindings (tremc is the best TUI keymap to mimic, vi-flavored)
`j/k` move, `Enter`/`l` details, `Space` select, `a` add (`^a` paused), `p` pause/unpause, `R`
remove+data, `s` sort, `f` filter, `/` search, `M` copy magnet, `←/→` file priority, `J/K` queue
order, `?` help, `q` quit. `stig` adds a `:` command prompt for discoverability/scripting.

### Context/action vocabulary (qBittorrent superset)
Pause · Resume · Force Resume · Delete · Delete+Data · Force Recheck · Force Reannounce · queue
priority · down/up limit · super-seeding · set location · rename · category/tags · copy
(name/info-hash/**magnet**) · open folder · sequential / first-last-piece-first.

### Status vocabulary (7-state core for `seeder`, color-coded)
**Downloading** (blue) · **Seeding** (green) · **Stalled** (yellow) · **Queued** (yellow) ·
**Checking** · **Paused** (grey) · **Error** (red), plus a transient **Metadata/Initializing**.
Maps onto librqbit's `initializing | live | paused | error`.

## 8. Daemon architecture & TUI tech (for `seeder`)

### Daemon + thin-client pattern (universal in mature clients)
transmission-daemon/transmission-remote, deluged/deluge-console, qbittorrent-nox, rqbit, and
tailscale all split a long-lived daemon from a thin client. The **modern Rust/Go idiom**
(rqbit, tailscale, syncthing) is **HTTP/JSON over a Unix domain socket** — stateless thin client,
curl-able, local-only security via file permissions, no open TCP port. rqbit specifically runs an
HTTP REST API (`127.0.0.1:3030`); tailscale runs "LocalAPI" HTTP over a Unix socket.
- **Auto-start-on-first-command (ollama/rqbit):** each invocation tries to connect to the socket;
  on failure, spawn the daemon detached and poll the socket for readiness. Liveness = a successful
  connect, not a PID file (which goes stale on crash).
- **Detach in Rust:** the `daemonize` crate (fork + setsid + pidfile + stdio redirect), or
  `std::process::Command` re-exec with `pre_exec(libc::setsid())` and stdio → log file.
- **Single-instance:** flock-on-pidfile (`single-instance` / `pidfile-rs`) — held lock ⇒ running.
- **Graceful shutdown:** `tokio::signal` + `CancellationToken` → stop tasks → persist → unlink socket.
- **Paths:** `directories`/`dirs` — socket+PID in `$XDG_RUNTIME_DIR` (Linux) / cache (macOS, keep
  <104 chars), state/resume in data dir, config in config dir, logs in state/cache dir.
- **IPC alternatives weighed:** localhost TCP (rqbit's choice — simple/curl-able but opens a port);
  `tarpc` (typed Rust-to-Rust, no HTTP); `tonic`/gRPC (overkill for single-user). **Chosen: axum +
  Unix socket + SSE stats stream.**

### ratatui TUI capabilities
- **Mouse:** `EnableMouseCapture`; handle `MouseEventKind::{Down,Up,Drag,ScrollUp,ScrollDown}`,
  ignore `Moved` (floods). No built-in widget click dispatch — the idiom is **store each clickable
  `Rect` at render time and test `Rect::contains(Position{x:col,y:row})` on click**. Map clicks to
  table rows via `TableState::offset()`: `row = mouse.row − area.y − header_rows + offset`. Wheel →
  scroll list + update `ScrollbarState`.
- **Async architecture:** `crossterm::event::EventStream` + `tokio::time::interval` tick via
  `tokio::select!` → `mpsc` → reducer `update(Action)`/`view()`. Redraw on input **and** tick so
  live data refreshes; separate render from I/O (stats stream on its own task). Reference apps:
  `bottom`, `gitui`, `yazi`, `atuin`, `oha`.
- **Widgets:** `Gauge`/`LineGauge` (progress), stateful `Table` + `Scrollbar`, `Tabs`,
  `Sparkline`/`Chart` (speed graphs), `List`/`ListState` (sidebar), `Clear`+`Block`+`tui-input`
  (add-magnet popup; no built-in popup — render a centered `Rect` over `Clear`).

## 9. Relay deployment (EC2 / public host) checklist

`seeder` run on a public host acts as an always-on **store-and-forward seed** (see PLAN.md "Relay
mode"). Because the host has a public IP, NAT'd friends reach it via outbound connections, and it
decouples their online times. Setup:

| Concern | What to do |
|---|---|
| **Inbound ports** | Open the `listen_ports` range in the **security group** — both **TCP and UDP** (DHT + µTP are UDP). The Unix socket stays local; never expose it. |
| **Public IP** | Attach an **Elastic IP** (stable across reboots) and set `relay config set announce_ip <EIP>` so peers/DHT see the right address. |
| **No UPnP** | Relay mode disables `nat.upnp` automatically — the security group is the firewall, there's no home router. |
| **Storage** | Attach an **EBS volume** sized for the data (store-and-forward holds a full copy); set `retention` to drop data after N copies / size / TTL if disk is tight. |
| **⚠️ Egress cost** | AWS charges ~**$0.09/GB outbound**. Re-seeding 30 GB to 3 friends ≈ 90 GB ≈ **~$8**. Set `egress_cap` as a cost guard. Inbound (from friend A) is free. |
| **Stay up** | Daemon is detached (survives SSH logout); relay mode disables idle auto-shutdown so seeding persists. |
| **Access control** | `relay config set allow <info-hash…>` to avoid an open relay; empty = anyone with the magnet. |

A live **TURN-style** byte relay (no full-copy storage, for double-CGNAT) is a separate, harder
feature (PLAN.md M6) and needs both friends online simultaneously — store-and-forward is the
recommended default.

## 10. Key sources

- BitTorrent BEPs (primary): BEP 3 (metainfo), 5 (DHT), 9 (magnet/metadata), 10 (extension
  protocol), 11 (PEX), 14 (LSD), 15 (UDP tracker), 16 (super-seeding), 19 (web seeds), 29 (µTP),
  52 (v2), 55 (holepunch) — bittorrent.org.
- TheoryOrg BitTorrent protocol spec (choking, rarest-first, endgame).
- APNIC, "How NAT traversal works" (2022) — hole punching, birthday paradox.
- RFC 6598 / Wikipedia — Carrier-Grade NAT, shared address space.
- crates.io / docs.rs / GitHub (June 2026) for crate versions, maintenance, and feature/BEP
  coverage: `librqbit`, `librqbit-utp`, `librqbit-core`, `mainline`, `bendy`, `serde_bencode`,
  `lava_torrent`, `igd-next`, `crab-nat`, `natpmp`, `fx-torrent`, `cratetorrent`, `synapse`.
