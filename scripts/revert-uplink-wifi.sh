#!/usr/bin/env bash
# Undo apply-uplink-wifi.sh: bring the uplink profile down and delete it (it holds a copy of the
# home network's secrets). Usage: revert-uplink-wifi.sh
source "$(dirname "$0")/lib.sh"
NAME=carscreen-uplink
nmcli connection down "$NAME" >/dev/null 2>&1 || true
nmcli connection delete "$NAME" >/dev/null 2>&1 || true
log "uplink wifi down, profile $NAME deleted"
