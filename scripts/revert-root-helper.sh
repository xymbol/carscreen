#!/usr/bin/env bash
# Remove what apply-root-helper.sh installed. The package's helper and policy are pacman's.
source "$(dirname "$0")/lib.sh"
POLICY=/usr/share/polkit-1/actions/io.github.xymbol.carscreen.policy
if [ -e "$PACKAGE_HELPER" ]; then echo "the carscreen package provides the root helper"; exit 0; fi
[ -e "$LOCAL_HELPER" ] || [ -e "$POLICY" ] || { echo "not installed"; exit 0; }
as_root rm -f "$LOCAL_HELPER" "$POLICY"
log "removed $LOCAL_HELPER and $POLICY"
