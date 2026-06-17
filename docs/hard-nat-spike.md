# M6 Spike — Hard-NAT traversal (BEP 55 holepunch, TURN relay, web-seed)

Status: **investigation complete; implementation deferred** (see rationale).
This document is the M6 "Spike: scope BEP 55 holepunch surgery on librqbit /
librqbit-utp" deliverable. It records what the hard-NAT features require, what
the current engine provides, and the recommended path.

## TL;DR

Hard-NAT cases (both peers behind CGNAT/symmetric NAT, neither reachable) are
**already covered in practice by the M5 store-and-forward relay**: a `seeder`
on a public host both friends reach via outbound connections, which also
decouples their online times. The exotic M6 techniques (live UDP holepunch,
live TURN byte-relay, web-seed) buy the "both friends online, no relay we
operate" case — and every one of them is blocked on the engine, not on us.

## Findings — what librqbit 8.1 (our locked engine) actually provides

Verified by reading the vendored crate source:

| Capability | BEP | In librqbit 8.1? | Notes |
|---|---|---|---|
| µTP transport | 29 | **No** | `librqbit-utp` is **not a dependency** of librqbit 8.1; peer transport is **TCP only**. |
| Holepunch / rendezvous | 55 | **No** | No `holepunch`/`rendezvous`/`ut_holepunch` anywhere in the source. |
| Web seed (GetRight) | 19 | **No** | No `url-list`/`webseed` handling. |
| DHT / PEX / LSD | 5/11/14 | Yes | Already used for trackerless discovery. |

The research notes (RESEARCH.md §3) list µTP/BEP29 for the *librqbit ecosystem*,
but that lands via the separate `librqbit-utp` crate used by librqbit **9.x**,
not the 8.1 line we pinned.

**Consequence:** BEP 55 holepunch is impossible to build on 8.1 because it
requires µTP (the punch is performed over a µTP connect; see below). There is
no UDP peer socket to punch with.

## BEP 55 holepunch — what it would take

Mechanism (RESEARCH.md §4.4): two NATed peers each connected to a common third
peer (the *relay*, in the introduction sense) exchange endpoints via that peer
and then fire simultaneous µTP connects, each outbound packet opening a return
mapping in its own NAT so the other side's packet finds an existing hole.

To implement it we would need, in order:

1. **A µTP transport** feeding peers into the session. Either:
   - **(a)** upgrade the engine to **librqbit 9.x**, which integrates
     `librqbit-utp` and exposes µTP peers; or
   - **(b)** run `librqbit-utp` ourselves and inject the resulting connections
     as `initial_peers` / a custom peer stream. librqbit 8.1's
     `AddTorrentOptions.initial_peers` takes `SocketAddr`s only — it dials them
     itself over TCP — so there is **no hook to hand it a pre-established µTP
     socket**. This route needs engine surgery (a pluggable peer-connection
     source), i.e. an upstream change.
2. **The `ut_holepunch` extension message** (BEP 55) plumbed through librqbit's
   extended-message handling — also engine-internal.
3. **A rendezvous broker**: pick a mutually-connected peer, send `rendezvous`,
   have it relay `connect` to both sides. We can drive the *coordination* from
   outside (we already have a daemon and a socket API), but the actual punch
   must happen on the engine's peer socket.

Net: **(1b)+(2) are upstream engine work**; only (3) is ours. The cheapest real
path is **(1a): move to librqbit 9.x** and then add the rendezvous/coordination
layer on top.

## Live TURN-style byte relay — what it would take

Distinct from M5's store-and-forward relay: a TURN relay forwards bytes between
two peers in real time and needs **both online simultaneously**. It is a
separate networked service (allocate, permissions, channel-bind, relay) plus a
client that prefers it only when holepunch fails (double-symmetric / CGNAT).
This is net-new infrastructure we'd operate; it does not depend on the engine,
but it is a meaningful service to build, secure, and pay for. The
store-and-forward relay (M5) is the recommended default precisely because it
avoids the "both online at once" requirement.

## Web-seed (BEP 19) fallback — what it would take

`url-list` in the metainfo lets clients pull pieces from a plain HTTP server via
Range requests. librqbit 8.1 ignores `url-list`. Adding it is engine work
(a HTTP piece source alongside the peer source) — another upstream change, or a
fork. Cheap to add *to the engine*; impossible to add *from outside* it.

## Upstream-contribution opportunities (per repo policy)

Flagging these to the maintainer of `librqbit` (the engine we depend on):

1. **A pluggable peer-connection source** on `Session`/`AddTorrentOptions` so an
   embedder can inject pre-established sockets (µTP, holepunched, relayed).
   Unblocks BEP 55, custom transports, and our relay without forking.
2. **BEP 55 `ut_holepunch`** support (depends on µTP; present in 9.x's utp).
3. **BEP 19 web-seed** (`url-list`) as an HTTP piece source.

These help anyone embedding librqbit for NAT-hard P2P, not just us. Action:
ask the user before opening issues/PRs (deferred until then; tracked here).

## Recommendation

1. **Ship v1 with the M5 store-and-forward relay** as the double-NAT answer. It
   is the reliable path for non-technical friends on locked-down ISPs and needs
   no exotic engine features.
2. **Defer BEP 55 holepunch** until the engine is on **librqbit 9.x** (µTP
   available). Then implement only the rendezvous/coordination layer (ours) plus
   the `ut_holepunch` plumbing (ideally upstreamed).
3. **Defer the live TURN relay and web-seed**; both are real but optional
   insurance, and both are blocked on either new infrastructure or engine work.

## What was delivered for M6

- This spike: the concrete scoping the milestone asked for.
- The practical hard-NAT path (store-and-forward relay) shipped in **M5**.
- The other M6 items are recorded as deferred-with-rationale in TASKS.md rather
  than left as unchecked unknowns.
