#!/usr/bin/env bash
# Remove the theme-set hook linked by apply-theme-hook.sh.
source "$(dirname "$0")/lib.sh"
LINK="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/hooks/theme-set.d/50-carscreen"
[ -L "$LINK" ] || exit 0
rm -f "$LINK"
log "theme-set hook removed"
