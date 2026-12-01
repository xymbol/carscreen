#!/usr/bin/env bash
# Undo apply-car-wifi.sh: bring the car profile down and the previous connection back up.
# The car profile is kept for next time; pass --delete to remove it.
# Usage: revert-car-wifi.sh [--delete] [iface]
source "$(dirname "$0")/lib.sh"
DELETE=""; [ "${1:-}" = --delete ] && { DELETE=1; shift; }
IFACE="${1:-$(car_wifi)}"; NAME=carscreen-car
: "${IFACE:?no built-in Wi-Fi card: pass the interface or set CAR_WIFI}"
nmcli connection down "$NAME" 2>/dev/null || true
if [ -s "$STATE_DIR/car-wifi.previous" ]; then
  nmcli connection up "$(cat "$STATE_DIR/car-wifi.previous")" ifname "$IFACE" || true
  rm -f "$STATE_DIR/car-wifi.previous"
fi
[ -n "$DELETE" ] && nmcli connection delete "$NAME" >/dev/null 2>&1 || true
log "car wifi down on $IFACE${DELETE:+, profile deleted}"
nmcli -t -f DEVICE,STATE,CONNECTION device | grep "^$IFACE:" || true
