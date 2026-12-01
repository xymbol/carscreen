#!/usr/bin/env bash
# Stop and remove the carscreen.service user service installed by apply-daemon.sh. Its kept
# state (cars, settings) stays in ~/.local/state/carscreen/daemon.json.
source "$(dirname "$0")/lib.sh"
UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/carscreen.service"
systemctl --user disable --now carscreen.service 2>/dev/null || true
rm -f "$UNIT"
LINK="$HOME/.local/bin/carscreen"
[ -L "$LINK" ] && case "$(readlink "$LINK")" in */crates/carscreen-daemon/target/*) rm -f "$LINK" ;; esac
systemctl --user daemon-reload
log "carscreen.service removed"
