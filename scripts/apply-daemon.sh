#!/usr/bin/env bash
# From a checkout: build carscreen-daemon and install it as a systemd user service
# (carscreen.service) that starts with the graphical session, with the carscreen command linked
# into ~/.local/bin. It runs from the checkout, so rebuild and restart it after changes: re-run
# this script. The package ships its own unit (pkgbuild/carscreen.service); keep them in step.
source "$(dirname "$0")/lib.sh"
REPO="$CARSCREEN_DIR"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
(cd "$REPO/crates/carscreen-daemon" && CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build --release -q)
mkdir -p "$UNIT_DIR"
cat > "$UNIT_DIR/carscreen.service" <<UNIT
[Unit]
Description=carscreen: the car's screen as a second monitor
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Environment=CARSCREEN_BUILD=release
# The theme hook keeps the car screen's size across theme switches, while the daemon runs.
ExecStartPre=-$REPO/scripts/apply-theme-hook.sh
ExecStart=$REPO/crates/carscreen-daemon/target/release/carscreen-daemon --repo $REPO
ExecStopPost=-$REPO/scripts/revert-theme-hook.sh
Restart=on-failure
RestartSec=5
# SIGTERM to the daemon only; it undoes a running session (up to 90 s) before it exits.
KillMode=mixed
TimeoutStopSec=150

[Install]
WantedBy=graphical-session.target
UNIT
# The carscreen command, on the PATH.
BIN="$HOME/.local/bin"
mkdir -p "$BIN"
ln -sfn "$REPO/crates/carscreen-daemon/target/release/carscreen" "$BIN/carscreen"
systemctl --user daemon-reload
systemctl --user enable carscreen.service
systemctl --user restart carscreen.service
log "carscreen.service installed and started from $REPO"
