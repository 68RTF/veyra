#!/usr/bin/env bash
# Run a test command without activating services on the desktop session.
set -euo pipefail
TMP_DIR=$(mktemp -d)
trap 'rm -rf -- "$TMP_DIR"' EXIT
export XDG_DATA_HOME="$TMP_DIR/data" XDG_CACHE_HOME="$TMP_DIR/cache"
export GDK_BACKEND=x11 NO_AT_BRIDGE=1
unset WAYLAND_DISPLAY
export XDG_RUNTIME_DIR="$TMP_DIR/runtime" XDG_CONFIG_HOME="$TMP_DIR/config"
export GIO_USE_VFS=local GSETTINGS_BACKEND=memory GTK_USE_PORTAL=0
mkdir -m 700 "$XDG_RUNTIME_DIR"
# Do not activate desktop portals, file managers or other services on the test bus.
cat >"$TMP_DIR/session.conf" <<'BUS'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>
BUS
dbus-run-session --config-file="$TMP_DIR/session.conf" -- "$@"
