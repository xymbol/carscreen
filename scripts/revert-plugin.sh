#!/usr/bin/env bash
# Disable the bar plugin and remove the link apply-plugin.sh made (a copy is left alone).
source "$(dirname "$0")/lib.sh"
ID=io.github.xymbol.carscreen
DEST="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$ID"
omarchy plugin disable "$ID" >/dev/null 2>&1 || true
if [ -L "$DEST" ]; then
  rm -f "$DEST"
  log "plugin disabled and unlinked"
else
  echo "no plugin link at $DEST"
fi
