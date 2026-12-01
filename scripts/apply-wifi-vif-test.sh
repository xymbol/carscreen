#!/usr/bin/env bash
# Two-connection test on the built-in card: add a second managed interface (carplay0) on phy0
# and join a network on it while the main interface keeps its connection. Random MAC, never the
# default route, never autoconnect. The password is taken from an existing profile and never
# printed. Usage: apply-wifi-vif-test.sh <ssid> <band a|bg> <profile-with-password>
source "$(dirname "$0")/lib.sh"
SSID="${1:?ssid}"; BAND="${2:?band a or bg}"; SRC="${3:?existing profile holding the password}"
VIF=carplay0; NAME=carplay-vif-test
PSK=$(nmcli -s -g 802-11-wireless-security.psk connection show "$SRC")
[ -n "$PSK" ] || { echo "no password in profile $SRC" >&2; exit 1; }
if ! ip link show "$VIF" >/dev/null 2>&1; then
  as_root iw phy phy0 interface add "$VIF" type managed
fi
for _ in $(seq 20); do nmcli -t -f DEVICE device | grep -qx "$VIF" && break; sleep 0.5; done
nmcli connection delete "$NAME" >/dev/null 2>&1 || true
nmcli connection add type wifi ifname "$VIF" con-name "$NAME" ssid "$SSID" \
  802-11-wireless.band "$BAND" 802-11-wireless.cloned-mac-address random \
  wifi-sec.key-mgmt wpa-psk wifi-sec.psk "$PSK" connection.autoconnect no \
  ipv4.method auto ipv4.never-default yes ipv4.ignore-auto-dns yes ipv4.route-metric 2000 \
  ipv6.method link-local >/dev/null
log "vif test: $VIF added, profile $NAME for $SSID ($BAND)"
nmcli connection up "$NAME" ifname "$VIF"
