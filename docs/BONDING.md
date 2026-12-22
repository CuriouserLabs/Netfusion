# True bonding — design (not implemented in this release)

> **Status: design only.** The *Bonded connection* mode appears in the UI so the option is visible, but it cannot be
> applied: the plan builder refuses it and explains why. Nothing in this document is shipped code.

## Why a server is unavoidable

Making **one** download use **two** links means splitting a single flow's packets across both paths. The remote end of
that flow (a website, a game server) has one address and expects one path; it will happily receive packets from two
source addresses only if something it trusts glues them back together. That something has to sit *on the internet side*
of your links: an **aggregation server** that you (or a provider) operate. Without it, any "bonding" claim for a single
stream is false, so NetFusion does not make one.

```
 apps ──▶ nf-bond0 (TUN) ──▶ scheduler ──┬── link A (wlan0, SO_BINDTODEVICE) ──┐
                                          ├── link B (wlan1)                    ├──▶ aggregation server ──▶ internet
                                          └── link C (eth0)                     ┘     reorder + NAT
```

## Components

**Client (inside NetFusion, unprivileged part + helper part)**

* Creates a TUN device `nf-bond0` (needs `CAP_NET_ADMIN`: done by the privileged helper, which hands the fd to the app
  or runs the data path itself) and routes the default route through it.
* One UDP socket per physical link, bound to the adapter (`SO_BINDTODEVICE`), all talking to the server's address.
* Scheduler: sends each IP packet on one link, chosen by *weighted lowest-estimated-delay-first* using continuously
  measured per-link RTT, loss and capacity (the same probes the health monitor already runs, plus in-band pings).
* Modes: **aggregate** (spread packets), **redundant** (duplicate every packet on every link — for calls/games, halves
  usable bandwidth), **failover** (use one, others hot standby).

**Server (separate program, Linux, public IP)**

* Terminates the UDP links, authenticates them, reorders packets using sequence numbers and a bounded reorder buffer
  (`max_reorder_delay` ≈ the RTT difference between the slowest and fastest link), forwards the stream to the internet
  with NAT, and does the same in the other direction (so *downloads* aggregate too).

## Wire format (sketch)

```
| 4 bytes session id | 8 bytes sequence | 1 byte link id | 1 byte flags | payload (AEAD ciphertext) | 16-byte tag |
```

* Per-session keys from a Noise-style handshake (e.g. `Noise_IK` with pre-shared server public key); ChaCha20-Poly1305.
  Alternatively run **WireGuard over each link** and aggregate above it, reusing audited crypto at the price of an
  extra 60-byte-per-packet header.
* One global sequence number per direction → the receiver reorders. Flags: probe, probe-reply, redundant-copy, key-rotate.
* MTU: tunnel MTU = path MTU − header; TCP MSS clamping on `nf-bond0` to avoid fragmentation.

## What gains to expect (and not)

* A single TCP stream approaches the **sum** of the links only when RTTs and jitter are similar and the reorder buffer
  is large enough; TCP treats reordering as loss, so a big mismatch (e.g. 15 ms and 80 ms) caps the gain. The scheduler
  must therefore also *delay* packets on the faster link to line up arrivals, trading latency for throughput.
* Latency never improves over the best link; for latency-sensitive traffic *redundant* mode is the right tool.
* The server needs the **sum** of your bandwidth and becomes the bottleneck and the trust anchor: it sees all your
  traffic's metadata (and the payload unless it is end-to-end encrypted, e.g. HTTPS). Self-hosting is recommended.

## Alternatives worth knowing

* **MPTCP** (Linux ≥ 5.6, `net.mptcp.enabled=1`): the kernel can split one TCP connection into subflows over several
  interfaces — but only if the **server** speaks MPTCP too. For arbitrary websites you again need a server-side
  MPTCP-to-TCP proxy. A viable first implementation of this design uses `mptcpd` + a proxy on the server.
* Commercial/open projects (Speedify, OpenMPTCProuter) implement exactly this client/server split.

## Implementation plan

1. Server + client MVP: one TUN, two UDP links, sequence numbers, fixed reorder window, no crypto (lab only).
2. Handshake + AEAD, replay window, session resume.
3. Scheduler with live link estimation; redundant and failover modes.
4. UI: server address, key pinning, per-link contribution graph, honest *"measured aggregate vs best single link"* readout.
5. Packaging: `netfusion-bond-server` (static binary + systemd unit).

Configuration already reserves the fields (`routing.bonding.{enabled, server_host, server_port}`); the UI shows them
only when *Bonded* is selected.

## Test plan

Network namespaces with `tc netem` shaping each link (rate, delay, jitter, loss): assert (a) one `iperf3` stream reaches
≥ 80 % of the sum with matched RTTs, (b) throughput degrades gracefully, never below the best single link, with a 5×
RTT mismatch, (c) killing a link mid-transfer keeps the stream alive, (d) tampered/replayed packets are dropped.
