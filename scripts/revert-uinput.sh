#!/usr/bin/env bash
# Undo apply-uinput.sh: remove carscreen's rule. The file name is carscreen's own, so there is
# nothing of anyone else's to restore.
source "$(dirname "$0")/lib.sh"
if ((PACKAGED)); then echo "the carscreen package provides uinput access"; exit 0; fi
RULE=/etc/udev/rules.d/70-carscreen-uinput.rules
as_root rm -f "$RULE"
as_root udevadm control --reload
as_root udevadm trigger --action=change --name-match=uinput
rm -f "$STATE_DIR/backups/uinput.rules"
log "removed $RULE"
