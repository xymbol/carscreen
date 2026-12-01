#!/usr/bin/env bash
# Undo apply-wifi-vif-test.sh: drop the test profile and remove the second interface.
source "$(dirname "$0")/lib.sh"
VIF=carplay0; NAME=carplay-vif-test
nmcli connection down "$NAME" >/dev/null 2>&1 || true
nmcli connection delete "$NAME" >/dev/null 2>&1 || true
if ip link show "$VIF" >/dev/null 2>&1; then
  as_root iw dev "$VIF" del
fi
log "vif test: removed $VIF and $NAME"
nmcli -t -f DEVICE,STATE,CONNECTION device | grep '^wlp' || true
