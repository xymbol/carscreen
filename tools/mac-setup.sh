#!/bin/bash
# Sets up a Mac to record an iPhone doing CarPlay: its network traffic through rvictl (Xcode),
# its Bluetooth through PacketLogger (Additional Tools for Xcode) and its logs. Safe to run
# again; it ends with what is still left to do by hand. macOS ships bash 3.2, keep it that way.
set -euo pipefail

if [[ $(uname -s) != Darwin ]]; then
  echo "Run this on the Mac." >&2
  exit 1
fi

todo=()
macos=$(sw_vers -productVersion)
echo "macOS $macos on $(uname -m), $(sysctl -n hw.model)"
# Xcode 26, needed for an iPhone on iOS 26, requires macOS 15.6 or later.
if [[ ${macos%%.*} -lt 15 ]]; then
  todo+=("Update macOS to 15.6 or later: Xcode 26 needs it for an iPhone on iOS 26.")
fi

for brew in /opt/homebrew/bin/brew /usr/local/bin/brew; do
  [[ -x $brew ]] && eval "$("$brew" shellenv)" && break
done
if ! command -v brew >/dev/null; then
  /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
  for brew in /opt/homebrew/bin/brew /usr/local/bin/brew; do
    [[ -x $brew ]] && eval "$("$brew" shellenv)" && break
  done
  todo+=("Add Homebrew to your shell: the installer printed the line for ~/.zprofile.")
fi

brew install git gh uv
# Includes ChmodBPF, so Wireshark and tcpdump can capture without sudo.
brew install --cask wireshark-app

xcode=/Applications/Xcode.app
if [[ -d $xcode ]]; then
  if [[ $(xcode-select -p 2>/dev/null) != "$xcode/Contents/Developer" ]]; then
    sudo xcode-select --switch "$xcode"
  fi
  sudo xcodebuild -license accept
  # Installs the MobileDevice packages, which bring rvictl.
  sudo xcodebuild -runFirstLaunch
  xcodebuild -version | sed -n 1p
else
  todo+=("Install Xcode from the App Store, then run this script again.")
fi

if [[ -x /Library/Apple/usr/bin/rvictl ]]; then
  echo "rvictl: /Library/Apple/usr/bin/rvictl"
elif [[ -d $xcode ]]; then
  todo+=("rvictl is missing after Xcode's first launch: open Xcode once and accept the extra components.")
fi

if [[ -d /Applications/PacketLogger.app ]]; then
  echo "PacketLogger: /Applications/PacketLogger.app"
else
  todo+=("Download \"Additional Tools for Xcode\" (same version as Xcode) from developer.apple.com/download/all, and drag Hardware/PacketLogger.app to /Applications.")
fi

todo+=("On the iPhone: install the \"Bluetooth for iOS\" logging profile from developer.apple.com/bug-reporting/profiles-and-logs, then restart the iPhone. It expires after a few days.")
todo+=("Connect the iPhone to the Mac by cable and tap Trust.")
todo+=("Clone the repo for the captures folder: git clone git@github.com:xymbol/carscreen.git")

echo
echo "Left to do by hand:"
for item in "${todo[@]}"; do
  echo "- $item"
done
