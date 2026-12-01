#!/usr/bin/env bash
# Undoes apply-browser-location.sh. Remove the extension from chrome://extensions by hand.
set -euo pipefail
rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/chromium/NativeMessagingHosts/io.github.xymbol.carscreen.json"
echo "native host removed"
