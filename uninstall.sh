#!/usr/bin/env bash
# Undo ./install.sh: stop and remove the daemon and the bar widget, the theme hook, the root
# helper, the car's firewall rule, uinput access and the phone Bluetooth class (restarts
# bluetoothd). Packages stay. Logs and known cars stay in ~/.local/state/carscreen unless
# --purge.
#
#   ./uninstall.sh [-y] [--purge]
set -euo pipefail
cd "$(dirname "$0")"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
DONE="$STATE/installed"
YES=0; PURGE=0
for a in "$@"; do
  case "$a" in
    -y|--yes) YES=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) sed -n 2,7p "$0"; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 1 ;;
  esac
done
did() { [ -e "$DONE" ] && grep -qx "$1" "$DONE"; }
if ! ((YES)); then
  [ -t 0 ] || { echo "not a terminal; run with -y" >&2; exit 1; }
  read -r -p "Remove carscreen from this computer? [y/N] " a; [ "$a" = y ] || [ "$a" = Y ] || exit 1
fi
sudo -v

# The user's side first: the daemon undoes a running session as it stops.
scripts/revert-plugin.sh || true
scripts/revert-daemon.sh || true
scripts/revert-theme-hook.sh || true
scripts/revert-car-firewall.sh || true
# Only what install.sh set itself; settings made before it (by hand, or by car-test.sh) stay.
did uinput && { scripts/revert-uinput.sh || true; }
did bluetooth && { scripts/revert-bluetooth.sh -y || true; }
scripts/revert-root-helper.sh || true
rm -f "$DONE"
if ((PURGE)); then
  rm -rf "${STATE:?}"
  echo "Removed $STATE (logs, known cars)."
fi
echo "carscreen is removed. Packages it installed stay."
