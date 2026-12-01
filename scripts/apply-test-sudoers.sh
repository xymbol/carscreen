#!/usr/bin/env bash
# Install the passwordless sudo rules for car testing (carscreen-testing.sudoers, filled in
# for the installing user and the car's Wi-Fi card), checked with visudo first.
source "$(dirname "$0")/lib.sh"
SRC="$(cd "$(dirname "$0")" && pwd)/carscreen-testing.sudoers"
USER_NAME="${SUDO_USER:-$(id -un)}"
IFACE="${1:-$(car_wifi)}"
: "${IFACE:?no built-in Wi-Fi card: pass the interface or set CAR_WIFI}"
TMP=$(mktemp); trap 'rm -f "$TMP"' EXIT
sed -e "s/@USER@/$USER_NAME/g" -e "s/@IFACE@/$IFACE/g" "$SRC" > "$TMP"
visudo -cf "$TMP" >/dev/null
run0 install -m 0440 -o root -g root "$TMP" /etc/sudoers.d/carscreen-testing
log "installed /etc/sudoers.d/carscreen-testing for $USER_NAME on $IFACE"
sudo -n -l /usr/bin/btmgmt class 2 12 >/dev/null && echo "sudo rules active"
