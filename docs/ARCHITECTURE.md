# NetFusion architecture

NetFusion is a Rust workspace. The GUI is an unprivileged `egui`/`eframe` application; background work runs on a
Tokio runtime in a second thread; the only privileged code is a tiny helper started through PolicyKit.

```
                    ┌────────────────────────── netfusion (one process, normal user) ─────────────────────────┐
                    │                                                                                          │
   main thread      │   netfusion-ui  (egui)                         services thread (Tokio runtime)           │
   ───────────      │   Model + pages                                 stats_loop      → Snapshot               │
   window, input,   │      │  UiCommand  ─────── std::mpsc ─────────▶ process_loop    → Processes             │
   painting         │      │                                          health_loop     → Health, HealthChanged   │
                    │      ◀──── ServiceEvent ── std::mpsc ───────── wifi_loop       → Wifi*                  │
                    │                                                 speed_svc       → SpeedTest*             │
                    │                                                 routing_loop    → Routing                │
                    │                                                 storage/history → History, ExportDone    │
                    └─────────────────────────────────────────────────────────┬────────────────────────────────┘
                                                                              │ pkexec (PolicyKit asks the user)
                                                                              ▼
                                                      netfusion-helper (root, ~100 lines): apply | restore | status
                                                      re-validates the typed plan, runs `ip`/`tc`/`nft` by execve,
                                                      records an inverse for every step in /var/lib/netfusion/applied.json
```

## Crates

| crate | responsibility | depends on |
|---|---|---|
| `netfusion-core` | data model, configuration (TOML), units, rate history, `UiCommand`/`ServiceEvent`, `SecretString` | – |
| `netfusion-network` | adapter discovery, `/proc/net/dev` statistics, health probes, `StatsEngine`, demo provider | core |
| `netfusion-wifi` | `WifiProvider` trait; NetworkManager over D-Bus (`zbus`); mock provider | core |
| `netfusion-monitor` | per-application accounting via netlink `sock_diag` + `/proc/<pid>/fd` | core |
| `netfusion-routing` | typed routing operations, plan builder, executor with rollback | core |
| `netfusion-speedtest` | interface-bound latency/jitter/loss, download and upload | core, network |
| `netfusion-storage` | SQLite history, in-memory accumulator, CSV/JSON export | core |
| `netfusion-ui` | egui pages, themes, UI state (`Model`) | **core only** |
| `netfusion-app` | binary `netfusion`: wires services to the UI, notifications, launch wrapper | all above |
| `netfusion-helper` | binary `netfusion-helper`: the privileged helper | routing |

The UI depends on `netfusion-core` only. It never touches `/proc`, D-Bus, SQLite or the network, which keeps it
testable: the whole UI runs headlessly in tests with scripted `ServiceEvent`s.

## Data flow and honesty rules

* **Throughput** = difference of the kernel's `/proc/net/dev` byte counters divided by the *measured* elapsed time.
  Counter resets (unplugged USB adapter, driver reload) are detected and produce no spike.
* **Health** = a TCP connect to a configured `host:port`, bound to the adapter with `SO_BINDTODEVICE`, so each
  adapter is tested through itself. "Loss" therefore means *probe* loss, not ICMP loss. A small state machine with
  hysteresis turns results into events (router disconnected, internet unavailable, recovered, high latency).
* **Speed tests** use `reqwest` with the interface bound and proxies disabled. If the adapter cannot carry the test the
  test **fails** — it never falls back to the default route and never reports a number it did not measure.
* **Per-application traffic** is read from kernel per-socket byte counters (see *Application monitor* below).
* **Demo mode** (`--demo`) swaps every data source for a clearly labelled simulation: adapter models say
  `SIMULATED`, the window shows a permanent banner, speed-test results say `SIMULATED`, routing "applies" nothing,
  and nothing is written to the user's configuration. Normal mode never uses simulated data.

## Application monitor

* `NETLINK_SOCK_DIAG` with `INET_DIAG_INFO` returns `tcp_info` for every TCP socket; `tcpi_bytes_acked` (sent) and
  `tcpi_bytes_received` are the per-socket counters. No root needed, nothing is sniffed.
* Sockets are attributed to processes by matching `socket:[inode]` in `/proc/<pid>/fd`. A normal user can read only
  their own processes' tables; other sockets are reported as **unattributed**, never guessed.
* **TCP only.** UDP/QUIC sockets have no byte counters in `sock_diag`. Traffic of a QUIC-heavy application is
  under-reported. Bytes of connections that open and close between two samples are lost.
