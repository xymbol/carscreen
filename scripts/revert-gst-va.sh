#!/usr/bin/env bash
# Remove gst-plugin-va, only if apply-gst-va.sh installed it.
source "$(dirname "$0")/lib.sh"
if [ ! -e "$STATE_DIR/gst-va.installed-by-us" ]; then
  echo "gst-plugin-va was not installed by apply-gst-va.sh; leaving it."
  exit 0
fi
as_root pacman -Rns --noconfirm gst-plugin-va
rm -f "$STATE_DIR/gst-va.installed-by-us"
log "removed gst-plugin-va"
