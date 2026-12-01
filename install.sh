#!/usr/bin/env bash
# Install carscreen from this checkout: check the computer, build, set the few system settings,
# and start the daemon and the bar widget. Safe to run again (after a `git pull`, for example).
#
#   ./install.sh           check, then install (asks before anything changes)
#   ./install.sh --check   only check the computer and say what is missing
#   ./install.sh -y        do not ask
#
# What it changes (each step is a scripts/apply-*.sh, undone by ./uninstall.sh):
#   root, once:  missing packages; the phone Bluetooth class in /etc/bluetooth/main.conf
#                (restarts bluetoothd: Bluetooth devices drop for a moment); access to
#                /dev/uinput for touch; a small root helper with a polkit rule, so sessions set
#                the Bluetooth class and the car's firewall rule without asking for a password
#   your user:   the daemon as a user service (carscreen.service), the bar widget, and a
#                theme hook that keeps the car screen's size when the theme changes
set -euo pipefail
cd "$(dirname "$0")"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
CHECK_ONLY=0; YES=0
for a in "$@"; do
  case "$a" in
    --check) CHECK_ONLY=1 ;;
    -y|--yes) YES=1 ;;
    -h|--help) sed -n 2,14p "$0"; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 1 ;;
  esac
done

bold=$(tput bold 2>/dev/null || true); plain=$(tput sgr0 2>/dev/null || true)
ok() { printf '  ok       %s\n' "$*"; }
missing() { printf '  missing  %s\n' "$*"; }
note() { printf '  note     %s\n' "$*"; }
ask() {
  ((YES)) && return 0
  [ -t 0 ] || { echo "not a terminal; run with -y to go ahead without asking" >&2; exit 1; }
  read -r -p "$1 [y/N] " a; [ "$a" = y ] || [ "$a" = Y ]
}

# ---------------------------------------------------------------------------------------------
echo "${bold}Checking this computer${plain}"
PKGS=(); PROBLEMS=0
need_cmd() { # command package what
  if command -v "$1" >/dev/null 2>&1; then ok "$3 ($1)"; else missing "$3 ($1, package $2)"; PKGS+=("$2"); fi
}
need_file() { # path package what
  if [ -e "$1" ]; then ok "$3"; else missing "$3 (package $2)"; PKGS+=("$2"); fi
}
need_gst() { # element package what
  if command -v gst-inspect-1.0 >/dev/null && gst-inspect-1.0 --exists "$1"; then ok "$3 (GStreamer $1)"
  else missing "$3 (GStreamer $1, package $2)"; PKGS+=("$2"); fi
}

if command -v omarchy >/dev/null && hyprctl version >/dev/null 2>&1; then ok "Omarchy and Hyprland"
else missing "Omarchy with Hyprland running: carscreen is an Omarchy add-on"; PROBLEMS=$((PROBLEMS + 1)); fi
need_cmd cargo rust "Rust, to build carscreen"
need_cmd bluetoothctl bluez-utils "Bluetooth tools"
need_cmd btmgmt bluez-utils "Bluetooth management tool"
need_file /usr/lib/bluetooth/obexd bluez-obex "phonebook server (obexd), some cars need it"
need_cmd avahi-publish avahi "mDNS (Avahi), how the car finds the computer"
need_cmd nmcli networkmanager "NetworkManager"
need_cmd ufw ufw "firewall (ufw)"
need_cmd pkexec polkit "polkit"
need_cmd jq jq "jq"
need_cmd pactl libpulse "PipeWire's pactl, for the car's sound"
need_cmd iw iw "iw, to check the Wi-Fi card"
need_cmd gst-inspect-1.0 gstreamer "GStreamer"
if /usr/bin/python3 -c 'import gi; gi.require_version("Gst", "1.0"); from gi.repository import Gst' 2>/dev/null
then ok "Python with the GStreamer bindings (screen capture)"
else missing "Python's GStreamer bindings (package python-gobject)"; PKGS+=(python-gobject); fi
need_gst pipewiresrc gst-plugin-pipewire "screen capture"
need_gst videoconvert gst-plugins-base "video conversion"
need_gst h264parse gst-plugins-bad "H.264 parser"
need_gst vah264enc gst-plugin-va "GPU H.264 encoder"

