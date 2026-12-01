#!/usr/bin/env bash
# Remove the headless output created by apply-headless.sh.
source "$(dirname "$0")/lib.sh"
NAME=CARPLAY-1
hyprctl output remove "$NAME" >/dev/null || true
rm -f "$STATE_DIR/headless"
log "removed headless output $NAME"
