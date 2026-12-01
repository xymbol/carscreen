#!/usr/bin/env bash
# Remove the rule added by apply-car-firewall.sh.
source "$(dirname "$0")/lib.sh"
[ -s "$STATE_DIR/car-firewall.rule" ] || { echo "no rule recorded"; exit 0; }
read -r IFACE NET _ < "$STATE_DIR/car-firewall.rule"
firewall_clear "$IFACE" "$NET"
rm -f "$STATE_DIR/car-firewall.rule"
log "ufw: removed allow in on $IFACE from $NET"
