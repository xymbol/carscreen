#!/usr/bin/env bash
# From a checkout: give the logged-in seat user access to /dev/uinput (udev uaccess tag), for
# the touch path. The package ships the same rule in /usr/lib/udev/rules.d.
source "$(dirname "$0")/lib.sh"
if ((PACKAGED)); then echo "the carscreen package provides uinput access"; exit 0; fi
RULE=/etc/udev/rules.d/70-carscreen-uinput.rules
printf '%s\n' '# carscreen: seat user may create virtual input devices (touch path).' \
  'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' \
  | as_root tee "$RULE" >/dev/null
as_root udevadm control --reload
as_root udevadm trigger --action=change --name-match=uinput
log "wrote $RULE"
