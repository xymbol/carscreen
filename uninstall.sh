#!/usr/bin/env bash
# Undo ./install.sh: stop and remove the daemon (which takes its theme hook with it) and the
# bar widget, the car's firewall rules, the phone Bluetooth class (restarts bluetoothd), uinput
# access and the root helper. Packages stay. Logs and known cars stay in
# ~/.local/state/carscreen unless --purge. A step that fails stays listed, so running this
# again retries it. With the carscreen package installed (moving to it), the package keeps
# Bluetooth, the firewall and its own helper; only what the checkout installed goes.
#
#   ./uninstall.sh [-y] [--purge]
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
PACKAGE=0; pacman -Qq carscreen >/dev/null 2>&1 && PACKAGE=1
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
DONE="$STATE/installed"
YES=0; PURGE=0
for a in "$@"; do
  case "$a" in
    -y|--yes) YES=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) sed -n 2,8p "$0"; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 1 ;;
  esac
done
did() { [ -e "$DONE" ] && grep -qx "$1" "$DONE"; }
undone() { [ -e "$DONE" ] && sed -i "/^$1\$/d" "$DONE"; true; }
FAILED=()
undo() { # step script [args]
  local s=$1; shift
  if "$@"; then undone "$s"; else FAILED+=("$s"); fi
}
if ! ((YES)); then
  [ -t 0 ] || { echo "not a terminal; run with -y" >&2; exit 1; }
  read -r -p "Remove carscreen from this computer? [y/N] " a; [ "$a" = y ] || [ "$a" = Y ] || exit 1
fi
sudo -v

# The user's side first: the daemon undoes a running session as it stops.
undo plugin scripts/revert-plugin.sh
undo daemon scripts/revert-daemon.sh
undo theme-hook scripts/revert-theme-hook.sh
# The rest through the root helper, before it goes.
if ! ((PACKAGE)); then
  undo firewall scripts/revert-car-firewall.sh
  undo bluetooth scripts/revert-bluetooth.sh -y
fi
# Only what install.sh set itself; a rule made before it, by hand, stays.
did uinput && undo uinput scripts/revert-uinput.sh
[ -e /etc/sudoers.d/carscreen-testing ] && undo sudoers scripts/revert-test-sudoers.sh
# The helper goes last, and only once nothing still needs it to retry.
if [ ${#FAILED[@]} -eq 0 ]; then undo root-helper scripts/revert-root-helper.sh; fi
if [ ${#FAILED[@]} -gt 0 ]; then
  echo "Not undone: ${FAILED[*]}. Run ./uninstall.sh again to retry." >&2
  exit 1
fi
rm -f "$DONE"
if ((PURGE)); then
  rm -rf "${STATE:?}"
  echo "Removed $STATE (logs, known cars)."
fi
echo "carscreen is removed. Packages it installed stay."
