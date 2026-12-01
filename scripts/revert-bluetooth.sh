#!/usr/bin/env bash
# Undo apply-bluetooth.sh: restore /etc/bluetooth/main.conf from the backup and restart
# bluetoothd (briefly drops connected Bluetooth devices). Usage: revert-bluetooth.sh [-y]
source "$(dirname "$0")/lib.sh"
CONF=/etc/bluetooth/main.conf
[ -e "$STATE_DIR/backups/main.conf" ] || { echo "no backup; nothing to revert"; exit 0; }
if [ "${1:-}" != -y ]; then
  read -r -p "This restarts bluetoothd and drops connected Bluetooth devices for a moment. Continue? [y/N] " a
  [ "$a" = y ] || exit 1
fi
as_root install -m 644 "$STATE_DIR/backups/main.conf" "$CONF"
rm -f "$STATE_DIR/backups/main.conf"
as_root systemctl restart bluetooth
sleep 2
log "restored $CONF; bluetoothd restarted"
bluetoothctl show | grep -E 'Class|Powered'
