#!/usr/bin/env bash
# Present the laptop's Bluetooth adapter with an iPhone Class of Device (0x7a020c), the one
# system setting libs/bluetooth needs, through the root helper: it sets Class in [General] of
# /etc/bluetooth/main.conf (the original kept in /var/lib/carscreen, root only) and restarts
# bluetoothd, which briefly drops every connected Bluetooth device (headsets reconnect on their
# own). Usage: [DEVICE_ID=bluetooth:VVVV:PPPP:RRRR] apply-bluetooth.sh [-y]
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
[ -x "$HELPER" ] || { echo "no root helper: run scripts/apply-root-helper.sh first" >&2; exit 1; }
if [ "${1:-}" != -y ]; then
  read -r -p "This restarts bluetoothd and drops connected Bluetooth devices for a moment. Continue? [y/N] " a
  [ "$a" = y ] || exit 1
fi
pkexec "$HELPER" bt-config ${DEVICE_ID:+"$DEVICE_ID"}
log "bluetooth Class 0x7a020c${DEVICE_ID:+, DeviceID $DEVICE_ID} in /etc/bluetooth/main.conf; bluetoothd restarted"
bluetoothctl show | grep -E 'Class|Powered'
