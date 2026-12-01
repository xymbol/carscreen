#!/usr/bin/env bash
# Remove what apply-root-helper.sh installed.
source "$(dirname "$0")/lib.sh"
POLICY=/usr/share/polkit-1/actions/io.github.xymbol.carscreen.policy
[ -e "$HELPER" ] || [ -e "$POLICY" ] || { echo "not installed"; exit 0; }
as_root rm -f "$HELPER" "$POLICY"
log "removed $HELPER and $POLICY"
