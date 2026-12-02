#!/usr/bin/env bash
# Install carscreen's root helper and its polkit action, so car sessions set the Bluetooth class
# and the car's firewall rule without a password (scripts/root/carscreen-helper). The helper is
# copied, owned by root; the repo copy is never run as root.
source "$(dirname "$0")/lib.sh"
SRC="$(cd "$(dirname "$0")/root" && pwd)"
POLICY=/usr/share/polkit-1/actions/io.github.xymbol.carscreen.policy
if [ -e "$PACKAGE_HELPER" ]; then echo "the carscreen package provides the root helper"; exit 0; fi
as_root install -D -o root -g root -m 755 "$SRC/carscreen-helper" "$LOCAL_HELPER"
as_root install -D -o root -g root -m 644 "$SRC/io.github.xymbol.carscreen.policy" "$POLICY"
log "installed $LOCAL_HELPER and $POLICY"
