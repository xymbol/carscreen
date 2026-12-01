#!/usr/bin/env bash
# Let the car's head unit reach the laptop on its Wi-Fi network: it sends UDP timing requests
# (and may open connections) to the sender. ufw drops unsolicited inbound traffic otherwise.
# Allows inbound on one interface from one subnet only; revert-car-firewall.sh removes it.
# Usage: apply-car-firewall.sh <subnet, e.g. 192.168.100.0/24> [iface]
source "$(dirname "$0")/lib.sh"
NET="${1:?subnet}"; IFACE="${2:-$(car_wifi)}"
: "${IFACE:?no built-in Wi-Fi card: pass the interface or set CAR_WIFI}"
# Wireless CarPlay also talks over IPv6 link-local on the same interface: both are allowed.
firewall_allow "$IFACE" "$NET"
printf '%s %s v6\n' "$IFACE" "$NET" > "$STATE_DIR/car-firewall.rule"
log "ufw: allow in on $IFACE from $NET"
