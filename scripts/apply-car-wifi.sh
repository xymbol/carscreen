#!/usr/bin/env bash
# Switch the built-in Wi-Fi to a car's network for the drive (libs/bluetooth, "Joining the car's
# Wi-Fi"). Creates or updates the profile `carscreen-car` (never autoconnects, no default route,
# IPv6 link-local), remembers which connection was active on the interface, then brings the car
# profile up. The home profile is never touched. Needs no root (NetworkManager polkit rules for
# the logged-in user). Usage: apply-car-wifi.sh <ssid> <passphrase> [iface]
source "$(dirname "$0")/lib.sh"
SSID="${1:?ssid}"; PSK="${2:?passphrase}"; IFACE="${3:-$(car_wifi)}"; NAME=carscreen-car
: "${IFACE:?no built-in Wi-Fi card: pass the interface or set CAR_WIFI}"
PREV=$(nmcli -g GENERAL.CONNECTION device show "$IFACE" 2>/dev/null || true)
if [ -n "$PREV" ] && [ "$PREV" != "$NAME" ] && [ "$PREV" != "--" ]; then
  printf '%s\n' "$PREV" > "$STATE_DIR/car-wifi.previous"
fi
if ! nmcli -g connection.id connection show "$NAME" >/dev/null 2>&1; then
  nmcli connection add type wifi ifname "$IFACE" con-name "$NAME" ssid "$SSID" >/dev/null
fi
nmcli connection modify "$NAME" \
  802-11-wireless.ssid "$SSID" \
  wifi-sec.key-mgmt wpa-psk wifi-sec.psk "$PSK" \
  connection.autoconnect no \
  ipv4.method auto ipv4.never-default yes ipv4.ignore-auto-dns yes \
  ipv6.method link-local
nmcli connection up "$NAME" ifname "$IFACE"
log "car wifi up on $IFACE (ssid $SSID), previous connection: $([ -n "$PREV" ] && echo saved || echo none)"
ip -br addr show "$IFACE"
