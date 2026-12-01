#!/usr/bin/env bash
# Install gst-plugin-va (VA-API H.264/HEVC encoders and decoders for GStreamer).
source "$(dirname "$0")/lib.sh"
if pacman -Q gst-plugin-va >/dev/null 2>&1; then
  echo "gst-plugin-va already installed; nothing to do."
  exit 0
fi
as_root pacman -S --needed --noconfirm gst-plugin-va
touch "$STATE_DIR/gst-va.installed-by-us"
log "installed gst-plugin-va"
