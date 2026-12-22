# Limitations (what Linux — and this release — cannot do)

## Load balancing is not bonding

Linux routes **flows**, not packets. NetFusion's *Load balancing* and *Weighted* modes spread **separate connections**
over several links (ECMP with L3+L4 hashing, so connections between the same two hosts still spread). Therefore:

* many connections at once (a browser with many tabs, a torrent client, several downloads, several people) can use
  the **sum** of your links' bandwidth;
* **one** TCP/QUIC stream, one file download, one video call, one game session uses **one** link and runs at that
  link's speed. NetFusion never claims otherwise, and the UI says so next to those modes;
* the *Combined* speed test adds the results of parallel per-adapter tests. That is the aggregate across many
  connections, not what a single download will get.

True single-stream aggregation (bonding) needs a **remote aggregation server** that reassembles traffic. It is not part
of this release: see `docs/BONDING.md` for the design. *Bonded* mode is shown but cannot be applied.

## Applications and connections

* **Existing connections cannot be moved.** The kernel pins an established connection to the route it was created on.
  Changing the mode affects *new* connections only. Restarting an application makes its connections follow the new rules.
* **Per-application preference** works only for programs started from NetFusion (they run in their own cgroup scope).
  An already-running application, or one started elsewhere, cannot be pinned. Applications that hand work to an
  already-running instance (e.g. a browser that reuses its running process) may not end up in the new scope.
* Needs **cgroup v2** and systemd user sessions (default on Ubuntu 22.04+/Zorin OS 17+).
* A pinned application's traffic is source-NATed (masquerade) onto its adapter; servers that tie a session to the
  source address may see an address change when you move an application between adapters.

## Routing details

* **IPv4 only.** IPv6 routes are not managed; IPv6 traffic continues to use NetworkManager's routing.
* **`rp_filter`.** Source-based routing sometimes needs reverse-path filtering in loose mode (`net.ipv4.conf.*.rp_filter=2`).
  NetFusion does not change it silently. If replies are dropped on a multi-homed machine, set it manually.
* **Bandwidth limits are egress-only** (`tc` token bucket). Limiting *download* needs an IFB device and ingress
  redirection, which is not implemented.
* **Failover detection** is probe-based (TCP connects every few seconds, "down" after N consecutive failures), so a
  failure is noticed after roughly `interval × failures` seconds, and **established connections through the failed
  link break** and must reconnect. Moving traffic away is automatic; saving the connections is not possible.
* **Re-applying needs authorisation.** PolicyKit's `auth_admin_keep` grant expires after a few minutes. Automatic
  failover after that prompts again unless the optional rule in `packaging/polkit/` is installed (a deliberate,
  documented security trade-off).
* NetFusion changes only its own tables/rules/metrics. It does not alter NetworkManager's connections; if
  NetworkManager re-creates its default route with a lower metric than 99 (it normally uses ≥ 100), it would win.

## Monitoring

* **Per-application data is TCP only** (no UDP/QUIC), own processes only (others show as *unattributed*), and totals
  are "observed since NetFusion started" — a lower bound. See `docs/ARCHITECTURE.md` for the eBPF alternative.
* **Packet loss** shown is *probe* loss (failed TCP connects), not ICMP packet loss.
* **Latency** is TCP handshake time to the configured targets, which is close to, but not identical to, ICMP ping.
* **Link speed** is what the driver reports (often 0/unknown for Wi-Fi); it is not a measurement.
* **Uptime** is time since NetFusion last saw the link come up; it cannot know about earlier connectivity.
* History records only while NetFusion is running.

## Wi-Fi

* WPA/WPA2/WPA3 personal and open networks are supported. 802.1X (enterprise) networks must be set up in the system's
  network settings; NetFusion shows them but does not create them. **WEP is refused** (it is insecure); the UI says so.
* Hidden networks: typing in the name of a hidden network is not supported yet (they appear as "(hidden network)" when scanned).
* Scanning is rate-limited by drivers; very recent results may be cached.
* USB adapters appear/disappear at runtime and are handled, but a driver that needs a reload is outside NetFusion's control.
* NetFusion cannot make two adapters join the same router *faster*; each adapter is an independent link.

## Not verified in the build environment

The project was built and tested in a container without a display, NetworkManager or a second real network.
See `docs/FEATURES.md` for exactly which parts were exercised against the real kernel and which were only compiled.

## Packaging

* The `.deb` was built and its contents inspected, but not installed on a real Zorin OS system.
* The AppImage recipe is provided but was not built (tooling not available offline). An AppImage cannot contain the
  privileged helper; routing needs `packaging/install-helper.sh` once.