for s in bluetooth avahi-daemon NetworkManager; do
  if systemctl is-active -q "$s"; then ok "$s is running"
  else missing "$s is not running (sudo systemctl enable --now $s)"; PROBLEMS=$((PROBLEMS + 1)); fi
done
if grep -q Controller <<<"$(bluetoothctl list 2>/dev/null || true)"; then ok "a Bluetooth adapter"
else missing "a Bluetooth adapter"; PROBLEMS=$((PROBLEMS + 1)); fi

# The car card: the first built-in (PCI) Wi-Fi card, as car-test.sh picks it.
CARD=${CAR_WIFI:-}
if [ -z "$CARD" ]; then
  for d in /sys/class/net/*; do
    [ -d "$d/wireless" ] || continue
    [ "$(basename "$(readlink -f "$d/device/subsystem")")" = pci ] && { CARD=$(basename "$d"); break; }
  done
fi
if [ -z "$CARD" ]; then
  missing "a built-in Wi-Fi card for the car (set CAR_WIFI=<interface> for another)"; PROBLEMS=$((PROBLEMS + 1))
else
  DRIVER=$(basename "$(readlink -f "/sys/class/net/$CARD/device/driver")")
  PHY=$(iw dev "$CARD" info 2>/dev/null | awk '/wiphy/ {print "phy" $2}')
  # Read whole first: with pipefail, grep -q ending early would fail the pipe (SIGPIPE).
  BANDS=$( [ -n "$PHY" ] && iw phy "$PHY" info 2>/dev/null || true)
  if grep -qE '\* 5[0-9]{3}(\.0)? MHz' <<<"$BANDS"; then
    ok "Wi-Fi card for the car: $CARD ($DRIVER), 5 GHz"
  else
    missing "5 GHz on $CARD ($DRIVER): cars' Wi-Fi is 5 GHz"; PROBLEMS=$((PROBLEMS + 1))
  fi
  [ "$DRIVER" = mt7925e ] || note "only a MediaTek MT7925 (mt7925e) has been tried in a car so far; $DRIVER may work"
fi
note "internet during a session needs a second link (Ethernet, the phone over USB, a second Wi-Fi card)"

if [ ${#PKGS[@]} -gt 0 ]; then
  mapfile -t PKGS < <(printf '%s\n' "${PKGS[@]}" | sort -u)
fi
if ((CHECK_ONLY)); then
  echo
  if [ ${#PKGS[@]} -gt 0 ]; then echo "Missing packages: ${PKGS[*]}"; fi
  ((PROBLEMS == 0 && ${#PKGS[@]} == 0)) && echo "Ready to install." || echo "Not ready yet; see above."
  exit 0
fi
if ((PROBLEMS)); then
  echo; echo "Fix the problems above first; packages are offered next." >&2; exit 1
fi

# ---------------------------------------------------------------------------------------------
echo; echo "${bold}Installing${plain}"
cat <<EOF
This will:
  - install the missing packages: ${PKGS[*]:-(none)}
  - set the phone Bluetooth class (restarts bluetoothd; Bluetooth devices drop for a moment)
  - let you use /dev/uinput (touch on the car screen)
  - install a root helper with a polkit rule (sessions need no password)
  - build carscreen and start its daemon as a user service, and put the widget on the bar
Your sudo password is asked once.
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
if grep -q '^Class = 0x7a020c' /etc/bluetooth/main.conf; then
  echo "Bluetooth class already set"
else
  scripts/apply-bluetooth.sh -y; step bluetooth
fi
if [ -e /etc/udev/rules.d/70-carscreen-uinput.rules ]; then
  echo "uinput access already set"
else
  scripts/apply-uinput.sh; step uinput
fi
scripts/apply-theme-hook.sh; step theme-hook
scripts/apply-daemon.sh; step daemon
scripts/apply-plugin.sh; step plugin

echo
echo "${bold}Installed.${plain} The car icon is on the bar; click it for your cars."
echo "First time with a car: delete any old pairing with this computer in the car, then"
echo "'Pair a car' in the widget and accept the code the car shows. See TESTING.md."
echo "Undo everything with ./uninstall.sh."
