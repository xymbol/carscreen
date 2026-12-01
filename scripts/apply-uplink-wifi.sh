#!/usr/bin/env bash
# Put a second Wi-Fi card (the uplink) on the network the built-in card is using, so the laptop
# keeps internet while the built-in card serves the car. Home profiles here are tied to the
# built-in card, so this clones the active one into its own profile `carscreen-uplink` (secrets
# stay inside NetworkManager), ties the clone to the uplink card and brings it up. The home
# profile is never touched. Needs no root. Usage: apply-uplink-wifi.sh <uplink iface> [iface]
source "$(dirname "$0")/lib.sh"
UPLINK="${1:?uplink interface}"; IFACE="${2:-$(car_wifi)}"; NAME=carscreen-uplink
: "${IFACE:?no built-in Wi-Fi card: pass the interface or set CAR_WIFI}"
HOME_NET=$(nmcli -g GENERAL.CONNECTION device show "$IFACE" 2>/dev/null || true)
if [ -z "$HOME_NET" ] || [ "$HOME_NET" = "--" ] || [ "$HOME_NET" = carscreen-car ]; then
  echo "nothing to clone: $IFACE has no network of its own" >&2; exit 1
fi
# A fresh clone each time, so the uplink follows whichever network the laptop is on.
nmcli connection delete "$NAME" >/dev/null 2>&1 || true
nmcli connection clone "$HOME_NET" "$NAME" >/dev/null
nmcli connection modify "$NAME" connection.interface-name "$UPLINK" connection.autoconnect no
nmcli --wait 30 connection up "$NAME" ifname "$UPLINK"
log "uplink wifi up on $UPLINK (clone of $HOME_NET)"
ip -br addr show "$UPLINK"
