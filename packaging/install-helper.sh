#!/bin/sh
# Install (or remove) the privileged NetFusion helper and its PolicyKit policy system-wide.
# Needed only when you run NetFusion WITHOUT the .deb package (AppImage, cargo build).
#
#   sudo packaging/install-helper.sh install  path/to/netfusion-helper
#   sudo packaging/install-helper.sh uninstall
set -eu

HELPER_DST=/usr/libexec/netfusion-helper
POLICY_DST=/usr/share/polkit-1/actions/org.netfusion.helper.policy
HERE=$(cd "$(dirname "$0")" && pwd)

if [ "$(id -u)" -ne 0 ]; then
    echo "Please run this with sudo." >&2
    exit 1
fi

case "${1:-}" in
install)
    SRC=${2:-}
    if [ -z "$SRC" ] || [ ! -f "$SRC" ]; then
        echo "usage: $0 install /path/to/netfusion-helper" >&2
        exit 2
    fi
    install -d -m 0755 /usr/libexec
    install -o root -g root -m 0755 "$SRC" "$HELPER_DST"
    install -o root -g root -m 0644 "$HERE/polkit/org.netfusion.helper.policy" "$POLICY_DST"
    echo "Installed $HELPER_DST and the PolicyKit policy."
    ;;
uninstall)
    # undo any routing the helper left behind, then remove it
    if [ -x "$HELPER_DST" ]; then "$HELPER_DST" restore || true; fi
    rm -f "$HELPER_DST" "$POLICY_DST"
    rm -rf /var/lib/netfusion
    echo "Removed the helper, the policy and its state directory."
    ;;
*)
    echo "usage: $0 install /path/to/netfusion-helper | uninstall" >&2
    exit 2
    ;;
esac