* **eBPF evaluated, not shipped.** Counting every protocol exactly (cgroup/skb programs or kprobes on
  `tcp_sendmsg`/`udp_sendmsg`) would need a privileged loader, kernel-version-specific BTF handling and a much larger
  trusted base than the helper. It is listed in the roadmap as an opt-in privileged module.

## Routing

All routing is built from a closed set of typed operations (`Op`): per-adapter routing tables, source-based
`ip rule`, a main-table default route (single route, failover metrics, or ECMP multipath with
`fib_multipath_hash_policy=1`), `tc` token-bucket egress limit, and an nftables table `inet netfusion` with
cgroup→mark rules and masquerade. Each `Op` becomes a `CommandSpec` (program + argument vector) executed with
`execve`. **No shell is ever involved and no user text is interpolated into a command line.**

NetFusion owns a fixed namespace and refuses anything outside it:

| resource | NetFusion range |
|---|---|
| routing tables | 4200 – 4231 |
| `ip rule` priorities | 11000 – 11999 |
| main-table metrics | 50 – 99 (NetworkManager uses ≥ 100) |
| firewall marks | `0x4e460001` – `0x4e4600ff` |
| nftables | table `inet netfusion` only |

* **Reversibility.** `apply` first restores any earlier state, then runs the steps; after *each* step an inverse is
  written to the state file. A failing step rolls back everything done so far. `restore` replays the inverses, so
  recovery works even after a crash. `pkexec /usr/libexec/netfusion-helper restore` is always safe to run.
* **Failover.** The app re-plans when link health changes; unhealthy links are dropped from the plan and return when
  they recover (unless "return to primary automatically" is off). Applying needs authorisation each time the PolicyKit
  grant (`auth_admin_keep`) expires — see `docs/INSTALL.md` for the optional rule for unattended failover.
* **Per-application preference.** nftables can only match a cgroup that already exists. Launching therefore works as:
  start the program in a transient scope (`systemd-run --user --scope --unit=netfusion-<id>`) whose first action is to
  wait for a "ready" file → wait until the scope's cgroup exists → apply the plan including that scope → create the
  ready file → the wrapper `exec`s the program. If routing cannot be applied the scope is stopped and the program
  never runs un-routed. Only *new* connections of programs started this way are affected (see `docs/LIMITATIONS.md`).
* **Bonded mode** is a design only (`docs/BONDING.md`); the plan builder refuses it with an explanation.

## Wi-Fi

`NetworkManagerWifi` implements `WifiProvider` with hand-written `zbus` proxies (devices, access points, settings,
active connections). Scans use `RequestScan` and fall back to cached results when NetworkManager rate-limits.

* Passwords are `SecretString`: zeroised on drop, `Debug` prints `***`, not `Serialize`, so they cannot reach logs or
  the configuration file. They are passed once inside `AddAndActivateConnection`; NetworkManager stores them.
* A wrong password is detected from the device state (`FAILED` with an authentication reason, or stuck in
  `NEED_AUTH` for 15 s while a password was supplied). The attempt is then disconnected and the half-created profile
  is deleted, so failed attempts leave nothing behind.
* Profiles are bound to the adapter (`interface-name`) so two adapters can be connected to two different routers.
* "Disable adapter" sets `Autoconnect=false` and disconnects; NetFusion does not rfkill hardware.
* NetworkManager changes are event-driven (`PropertiesChanged` signals) with a 10 s fallback poll.

## Storage

SQLite (bundled, WAL). Traffic is accumulated in memory and flushed in one transaction per minute into hourly
buckets (`usage`: adapter × router, `app_usage`), plus `health_events` and `speedtests`. Daily/weekly/monthly views
are `strftime` groupings in local time. Retention cleanup runs on start-up and daily. CSV export neutralises
spreadsheet-formula injection (cells starting with `=`, `+`, `-`, `@`).

## Security model

| threat | mitigation |
|---|---|
| a GUI bug owns the machine | the GUI refuses to run as root and holds no privileges |
| arbitrary command execution through the helper | helper input is a typed `Plan`, re-validated inside the helper; closed `Op` set; fixed namespace; interface names `[A-Za-z0-9._-]{1,15}` not starting with `-`; no shell |
| lock-out after a bad change | every step has a recorded inverse; automatic rollback; `restore` at any time |
| Wi-Fi password leakage | `SecretString`, never in config, logs, `Debug`, or history |
| fake data | health, speed tests and per-app data are measured or absent; demo data is labelled |
| unprivileged apps abusing the helper | PolicyKit `auth_admin_keep`; the optional passwordless rule is off by default and documented as a trade-off |
