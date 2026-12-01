#!/usr/bin/env bash
# Registers tools/browser-location-host.py with Chromium as the native messaging host for the
# Carscreen location extension (browser/). User level, no root. Load the extension itself
# from chrome://extensions (Developer mode, "Load unpacked", the browser/ folder).
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
DIR="${XDG_CONFIG_HOME:-$HOME/.config}/chromium/NativeMessagingHosts"
mkdir -p "$DIR"
cat >"$DIR/io.github.xymbol.carscreen.json" <<JSON
{
  "name": "io.github.xymbol.carscreen",
  "description": "carscreen: the car's GPS position for the browser",
  "path": "$REPO/tools/browser-location-host.py",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://effknklbmbfjbpcgmllbmfafhgnigcoe/"]
}
JSON
echo "native host registered: $DIR/io.github.xymbol.carscreen.json"
