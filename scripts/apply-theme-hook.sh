#!/usr/bin/env bash
# Link scripts/hooks/theme-set into Omarchy's theme-set hooks, so a theme switch during a car
# session puts the car screen's size back at once. carscreen.service runs it as it starts (and
# revert-theme-hook.sh as it stops). A link, so changes in the repo apply.
source "$(dirname "$0")/lib.sh"
HOOKS="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/hooks/theme-set.d"
TARGET="$CARSCREEN_DIR/scripts/hooks/theme-set"
[ "$(readlink "$HOOKS/50-carscreen" 2>/dev/null)" = "$TARGET" ] && exit 0
mkdir -p "$HOOKS"
ln -sfn "$TARGET" "$HOOKS/50-carscreen"
log "theme-set hook linked at $HOOKS/50-carscreen"
