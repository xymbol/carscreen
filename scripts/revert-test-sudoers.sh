#!/usr/bin/env bash
# Remove the passwordless sudo rules that earlier versions installed for car testing
# (/etc/sudoers.d/carscreen-testing). The root helper now covers every root step a session needs.
source "$(dirname "$0")/lib.sh"
run0 rm -f /etc/sudoers.d/carscreen-testing
log "removed /etc/sudoers.d/carscreen-testing"
