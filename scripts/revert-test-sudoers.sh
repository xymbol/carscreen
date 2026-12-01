#!/usr/bin/env bash
# Remove the passwordless sudo rules installed by apply-test-sudoers.sh.
source "$(dirname "$0")/lib.sh"
run0 rm -f /etc/sudoers.d/carscreen-testing
log "removed /etc/sudoers.d/carscreen-testing"
