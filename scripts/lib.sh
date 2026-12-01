# Shared helpers for apply-*.sh and revert-*.sh. Backups and markers live outside the repo.
set -euo pipefail
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
mkdir -p "$STATE_DIR/backups"

# Root steps: passwordless sudo when a rule allows exactly this command (see
# apply-test-sudoers.sh), otherwise run0 with its polkit prompt.
as_root() {
  if [ "$(id -u)" -eq 0 ]; then "$@"
  elif sudo -n -l "$@" >/dev/null 2>&1; then sudo -n "$@"
  else run0 "$@"; fi
}
# The car session's own root steps go through the helper install.sh puts in place (pkexec, no
# password for the user at the computer); without it, through as_root as before.
HELPER=/usr/local/libexec/carscreen-helper
bt_class() {
  if [ -x "$HELPER" ]; then pkexec "$HELPER" bt-class
  else as_root btmgmt class 2 12 >/dev/null; fi
}
firewall_allow() { # iface subnet
  if [ -x "$HELPER" ]; then pkexec "$HELPER" firewall-allow "$1" "$2"
  else
    as_root ufw allow in on "$1" from "$2" comment carscreen >/dev/null
    as_root ufw allow in on "$1" from fe80::/10 comment carscreen >/dev/null
  fi
}
firewall_clear() { # iface subnet
  if [ -x "$HELPER" ]; then pkexec "$HELPER" firewall-clear "$1" "$2"
  else
    as_root ufw delete allow in on "$1" from "$2" >/dev/null || true
    as_root ufw delete allow in on "$1" from fe80::/10 >/dev/null || true
  fi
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
