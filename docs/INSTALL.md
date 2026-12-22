# Installing NetFusion on Zorin OS 18.1 (and other Ubuntu-based systems)

Zorin OS 18.1 is based on Ubuntu 24.04 (GNOME 46, Wayland or X11, NetworkManager, PolicyKit, systemd, cgroup v2).
Everything NetFusion needs is already part of a default Zorin OS install except `nftables` on minimal systems.

## 1. From the .deb package (recommended)

```bash
sudo apt install ./netfusion_0.1.0_amd64.deb
```

`apt` pulls in the dependencies below. Start **NetFusion** from the application menu, or run `netfusion`.
Try it without touching your system: `netfusion --demo` (clearly labelled simulated data).

The package installs:

| file | purpose |
|---|---|
| `/usr/bin/netfusion` | the application (runs as you, refuses to run as root) |
| `/usr/libexec/netfusion-helper` | the privileged helper, started only through `pkexec` |
| `/usr/share/polkit-1/actions/org.netfusion.helper.policy` | PolicyKit action (administrator password, remembered briefly) |
| `/usr/share/applications/netfusion.desktop`, icons | menu entry |

## 2. System dependencies

| package | needed for |
|---|---|
| `network-manager` | Wi-Fi scanning/connecting (D-Bus). Without it everything else still works. |
| `pkexec` (or `policykit-1`) | starting the privileged helper |
| `iproute2` | `ip route`, `ip rule`, `tc` |
| `nftables` | per-application rules and masquerade |
| `systemd` | `systemd-run --user --scope` for per-application launch |
| `libxkbcommon0`, `libwayland-client0`, `libgl1` | the window (Wayland/X11 + OpenGL) |
| recommended: `libxkbcommon-x11-0 libx11-6 libxcursor1 libxi6 libxrandr2 libegl1 mesa-vulkan-drivers` | X11 sessions and GPU back-ends |
| optional: a notification daemon (GNOME has one) | desktop notifications |

Check the kernel features: `stat -fc %T /sys/fs/cgroup` should print `cgroup2fs`; `ip -V`, `nft --version`.

## 3. Build from source

```bash
sudo apt install build-essential          # a C compiler is needed for the bundled SQLite
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust ≥ 1.95 (tested with 1.97)
cargo build --release -p netfusion-app -p netfusion-helper
sudo packaging/install-helper.sh install target/release/netfusion-helper   # routing changes need the helper
./target/release/netfusion
```

Build the package yourself: `packaging/build-deb.sh` → `dist/netfusion_<version>_<arch>.deb`.

If the link step reports missing X11/Wayland/GL development files on your system, install
`libxkbcommon-dev libwayland-dev libx11-dev libgl1-mesa-dev` and retry.

## 4. AppImage

`packaging/appimage/build-appimage.sh` contains the recipe (needs `linuxdeploy`). An AppImage is unprivileged and
cannot carry the helper, so run `packaging/install-helper.sh install` once if you want routing changes. Monitoring,
Wi-Fi, speed tests and history work without it. *The AppImage was not built or tested for this release.*

## 5. Using it safely

* The first time you press **Apply** in *Connection Manager*, PolicyKit asks for your administrator password. The
  authorisation is remembered for a few minutes (`auth_admin_keep`).
* **Restore default routing** (button, or `pkexec /usr/libexec/netfusion-helper restore`) removes every route, rule and
  firewall entry NetFusion created. Routing state does not survive a reboot anyway (kernel tables are in memory).
* `pkexec /usr/libexec/netfusion-helper status` lists what is currently applied.
* **Unattended failover:** after the PolicyKit grant expires, an automatic re-plan asks for the password again. If you
  accept the security trade-off, copy `/usr/share/doc/netfusion/50-netfusion-failover.rules.example` to
  `/etc/polkit-1/rules.d/50-netfusion-failover.rules` (read the comments first; it lets the `netdev` group run the helper
  without a password).
* Two adapters on **different routers** is the intended use. Two adapters joined to the **same** router share that
  router's uplink; NetFusion will balance between them but cannot create bandwidth the router does not have.
* If replies get lost with several adapters, loosen reverse-path filtering:
  `sudo sysctl -w net.ipv4.conf.all.rp_filter=2 net.ipv4.conf.default.rp_filter=2`.

## 6. Files

| path | content |
|---|---|
| `~/.config/netfusion/config.toml` | settings (never Wi-Fi passwords) |
| `~/.local/share/netfusion/netfusion.sqlite3` | usage history (SQLite) |
| `/var/lib/netfusion/applied.json` | helper's rollback state (root only) |

## 7. Uninstall

```bash
sudo apt remove netfusion         # the removal script first restores default routing
sudo apt purge netfusion          # also deletes /var/lib/netfusion
rm -rf ~/.config/netfusion ~/.local/share/netfusion    # your own settings and history
```
