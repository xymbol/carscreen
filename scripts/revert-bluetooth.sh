#!/usr/bin/env bash
# Undo apply-bluetooth.sh through the root helper: put the original /etc/bluetooth/main.conf
# back and restart bluetoothd (briefly drops connected Bluetooth devices). Usage:
# revert-bluetooth.sh [-y]
source "$(dirname "$0")/lib.sh"
[ -x "$HELPER" ] || { echo "no root helper: nothing carscreen can revert" >&2; exit 1; }
if [ "${1:-}" != -y ]; then
  read -r -p "This restarts bluetoothd and drops connected Bluetooth devices for a moment. Continue? [y/N] " a
  [ "$a" = y ] || exit 1
fi
pkexec "$HELPER" bt-config-revert
# An older install kept its backup here, in user-writable state; it is never restored.
rm -f "$STATE_DIR/backups/main.conf"
log "restored /etc/bluetooth/main.conf; bluetoothd restarted"
bluetoothctl show | grep -E 'Class|Powered'
