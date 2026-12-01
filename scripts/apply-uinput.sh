#!/usr/bin/env bash
# Give the logged-in seat user access to /dev/uinput (udev uaccess tag), for the touch path.
source "$(dirname "$0")/lib.sh"
RULE=/etc/udev/rules.d/70-carscreen-uinput.rules
if [ -e "$RULE" ] && [ ! -e "$STATE_DIR/backups/uinput.rules" ]; then
  cp -a "$RULE" "$STATE_DIR/backups/uinput.rules"
fi
printf '%s\n' '# carscreen: seat user may create virtual input devices (touch path).' \
  'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' \
  | as_root tee "$RULE" >/dev/null
as_root udevadm control --reload
as_root udevadm trigger --action=change --name-match=uinput
log "wrote $RULE"
