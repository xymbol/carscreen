#!/usr/bin/env bash
# Undoes apply-browser-location.sh. Remove the extension from each browser's extensions page
# by hand.
set -euo pipefail
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
rm -f "$CONFIG"/*/NativeMessagingHosts/io.github.xymbol.carscreen.json \
  "$CONFIG"/BraveSoftware/*/NativeMessagingHosts/io.github.xymbol.carscreen.json
echo "native host removed"
