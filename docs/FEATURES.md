# Feature status and verification

"Verified" below says *how* each thing was checked, so nothing here is claimed without evidence. The build
environment was a Linux container (root, real kernel, **no display, no NetworkManager, no polkit, no internet**).

Legend: ✅ works and was exercised · 🟡 implemented, only partly exercised (see note) · ⛔ not implemented

## Core

| feature | status | how it was verified |
|---|---|---|
| Live throughput per adapter and combined | ✅ | unit tests (counter maths, resets); real `/proc/net/dev` read in an app-level test; headless UI tests |
| Adapter inventory (type, MAC, model, driver, USB, IP, gateway, speed, MTU) | ✅ | real `/sys/class/net`, udev db and `/proc/net/route` read in tests; injectable roots for fixtures |
| Connection health (latency, jitter, probe loss, interruptions, recovery time) | ✅ | state-machine unit tests; real TCP probes bound with `SO_BINDTODEVICE` over `lo` |
| Disconnect / internet-down / recovered / high-latency events and notifications | 🟡 | events fully tested; D-Bus notification call compiled, not shown on a real desktop |
| Dashboard 60 s / 5 min / 15 min / 1 h, B/s … Gbps units | ✅ | unit tests for windows and units; every page rendered headlessly |
| Dark and light themes | ✅ | both themes rendered headlessly; not viewed on a real display |
| Network Adapters page, rename adapters | ✅ | rendered headlessly; renames persist via config |

## Wi-Fi

| feature | status | how it was verified |
|---|---|---|
| Scan, connect, disconnect, reconnect, enable/disable, auto-connect, forget | 🟡 | complete mock-backed tests (incl. two adapters on two routers, wrong/missing password); the NetworkManager D-Bus implementation **compiles and is unit-tested for state/reason mapping, but was never run against a live NetworkManager** |
| Wrong-password handling, no leftover profile | 🟡 | logic tested with the mock; NM state-machine path not run live |
| Passwords never stored/logged by NetFusion | ✅ | `SecretString` tests, integration test that `Debug`/config never contain it |
| Graceful behaviour without NetworkManager | ✅ | real run without a system bus: friendly error, other pages keep working |

## Speed test

| feature | status | how it was verified |
|---|---|---|
| Per-adapter, all-one-by-one, all-at-once (summed) | ✅ | interface-bound transfers over `lo` against a local HTTP server; offline and unreachable cases; cancellation |
| Latency / jitter / loss, warm-up excluded, never falls back to another adapter | ✅ | unit and local tests |
| Against a real internet server | 🟡 | default URL points at Cloudflare's speed endpoint; the container had no internet, so this was not run |

## Application monitor

| feature | status | how it was verified |
|---|---|---|
| Per-process download/upload, totals, connections, remote endpoints, adapter, search/sort/group | ✅ | real `sock_diag` attribution of the test process over loopback; sorting/filtering/grouping unit tests |
| UDP / QUIC / other users' processes | ⛔ | documented limitation (TCP, own processes) |

## History

| feature | status | how it was verified |
|---|---|---|
| Hourly buckets per adapter/router/application; daily, weekly, monthly; retention | ✅ | SQLite tests incl. counter resets; integration test counters → DB → CSV |
| CSV / JSON export with formula-injection guard | ✅ | unit tests |

## Routing

| feature | status | how it was verified |
|---|---|---|
| Single, failover, load balancing (ECMP), weighted | ✅ | plan unit tests; **applied and restored on the real kernel** (veth pairs in a network namespace): per-adapter tables, rules, multipath route and hash policy, `tc`, nftables, rollback on failure, state restore |
| Automatic failover / recovery from health | 🟡 | re-planning logic tested; PolicyKit re-authorisation cycle not exercised (no polkit in the container) |
| Egress bandwidth limit per adapter | ✅ | applied with `tc` in the namespace test; download limiting not implemented |
| Per-application adapter preference | 🟡 | nftables cgroup→mark rules verified against a real cgroup; the whole `systemd-run` launch flow was **not run end-to-end** (no systemd user session) |
| Privileged helper via `pkexec` | 🟡 | helper binary tested directly (refuses non-root, rejects bad/tampered plans, apply/restore on the real kernel); the `pkexec` + PolicyKit hop is untested here |
| Bonded mode | ⛔ | design only (`docs/BONDING.md`); UI says so and refuses to apply |

## Application shell

| feature | status | how it was verified |
|---|---|---|
| Message passing GUI ↔ services, demo mode (clearly labelled), real mode | ✅ | end-to-end tests of the whole service layer in both modes through the same channels the GUI uses |
| Refuses to run as root | ✅ | by inspection (check at start-up) |
| Window on a real display | 🟡 | frames rendered headlessly (no panics, expected commands emitted); never opened on a screen in the container |

## Packaging

| item | status |
|---|---|
| `.desktop` entry, icon (SVG + PNGs), PolicyKit policy | ✅ written; icon rendered and inspected |
| `.deb` | 🟡 built and its contents/metadata inspected; not installed on a real Zorin OS system |
| AppImage | ⛔ recipe only (tooling unavailable offline), not built |

## Remaining limitations

See `docs/LIMITATIONS.md` (flow-level balancing, TCP-only per-app data, established connections, IPv4 only,
egress-only limits, `rp_filter`, enterprise Wi-Fi) and `docs/ROADMAP.md`.

## Tests

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets` (no warnings) and `cargo test --workspace` pass.
Test count by crate: see `docs/TESTING.md`.
