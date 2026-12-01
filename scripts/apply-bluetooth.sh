#!/usr/bin/env bash
# Present the laptop's Bluetooth adapter with an iPhone Class of Device (0x7a020c), the one
# system setting libs/bluetooth needs. Backs up /etc/bluetooth/main.conf, sets Class in
# [General], restarts bluetoothd. The restart briefly drops every connected Bluetooth device
# (headsets reconnect on their own). Usage: [DEVICE_ID=bluetooth:VVVV:PPPP:RRRR] apply-bluetooth.sh [-y]
# DEVICE_ID also sets the Device ID record (SDP 0x1200) that cars read; by default it stays
# BlueZ's own. An iPhone 17 Pro reports bluetooth:004C:791E:1B20 (read from one, 2026-11-23).
# --class-only: main.conf is already set; only put the phone class back on the adapter, which
# bluetoothd replaces with the laptop's on every start (no restart, nothing drops).
source "$(dirname "$0")/lib.sh"
if [ "${1:-}" = --class-only ]; then
  bt_class
  log "btmgmt class phone/smartphone"
  exit 0
fi
CONF=/etc/bluetooth/main.conf
CLASS=0x7a020c
if [ "${1:-}" != -y ]; then
  read -r -p "This restarts bluetoothd and drops connected Bluetooth devices for a moment. Continue? [y/N] " a
  [ "$a" = y ] || exit 1
fi
if [ ! -e "$STATE_DIR/backups/main.conf" ]; then
  cp -a "$CONF" "$STATE_DIR/backups/main.conf"
fi
TMP=$(mktemp)
awk -v cls="$CLASS" -v did="${DEVICE_ID:-}" '
  /^\[General\]/ { print; print "Class = " cls; if (did != "") print "DeviceID = " did; in_general = 1; next }
  /^\[/ { in_general = 0 }
  in_general && /^[[:space:]]*#?[[:space:]]*Class[[:space:]]*=/ { next }
  in_general && did != "" && /^[[:space:]]*#?[[:space:]]*DeviceID[[:space:]]*=/ { next }
  { print }
' "$STATE_DIR/backups/main.conf" > "$TMP"
grep -q "^Class = $CLASS" "$TMP" || { echo "no [General] section in $CONF" >&2; rm -f "$TMP"; exit 1; }
as_root install -m 644 "$TMP" "$CONF"
rm -f "$TMP"
as_root systemctl restart bluetooth
sleep 2
# bluetoothd's hostname plugin overrides Class from the chassis type ("laptop"), so set the
# major/minor class directly as well: phone (2), smartphone (12). Lasts until bluetoothd restarts.
bt_class
log "bluetooth Class $CLASS${DEVICE_ID:+, DeviceID $DEVICE_ID} in $CONF; bluetoothd restarted; btmgmt class phone/smartphone"
bluetoothctl show | grep -E 'Class|Powered'
