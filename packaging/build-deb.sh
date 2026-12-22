#!/bin/sh
# Build netfusion_<version>_<arch>.deb from an already-built release tree.
#
#   cargo build --release -p netfusion-app -p netfusion-helper
#   packaging/build-deb.sh            # writes dist/netfusion_<version>_<arch>.deb
#
# Needs only dpkg-deb (no cargo-deb, no fakeroot: --root-owner-group does the ownership).
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
ARCH=$(dpkg --print-architecture)
BIN=target/release/netfusion
HELPER=target/release/netfusion-helper
for f in "$BIN" "$HELPER"; do
    [ -x "$f" ] || { echo "missing $f — run: cargo build --release -p netfusion-app -p netfusion-helper" >&2; exit 1; }
done

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
PKG="$STAGE/netfusion_${VERSION}_${ARCH}"

install -d "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/libexec" "$PKG/usr/share/applications" \
    "$PKG/usr/share/polkit-1/actions" "$PKG/usr/share/doc/netfusion" "$PKG/usr/share/icons/hicolor/scalable/apps"
install -m 0755 "$BIN" "$PKG/usr/bin/netfusion"
install -m 0755 "$HELPER" "$PKG/usr/libexec/netfusion-helper"
if command -v strip >/dev/null 2>&1; then
    strip --strip-unneeded "$PKG/usr/bin/netfusion" "$PKG/usr/libexec/netfusion-helper" || true
fi
install -m 0644 packaging/netfusion.desktop "$PKG/usr/share/applications/netfusion.desktop"
install -m 0644 packaging/polkit/org.netfusion.helper.policy "$PKG/usr/share/polkit-1/actions/org.netfusion.helper.policy"
install -m 0644 packaging/polkit/50-netfusion-failover.rules.example "$PKG/usr/share/doc/netfusion/50-netfusion-failover.rules.example"
install -m 0644 assets/netfusion.svg "$PKG/usr/share/icons/hicolor/scalable/apps/netfusion.svg"
for s in 48 128 256 512; do
    install -d "$PKG/usr/share/icons/hicolor/${s}x${s}/apps"
    install -m 0644 "assets/netfusion-$s.png" "$PKG/usr/share/icons/hicolor/${s}x${s}/apps/netfusion.png"
done
cp README.md LICENSE docs/*.md "$PKG/usr/share/doc/netfusion/"
chmod 0644 "$PKG"/usr/share/doc/netfusion/*
cat > "$PKG/usr/share/doc/netfusion/copyright" <<'COPY'
NetFusion is released under the MIT License (see the LICENSE file in the source tree). Dependencies keep their own licences.
COPY

INSTALLED_KB=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: netfusion
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: NetFusion contributors <netfusion@localhost>
Depends: libc6 (>= 2.35), network-manager, pkexec | policykit-1, iproute2, nftables, systemd, libxkbcommon0, libwayland-client0, libgl1
Recommends: libxkbcommon-x11-0, libx11-6, libxcursor1, libxi6, libxrandr2, libwayland-cursor0, libwayland-egl1, libegl1, mesa-vulkan-drivers
Suggests: libnotify-bin
Description: Use several internet connections at once, with live monitoring
 NetFusion manages multiple simultaneous internet connections (several Wi-Fi
 adapters and/or Ethernet): live per-adapter and per-application traffic,
 connection health, per-adapter speed tests, usage history, Wi-Fi management
 through NetworkManager, and routing modes (single, failover, load balancing,
 weighted load balancing).
 .
 Load balancing spreads separate connections across links. It does not make a
 single download faster. Routing changes go through a small PolicyKit helper
 and are fully reversible.
CONTROL

cat > "$PKG/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
exit 0
POSTINST
cat > "$PKG/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
# never leave NetFusion's routing rules behind when the program is removed
if [ "$1" = "remove" ] || [ "$1" = "purge" ]; then
    [ -x /usr/libexec/netfusion-helper ] && /usr/libexec/netfusion-helper restore >/dev/null 2>&1 || true
fi
exit 0
PRERM
cat > "$PKG/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
if [ "$1" = "purge" ]; then
    rm -rf /var/lib/netfusion
fi
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
exit 0
POSTRM
chmod 0755 "$PKG/DEBIAN/postinst" "$PKG/DEBIAN/prerm" "$PKG/DEBIAN/postrm"

mkdir -p dist
dpkg-deb --build --root-owner-group "$PKG" "dist/netfusion_${VERSION}_${ARCH}.deb" >/dev/null
echo "built dist/netfusion_${VERSION}_${ARCH}.deb"
dpkg-deb --info "dist/netfusion_${VERSION}_${ARCH}.deb" | sed -n '1,14p'
