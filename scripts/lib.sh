# Shared helpers for apply-*.sh and revert-*.sh. Backups and markers live outside the repo.
set -euo pipefail
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
mkdir -p "$STATE_DIR/backups"

# Root steps outside the helper (development scripts, and from a checkout the helper's own
# install and uinput access): passwordless sudo when a rule allows exactly this command,
# otherwise run0 with its polkit prompt.
as_root() {
  if [ "$(id -u)" -eq 0 ]; then "$@"
  elif sudo -n -l "$@" >/dev/null 2>&1; then sudo -n "$@"
  else run0 "$@"; fi
}
# Installed from the package: this tree is /usr/lib/carscreen, built and owned by root, with
# the binaries in bin/. From a checkout, install.sh builds in crates/ instead.
CARSCREEN_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PACKAGED=0; [ -x "$CARSCREEN_DIR/bin/carscreen-daemon" ] && PACKAGED=1
# The car session's own root steps go through the root helper (pkexec, no password for the
# user at the computer): the package's, or the one install.sh puts in place from a checkout.
# Without either, through as_root as before.
PACKAGE_HELPER=/usr/lib/carscreen/carscreen-helper
LOCAL_HELPER=/usr/local/libexec/carscreen-helper
HELPER=$PACKAGE_HELPER; [ -x "$HELPER" ] || HELPER=$LOCAL_HELPER
bt_class() {
  if [ -x "$HELPER" ]; then pkexec "$HELPER" bt-class
  else as_root btmgmt class 2 12 >/dev/null; fi
}
# The car's firewall rules go only through the helper, which adds and removes carscreen's own
# tagged rules and leaves any rule of the admin's alone.
firewall_allow() { # iface subnet
  [ -x "$HELPER" ] || { echo "no root helper: run scripts/apply-root-helper.sh first" >&2; return 1; }
  pkexec "$HELPER" firewall-allow "$1" "$2"
}
firewall_clear() { # iface subnet
  [ -x "$HELPER" ] || { echo "no root helper: run scripts/apply-root-helper.sh first" >&2; return 1; }
  pkexec "$HELPER" firewall-clear "$1" "$2"
}
# The car card: CAR_WIFI, otherwise the first built-in (PCI) Wi-Fi card; empty when there is none.
car_wifi() {
  if [ -n "${CAR_WIFI:-}" ]; then echo "$CAR_WIFI"; return; fi
  local d
  for d in /sys/class/net/*; do
    [ -d "$d/wireless" ] || continue
    if [ "$(basename "$(readlink -f "$d/device/subsystem")")" = pci ]; then basename "$d"; return; fi
  done
}
log() { printf '%s %s\n' "$(date -Is)" "$*" | tee -a "$STATE_DIR/changes.log"; }
