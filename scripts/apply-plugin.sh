#!/usr/bin/env bash
# Link the bar plugin (plugin/) into Omarchy's plugins and enable it on the bar. A link, so
# changes in the repo apply (the shell reloads the plugin on its own).
source "$(dirname "$0")/lib.sh"
ID=io.github.xymbol.carscreen
SRC="$(cd "$(dirname "$0")/../plugin" && pwd)"
DEST="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$ID"
if [ -e "$DEST" ] && [ "$(readlink -f "$DEST")" != "$SRC" ]; then
  echo "$DEST exists and is not this repo's plugin; remove it first (omarchy plugin remove $ID)" >&2
  exit 1
fi
mkdir -p "$(dirname "$DEST")"
ln -sfn "$SRC" "$DEST"
omarchy plugin enable "$ID" --section right >/dev/null
log "plugin linked at $DEST and enabled"
