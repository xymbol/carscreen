#!/usr/bin/env bash
# Disable and remove the bar widget that apply-plugin.sh added or linked.
source "$(dirname "$0")/lib.sh"
ID=io.github.xymbol.carscreen
DEST="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$ID"
omarchy plugin disable "$ID" >/dev/null 2>&1 || true
if [ -L "$DEST" ]; then
  rm -f "$DEST"
  log "plugin disabled and unlinked"
elif [ -e "$DEST" ]; then
  omarchy plugin remove "$ID" --yes
  log "plugin removed"
else
  echo "no plugin at $DEST"
fi
