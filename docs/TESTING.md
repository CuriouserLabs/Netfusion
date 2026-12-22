# Testing NetFusion

## Running everything

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

All three are clean at release time. 147 tests pass, 0 fail.

## What is covered

| Crate / suite | Tests | What it checks |
|---|---|---|
| netfusion-core | 24 | models, units, config load/save, event types |
| netfusion-network | 23 | adapter discovery parsing, gateways, health, engine with mock providers |
| netfusion-monitor | 15 | /proc/net/dev deltas, sock_diag over loopback, per-process attribution |
| netfusion-storage | 13 | SQLite buckets, retention, CSV/JSON export (formula-injection guard) |
| netfusion-routing | 24 | plan building, policy modes, validation, rollback, namespace limits |
| netfusion-speedtest | 11 | interface-bound test over `lo`, no fallback to other adapters, simulated demo |
| netfusion-wifi | 10 | NetworkManager helpers, mock provider, secret redaction, WEP/802.1X refusal |
| netfusion-ui | 15 | model/state helpers, headless render of every page in both themes |
| netfusion-app | 2 | end-to-end demo mode; real mode degrades gracefully |
| netfusion-helper | 2 | CLI behaviour, plan re-validation |
| tests/pipeline | 4 | scan, plan, preview, apply, restore through the service layer |
| tests/security | 4 | tampered plan rejected, unsafe names, no password leakage |

## What was exercised on a real system

- sock_diag over loopback
- TCP health probe bound to `lo`
- interface-bound speed test over `lo`
- helper apply and restore inside a network namespace with veth pairs (multipath routes, rules, tc, nft, sysctl, rollback on failure)

## What is NOT verified

These were compiled and, where possible, unit-tested, but never run for real:

- NetworkManager D-Bus code against a live NetworkManager
- The GUI on a real display (only headless frame rendering)
- The pkexec / PolicyKit authorisation hop
- The per-app `systemd-run` launch flow end to end
- A real internet speed test
- Installing the .deb on Zorin OS 18.1
- The AppImage (recipe only)
- Desktop notifications

Please run through these on your own machine and report problems.
