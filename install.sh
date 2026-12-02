#!/usr/bin/env bash
# Install carscreen from this checkout, for development: check the computer, build, set the few
# system settings, and start the daemon and the bar widget. Safe to run again (after a `git
# pull`, for example). Everyone else installs the carscreen package (README.md, "Try it").
#
#   ./install.sh           check, then install (asks before anything changes)
#   ./install.sh --check   only check the computer and say what is missing (scripts/check.sh)
#   ./install.sh -y        do not ask
#
# What it changes (each step is a scripts/apply-*.sh, undone by ./uninstall.sh):
#   root, once:  missing packages; access to /dev/uinput for touch; a small root helper with a
#                polkit rule, so sessions set the Bluetooth class and the car's firewall rule
#                without asking for a password
#   your user:   the daemon as a user service (carscreen.service, which keeps a theme hook in
#                place while it runs) and the bar widget
# The phone Bluetooth class goes into /etc/bluetooth/main.conf on the first car session.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
if pacman -Qq carscreen >/dev/null 2>&1; then
  echo "carscreen is installed as a package; remove it before installing from a checkout." >&2
  exit 1
fi
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
CHECK_ONLY=0; YES=0
for a in "$@"; do
  case "$a" in
    --check) CHECK_ONLY=1 ;;
    -y|--yes) YES=1 ;;
    -h|--help) sed -n 2,16p "$0"; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 1 ;;
  esac
done

bold=$(tput bold 2>/dev/null || true); plain=$(tput sgr0 2>/dev/null || true)
ask() {
  ((YES)) && return 0
  [ -t 0 ] || { echo "not a terminal; run with -y to go ahead without asking" >&2; exit 1; }
  read -r -p "$1 [y/N] " a; [ "$a" = y ] || [ "$a" = Y ]
}

echo "${bold}Checking this computer${plain}"
# Sourced, so it leaves PKGS and PROBLEMS here.
source scripts/check.sh
if ((CHECK_ONLY)); then
  echo
  if [ ${#PKGS[@]} -gt 0 ]; then echo "Missing packages: ${PKGS[*]}"; fi
  ((PROBLEMS == 0 && ${#PKGS[@]} == 0)) && echo "Ready to install." || echo "Not ready yet; see above."
  exit 0
fi
if ((PROBLEMS)); then
  echo; echo "Fix the problems above first; packages are offered next." >&2; exit 1
fi

echo; echo "${bold}Installing${plain}"
cat <<EOF
This will:
  - install the missing packages: ${PKGS[*]:-(none)}
  - let you use /dev/uinput (touch on the car screen)
  - install a root helper with a polkit rule (sessions need no password)
  - build carscreen and start its daemon as a user service, and put the widget on the bar
Your sudo password is asked once. The first car session restarts Bluetooth once (devices
drop for a moment) to present this computer as a phone.
EOF
ask "Go ahead?" || { echo "Nothing changed."; exit 1; }
sudo -v
mkdir -p "$STATE"
DONE="$STATE/installed"
touch "$DONE"
step() { grep -qx "$1" "$DONE" || echo "$1" >> "$DONE"; }

if [ ${#PKGS[@]} -gt 0 ]; then
  sudo pacman -S --needed --noconfirm "${PKGS[@]}"
fi

echo "Building (the first build takes a few minutes)"
for c in carplay-bluetooth carplay-sender carscreen-daemon; do
  (cd "crates/$c" && CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build --release -q) \
    || { echo "build failed in crates/$c" >&2; exit 1; }
done

scripts/apply-root-helper.sh; step root-helper
if [ -e /etc/udev/rules.d/70-carscreen-uinput.rules ]; then
  echo "uinput access already set"
else
  scripts/apply-uinput.sh; step uinput
fi
scripts/apply-daemon.sh; step daemon
scripts/apply-plugin.sh; step plugin

echo
echo "${bold}Installed.${plain} The car icon is on the bar; click it for your cars."
echo "First time with a car: delete any old pairing with this computer in the car, then"
echo "'Pair a car' in the widget and accept the code the car shows. See TESTING.md."
echo "Undo everything with ./uninstall.sh."
