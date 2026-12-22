# Roadmap

Priorities are ordered by user value and by how much trust each step requires.

## Next (small, well-understood)

* Hidden-network connect dialog (type SSID), and 802.1X profile creation.
* IPv6 awareness in routing plans (per-adapter tables for `ip -6`, ECMP for v6) and in health probes.
* Download shaping via an IFB device (the egress limit exists today).
* Optional automatic `rp_filter=2` handling with an explicit consent checkbox and a recorded inverse.
* Tray icon / background mode so history keeps recording with the window closed.
* Notifications through the app itself when no notification daemon is present.
* Save/restore of named routing profiles ("home", "tethering").
* Localisation (strings are already centralised in the pages).

## Medium

* **eBPF accounting module** (opt-in, privileged): exact per-process TCP+UDP+QUIC byte counts through cgroup/skb or
  `fentry` programs loaded by the helper; fixes the TCP-only limit of the unprivileged monitor.
* Per-application preference for *already running* programs by moving their PIDs into a scope (new connections only;
  documented limits remain).
* Smarter failover: weighted health score (latency + loss), not only up/down; pre-warmed standby links.
* Metered-connection awareness (NetworkManager's `Metered`) so tethered phones are used only as backup.
* Packet-capture-free "who is talking to whom" view built from `conntrack` events.

## Large

* **Bonding** with an aggregation server — see `docs/BONDING.md`.
* Multi-machine view: one NetFusion controlling the uplinks of a Linux router.
* Flatpak packaging (portal-based; the privileged helper remains a host package).

## Known follow-ups from the first release

* The AppImage recipe has not been built/tested yet.
* The `.deb` has not been installed on a clean Zorin OS 18.1 machine (only built and inspected).
* NetworkManager code is verified by compilation, unit tests and a no-NetworkManager run, not against a live daemon.
* The window has been rendered headlessly in tests but not reviewed visually on a real display.
