#!/usr/bin/env bash
# Check this computer for carscreen: Omarchy, the packages a session uses, the services, a
# Bluetooth adapter and a 5 GHz Wi-Fi card for the car. Changes nothing. The package installs
# it as carscreen-check; install.sh runs it first.
#
#   check.sh              every check, with ok, missing and note
#   check.sh --problems   only what is missing, one line each (the bar widget shows them)
#
# Exits 0 when ready, 1 otherwise. Sourced by install.sh, it leaves the missing packages in
# PKGS and the count of other problems in PROBLEMS.
set -euo pipefail
_check_dir="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
_check_problems_only=0
[ "${1:-}" = --problems ] && _check_problems_only=1
PKGS=(); PROBLEMS=0
# Built and installed by the package: Rust is not needed.
_check_packaged=0; [ -x "$_check_dir/../bin/carscreen-daemon" ] && _check_packaged=1

ok() { ((_check_problems_only)) || printf '  ok       %s\n' "$*"; }
missing() { if ((_check_problems_only)); then printf '%s\n' "$*"; else printf '  missing  %s\n' "$*"; fi; }
note() { ((_check_problems_only)) || printf '  note     %s\n' "$*"; }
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
((_check_packaged)) || need_cmd cargo rust "Rust, to build carscreen"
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
need_gst videoconvert gst-plugins-base-libs "video conversion"
need_gst h264parse gst-plugins-bad-libs "H.264 parser"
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
  PHY=$(iw dev "$CARD" info 2>/dev/null | awk '/wiphy/ {print "phy" $2}' || true)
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
# Run on its own (not sourced): say whether it is ready.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  if ! ((_check_problems_only)); then
    echo
    if [ ${#PKGS[@]} -gt 0 ]; then echo "Missing packages: ${PKGS[*]}"; fi
    ((PROBLEMS == 0 && ${#PKGS[@]} == 0)) && echo "Ready." || echo "Not ready yet; see above."
  fi
  ((PROBLEMS == 0 && ${#PKGS[@]} == 0))
fi
