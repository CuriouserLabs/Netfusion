#!/bin/sh
# Build NetFusion-<version>-<arch>.AppImage. NOT exercised in the project's CI sandbox:
# it needs `linuxdeploy` and `appimagetool` (https://github.com/linuxdeploy/linuxdeploy,
# https://github.com/AppImage/appimagetool), which could not be downloaded there.
#
# An AppImage is a read-only, unprivileged bundle. It can show monitoring, Wi-Fi, speed tests and
# history. It CANNOT install the privileged helper, so routing changes need a one-time:
#     sudo packaging/install-helper.sh install target/release/netfusion-helper
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
ARCH=$(uname -m)
APPDIR=$ROOT/dist/AppDir
rm -rf "$APPDIR"
install -d "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
install -m 0755 target/release/netfusion "$APPDIR/usr/bin/netfusion"
install -m 0644 packaging/netfusion.desktop "$APPDIR/usr/share/applications/netfusion.desktop"
install -m 0644 assets/netfusion-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/netfusion.png"
command -v linuxdeploy >/dev/null || { echo "linuxdeploy not found in PATH" >&2; exit 1; }
# Do not bundle GPU/Wayland/X11 libraries: they must match the host's graphics stack.
linuxdeploy --appdir "$APPDIR" --desktop-file packaging/netfusion.desktop --icon-file assets/netfusion-256.png \
    --exclude-library 'libGL*' --exclude-library 'libEGL*' --exclude-library 'libvulkan*' --exclude-library 'libwayland*' \
    --exclude-library 'libX11*' --exclude-library 'libxcb*' --exclude-library 'libxkbcommon*' --output appimage
echo "AppImage written to the current directory"
