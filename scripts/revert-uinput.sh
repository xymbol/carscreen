#!/usr/bin/env bash
# Undo apply-uinput.sh: restore the previous rule file if there was one, else remove ours.
source "$(dirname "$0")/lib.sh"
RULE=/etc/udev/rules.d/70-carscreen-uinput.rules
if [ -e "$STATE_DIR/backups/uinput.rules" ]; then
  as_root cp -a "$STATE_DIR/backups/uinput.rules" "$RULE"
  rm -f "$STATE_DIR/backups/uinput.rules"
else
  as_root rm -f "$RULE"
fi
as_root udevadm control --reload
as_root udevadm trigger --action=change --name-match=uinput
log "reverted $RULE"
