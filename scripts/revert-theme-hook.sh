#!/usr/bin/env bash
# Remove the theme-set hook linked by apply-theme-hook.sh.
source "$(dirname "$0")/lib.sh"
rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/hooks/theme-set.d/50-carscreen"
log "theme-set hook removed"
