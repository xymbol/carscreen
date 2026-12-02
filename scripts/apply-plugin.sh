#!/usr/bin/env bash
# Add the bar widget (https://github.com/xymbol/carscreen-plugin) and enable it on the bar.
# With CARSCREEN_PLUGIN_DIR set to a checkout, link that instead, so edits apply at once.
source "$(dirname "$0")/lib.sh"
ID=io.github.xymbol.carscreen
URL=https://github.com/xymbol/carscreen-plugin
DEST="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$ID"
if [ -n "${CARSCREEN_PLUGIN_DIR:-}" ]; then
  mkdir -p "$(dirname "$DEST")"
  ln -sfn "$(cd "$CARSCREEN_PLUGIN_DIR" && pwd)" "$DEST"
  # The shell learns about a linked plugin only on a rescan.
  omarchy-shell -q shell rescanPlugins
  omarchy plugin enable "$ID" --section right >/dev/null
  log "plugin linked from $CARSCREEN_PLUGIN_DIR and enabled"
elif [ -e "$DEST" ]; then
  omarchy plugin enable "$ID" --section right >/dev/null
  log "plugin already installed; enabled"
else
  omarchy plugin add "$URL" --enable --yes
  log "plugin added from $URL"
fi
