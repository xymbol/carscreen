#!/usr/bin/env bash
# Registers tools/browser-location-host.py as the native messaging host for the carscreen
# location extension (browser/), in every Chromium browser Omarchy offers: Chromium, Chrome,
# Brave and Edge (the same list as omarchy-install-chromium-copy-url). User level, no root.
# Load the extension itself from the browser's extensions page (Developer mode, "Load
# unpacked", the browser/ folder).
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
BROWSERS=(
  chromium
  google-chrome google-chrome-beta google-chrome-unstable
  BraveSoftware/Brave-Browser BraveSoftware/Brave-Browser-Beta
  BraveSoftware/Brave-Browser-Nightly
  BraveSoftware/Brave-Origin BraveSoftware/Brave-Origin-Beta
  BraveSoftware/Brave-Origin-Nightly
  microsoft-edge microsoft-edge-dev
)
for browser in "${BROWSERS[@]}"; do
  dir="$CONFIG/$browser/NativeMessagingHosts"
  mkdir -p "$dir"
  cat >"$dir/io.github.xymbol.carscreen.json" <<JSON
{
  "name": "io.github.xymbol.carscreen",
  "description": "carscreen: the car's GPS position for the browser",
  "path": "$REPO/tools/browser-location-host.py",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://effknklbmbfjbpcgmllbmfafhgnigcoe/"]
}
JSON
done
echo "native host registered for ${#BROWSERS[@]} browser profiles under $CONFIG"
