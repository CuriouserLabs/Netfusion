# NetFusion

A Linux desktop app (target: **Zorin OS 18.1**, any Ubuntu-based system) for people who have **more than one internet
connection** — for example two or three Wi-Fi adapters joined to different routers, or Wi-Fi plus Ethernet.

* live download/upload per adapter and combined, latency, jitter, probe loss, uptime, interruptions
* Wi-Fi scan/connect/disconnect/enable per adapter (through NetworkManager), several adapters at once
* routing modes: single, failover, load balancing, weighted load balancing (bonding is a documented design only)
* per-adapter speed tests, and a *combined* test that adds the links up
* which application is using the network (TCP, your own processes)
* usage history (daily/weekly/monthly, per adapter / router / application) with CSV and JSON export
* dark and light theme, B/s … Gbps

Written in **Rust only**: `egui`/`eframe`, Tokio, `egui_plot`, `zbus` (NetworkManager), SQLite, Serde.

## Honest by design

* **Load balancing does not make one download faster.** It spreads *separate connections* across links. The UI says so.
* Nothing is faked. If something cannot be measured it shows "—" or explains why. `--demo` shows simulated data under
  a permanent warning banner.
* The GUI never runs as root and never executes shell commands built from text. Routing changes go through a ~100-line
  PolicyKit helper that only accepts typed, validated plans and can always undo what it did.
* Wi-Fi passwords go straight to NetworkManager and are never stored, logged or written by NetFusion.

## Quick start

```bash
sudo apt install ./netfusion_0.1.0_amd64.deb      # or build from source: docs/INSTALL.md
netfusion --demo                                  # safe tour with simulated data
netfusion                                         # the real thing
```

## Documentation

| | |
|---|---|
| `docs/INSTALL.md` | Zorin OS install, dependencies, build, uninstall, recovery |
| `docs/ARCHITECTURE.md` | crates, threads, data flow, routing and security design |
| `docs/LIMITATIONS.md` | what Linux (and this release) cannot do |
| `docs/FEATURES.md` | what is done, and exactly how each part was verified |
| `docs/BONDING.md` | design for true single-stream bonding (needs a server) |
| `docs/ROADMAP.md` | what comes next |
| `docs/TESTING.md` | how to run the tests |

## Layout

```
crates/netfusion-{core,network,wifi,monitor,routing,speedtest,storage,ui,app,helper}
tests/        cross-crate integration and security tests
packaging/    .desktop, PolicyKit policy, .deb and AppImage scripts, helper installer
assets/       icon (SVG + PNG)
docs/
```

## Development

```bash
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
cargo run -p netfusion-app -- --demo
```

Licence: MIT.
