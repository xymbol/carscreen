#!/usr/bin/env bash
# Link scripts/hooks/theme-set into Omarchy's theme-set hooks, so a theme switch during a car
# session puts the car screen's size back at once. A link, so changes in the repo apply.
source "$(dirname "$0")/lib.sh"
HOOKS="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/hooks/theme-set.d"
mkdir -p "$HOOKS"
ln -sfn "$(cd "$(dirname "$0")" && pwd)/hooks/theme-set" "$HOOKS/50-carscreen"
log "theme-set hook linked at $HOOKS/50-carscreen"
