#!/usr/bin/env bash
# First car test: Bluetooth identity and iAP2, switch to the car's Wi-Fi, stream CARPLAY-1.
#
#   tools/car-test.sh scan                 list nearby Bluetooth devices (read-only, 20 s)
#   tools/car-test.sh start <CAR-ADDR> [s] run the test for s seconds (default 300), then undo it
#                                          (several cars: A,B; only a new car: new)
#   tools/car-test.sh stop                 end a running test early (it undoes everything)
#   tools/car-test.sh logs                 print the newest log folder
#   tools/car-test.sh finish               undo the kept Bluetooth class (and any firewall rule)
#   tools/car-test.sh uplink [card]        before the runs: a second card takes over the internet
#   tools/car-test.sh uplink off           after the runs: give the internet back to the car card
#
# The Bluetooth class is applied once and kept between runs; `finish` removes it. The car's
# firewall rule lasts only while the card is on the car's network: each run adds it when it
# joins and removes it as it ends. TRACE=1 also records an HCI trace (root).
#
# start: applies the iPhone Bluetooth class (restarts bluetoothd), runs carplay-bluetooth until
# the car hands over its Wi-Fi, switches the car card to the car, creates CARPLAY-1 at the car's
# size, and runs carplay-sender. Everything is undone on exit, timeout or Ctrl-C.
#
# Two roles, never swapped during a run: the car card (CAR_WIFI, default the built-in Wi-Fi)
# talks only to the car; the internet stays on whatever else is up (Ethernet, iPhone over USB,
# a second Wi-Fi card set up with `uplink`). start never moves the internet: a handover mid-run
# cuts off a coding agent driving the test.
TAKE_SCREEN=${TAKE_SCREEN-1}
# AUDIO=1: media audio through tools/car-audio.sh (a CarPlay sink, default output while running).
# TUNNEL=1: the iAP2 tunnel and disableBluetooth. FRAME_TS=1: config flags 0x0116 (0: 0x0114).
# ORDER=identification-first|auth-first: force the iAP2 order (default: remembered per car).
# PHONEBOOK=1: an empty phonebook (PBAP) through obexd; MESSAGES=1 adds an empty message
# store (MAP). The Toyota hangs on "Loading content..." without the phonebook.
# PAIR_NEW=1: a car not given may pair too, once accepted: carplay-bluetooth prints `pairing`
# in bluetooth.out and reads `accept <addr>` or `reject <addr>` from the FIFO bluetooth.in
# (libs/bluetooth "Several cars and new pairings").
# STAY_AWAKE=1: Omarchy's Stay Awake for the run, so the screensaver and the lock never cover
# the car screen.
# A stop (SIGINT) can come at once, while bash waits on its first commands: without a trap,
# bash drops a SIGINT that its child does not die of.
trap 'exit 1' INT TERM
AUDIO=${AUDIO-1}
STAY_AWAKE=${STAY_AWAKE-1}
PHONEBOOK=${PHONEBOOK-1}
MESSAGES=${MESSAGES-1}
TUNNEL=${TUNNEL-1}
FRAME_TS=${FRAME_TS-1}
set -euo pipefail
cd "$(dirname "$0")/.."
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
LOGS="$STATE/car-test/$(date +%Y%m%d-%H%M%S)"
wifi_cards() { nmcli -t -f DEVICE,TYPE device 2>/dev/null | awk -F: '$2 == "wifi" { print $1 }'; }
# CAR_WIFI: the card that talks to the car. Default: the first built-in (PCI) Wi-Fi card.
source scripts/lib.sh
IFACE=$(car_wifi)
case "${1:-}" in start|uplink)
  [ -n "$IFACE" ] || { echo "No built-in Wi-Fi card for the car: set CAR_WIFI=<interface>." >&2; exit 1; }
esac
if [ -n "${UPLINK:-}" ]; then
  echo "UPLINK= is gone: run 'tools/car-test.sh uplink' once before the runs instead." >&2; exit 1
fi
STATUS="$STATE/status.json"
# Status for the Carscreen bar widget (carscreen-plugin): state off|found|connecting|streaming|error.
status() {
  mkdir -p "$STATE"
  /usr/bin/python3 -c 'import json,sys; print(json.dumps({"state": sys.argv[1], "detail": sys.argv[2]}))' \
    "$1" "${2:-}" > "$STATUS.tmp" && mv "$STATUS.tmp" "$STATUS"
}

PIDFILE="$STATE/car-test.pid"
case "${1:-}" in
stop)
  if [ -s "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
    PID=$(cat "$PIDFILE"); kill -INT "$PID"; echo "stopping"
    # Wait for the cleanup, so a start right after does not race it.
    for _ in $(seq 30); do kill -0 "$PID" 2>/dev/null || break; sleep 1; done
    kill -0 "$PID" 2>/dev/null && echo "still cleaning up (pid $PID)" || echo "stopped"
  else
    echo "not running"
  fi
  exit 0 ;;
logs)
  ls -d "$STATE"/car-test/*/ 2>/dev/null | tail -1
  exit 0 ;;
finish)
  scripts/revert-car-firewall.sh
  scripts/revert-bluetooth.sh -y
  exit 0 ;;
scan)
  echo "Put the car's Bluetooth in 'add a phone' mode. Scanning 20 s..."
  bluetoothctl --timeout 20 scan on >/dev/null 2>&1 || true
  bluetoothctl devices | sed 's/^Device //'
  exit 0 ;;
uplink)
  # Set up once, parked, before the runs; nothing moves during them.
  if [ "${2:-}" = off ]; then
    scripts/revert-uplink-wifi.sh
    # Back to the network the car card left, by name: a bare reconnect picks the last one
    # used, which is the car's (2026-11-25).
    PREV_NET=$(cat "$STATE/uplink.previous" 2>/dev/null || true)
    nmcli connection down carscreen-car >/dev/null 2>&1 || true
    if [ -n "$PREV_NET" ]; then
      nmcli --wait 30 connection up "$PREV_NET" ifname "$IFACE" >/dev/null 2>&1 || true
      rm -f "$STATE/uplink.previous"
    else
      nmcli device connect "$IFACE" >/dev/null 2>&1 || true
    fi
    nmcli -t -f DEVICE,STATE,CONNECTION device | grep -E "^($IFACE):" || true
    exit 0
  fi
  CARD=${2:-$(wifi_cards | grep -vx "$IFACE" | head -1 || true)}
  [ -n "$CARD" ] || { echo "no second Wi-Fi card; plug one in or use Ethernet" >&2; exit 1; }
  mkdir -p "$STATE"
  nmcli -g GENERAL.CONNECTION device show "$IFACE" 2>/dev/null | grep -v -x -e '--' -e carscreen-car \
    > "$STATE/uplink.previous" || true
  scripts/apply-uplink-wifi.sh "$CARD" "$IFACE"
  # Move the traffic off the car card now, so the runs never cut a live connection.
  nmcli device disconnect "$IFACE" >/dev/null
  echo "internet on $CARD; $IFACE is free for the car. Undo with: tools/car-test.sh uplink off"
  exit 0 ;;
start) ;;
*) sed -n 2,13p "$0"; exit 1 ;;
esac

CAR="${2:?car Bluetooth address (from: tools/car-test.sh scan), A,B for several, new for a new car}"
CAR_ARGS=()
if [ "$CAR" = new ]; then
  PAIR_NEW=1
else
  IFS=, read -ra CARS <<<"$CAR"
  for c in "${CARS[@]}"; do CAR_ARGS+=(--car "$c"); done
fi
if [ -s "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
  echo "a car test is already running (pid $(cat "$PIDFILE"))" >&2; exit 1
fi
mkdir -p "$STATE"; echo $$ > "$PIDFILE"
printf '%s\n' "$CAR" > "$STATE/car-address"
SECS="${3:-600}"
mkdir -p "$LOGS"

# Until the full cleanup is armed below, an early exit still drops the pid file.
trap 'rm -f "$PIDFILE"' EXIT
trap 'exit 1' INT TERM
UPLINK=$(ip route show default | grep -v " dev $IFACE " | head -1 || true)
if [ -z "$UPLINK" ] && [ "${NO_UPLINK:-0}" != 1 ]; then
  echo "No internet besides $IFACE, the car card. Use Ethernet, the iPhone over USB with" >&2
  echo "Personal Hotspot, or a second Wi-Fi card ('tools/car-test.sh uplink'), so the laptop" >&2
  echo "stays online while $IFACE is on the car. (NO_UPLINK=1 runs offline.)" >&2
  status error "no internet besides the car card: Ethernet, iPhone USB, or car-test.sh uplink"
  exit 1
fi
echo "Car card: $IFACE. Internet: ${UPLINK:-none}"
# NetworkManager may have put the car card back on a network between runs; its connections drop.
CUR=$(nmcli -g GENERAL.CONNECTION device show "$IFACE" 2>/dev/null || true)
if [ -n "$CUR" ] && [ "$CUR" != "--" ] && [ "$CUR" != carscreen-car ]; then
  echo "   note: $IFACE is on '$CUR'; connections through it drop when it joins the car"
fi

if ((PACKAGED)); then
  BT_BIN=bin/carplay-bluetooth; SENDER_BIN=bin/carplay-sender; CTRL_BIN=bin/carplay-ctrl
else
  # CARSCREEN_BUILD=release (the daemon install.sh sets up uses it): release binaries.
  BUILD=${CARSCREEN_BUILD:-debug}
  CARGO_FLAGS=-q; [ "$BUILD" = release ] && CARGO_FLAGS="-q --release"
  for c in crates/carplay-bluetooth crates/carplay-sender; do
    (cd "$c" && CARGO_NET_GIT_FETCH_WITH_CLI=true bash -ic "cargo build $CARGO_FLAGS" >/dev/null 2>&1) \
      || { echo "build failed in $c" >&2; exit 1; }
  done
  BT_BIN=crates/carplay-bluetooth/target/$BUILD/carplay-bluetooth
  SENDER_BIN=crates/carplay-sender/target/$BUILD/carplay-sender
  CTRL_BIN=crates/carplay-sender/target/$BUILD/carplay-ctrl
fi

# Run facts for tools/car-report.py: car, commit and settings.
/usr/bin/python3 tools/bench/run-info.py "$LOGS/run.json" "$CAR" \
  "AUDIO=$AUDIO PHONEBOOK=$PHONEBOOK MESSAGES=$MESSAGES TUNNEL=$TUNNEL FRAME_TS=$FRAME_TS TAKE_SCREEN=${TAKE_SCREEN:-0} CTRL=${CTRL:-1}$(env | grep -E '^(CARPLAY_[A-Z0-9_]*|TOUCH|PCAP|TRACE|CAR_IPV4|CAR_WIFI|ORDER|WIFI_FIRST|INVITE_WAIT|SCALE|DEVICE_ID)=' | sort | sed 's/^/ /' | tr -d '\n')" || true

BT_PID=""; TX_PID=""; WIFI=""; HB_PID=""; FW=""; CTRL_PID=""; MET_PID=""; OBEX_PID=""; AWAKE=""
# Omarchy's idle service skips the screensaver and the lock while this file exists, and picks
# up changes at once. Like omarchy-update-stay-awake, the run writes its own token and only
# removes the file if the token is still there, so a Stay Awake set by hand stays.
AWAKE_FILE="$HOME/.local/state/omarchy/indicators/stay-awake"
cleanup() {
  set +e
  # A repeated stop must not start a second cleanup halfway through this one.
  trap '' INT TERM
  [ -n "$HB_PID" ] && kill "$HB_PID" 2>/dev/null
  [ -n "$MET_PID" ] && kill "$MET_PID" 2>/dev/null
  [ -n "$TX_PID" ] && kill "$TX_PID" 2>/dev/null
  [ -n "$CTRL_PID" ] && kill "$CTRL_PID" 2>/dev/null
  [ -n "$FW" ] && scripts/revert-car-firewall.sh >>"$LOGS/steps.log" 2>&1
  [ -n "$WIFI" ] && scripts/revert-car-wifi.sh "$IFACE" >>"$LOGS/steps.log" 2>&1
  [ -n "$BT_PID" ] && kill -INT "$BT_PID" 2>/dev/null && sleep 2
  [ -n "$OBEX_PID" ] && kill "$OBEX_PID" 2>/dev/null
  scripts/revert-headless.sh >/dev/null 2>&1
  [ -n "$AWAKE" ] && [ "$(cat "$AWAKE_FILE" 2>/dev/null)" = "$AWAKE" ] && rm -f "$AWAKE_FILE"
  rm -f "$PIDFILE"
  status off "last run: $LOGS"
  echo "Undone. Logs: $LOGS"
}
trap cleanup EXIT INT TERM

if [ "$STAY_AWAKE" = 1 ] && [ ! -e "$AWAKE_FILE" ]; then
  mkdir -p "$(dirname "$AWAKE_FILE")"
  AWAKE="carscreen:$$"
  printf '%s\n' "$AWAKE" > "$AWAKE_FILE"
  echo "   Stay Awake on for the run" | tee -a "$LOGS/steps.log"
fi

# Keep the status file fresh while running; the widget treats a stale file as off.
( while sleep 10; do touch "$STATUS" 2>/dev/null; done ) &
HB_PID=$!
# Wi-Fi link, CPU and GPU once a second (read-only).
/usr/bin/python3 tools/car-metrics.py --iface "$IFACE" --out "$LOGS/metrics.jsonl" >/dev/null 2>&1 &
MET_PID=$!
status connecting "setting up Bluetooth"
# TRACE and PCAP run btmon and tcpdump as root: development switches, from a checkout only.
# Paths and names reach the root shell as arguments, never inside its script.
if ((PACKAGED)) && { [ "${TRACE:-0}" = 1 ] || [ "${PCAP:-0}" = 1 ]; }; then
  echo "TRACE and PCAP are for development, from a checkout of carscreen" >&2
  status error "TRACE and PCAP need a checkout"
  exit 1
fi
if [ "${TRACE:-0}" = 1 ]; then
  echo "0/4 Bluetooth trace (btmon, root) to $LOGS/hci.btsnoop"
  # Detached inside run0, so the polkit prompt is answered in the foreground and the trace
  # keeps running in the background; it ends itself after the test.
  run0 sh -c 'nohup timeout "$1" btmon -w "$2" >/dev/null 2>&1 &' sh \
    "$((SECS + 60))" "$LOGS/hci.btsnoop"
  sleep 1
fi
if [ "${PCAP:-0}" = 1 ]; then
  echo "0/4 Network capture (tcpdump, root) to $LOGS/wifi.pcap"
  # Whole mDNS, DHCP, ARP and ICMP packets plus every TCP open, close and reset, so the
  # streams stay out. It starts now, on the home Wi-Fi, because a polkit prompt later would
  # eat the car's timeout. Detached like btmon; it ends when this script's process is gone.
  # tcpdump drops to the user (-Z) before it opens the capture file.
  PCAP_FILTER='port 5353 or port 67 or port 68 or arp or icmp or icmp6
    or (ip and tcp[13] & 7 != 0) or (ip6 and ip6[6] == 6 and ip6[53] & 7 != 0)'
  run0 sh -c 'nohup sh -c '\''
    tcpdump -i "$1" -n -U -s 0 -Z "$3" -w "$2" "$4" &
    T=$!
    while kill -0 "$5" 2>/dev/null && kill -0 $T 2>/dev/null; do sleep 1; done
    kill $T 2>/dev/null'\'' sh "$@" >/dev/null 2>&1 &' sh \
    "$IFACE" "$LOGS/wifi.pcap" "$(id -un)" "$PCAP_FILTER" "$$"
  sleep 1
fi
if grep -q '^Class = 0x7a020c' /etc/bluetooth/main.conf && bluetoothctl show | grep -q 'Class: 0x....020c'; then
  echo "1/4 Bluetooth class already set (kept from an earlier run)"
elif grep -q '^Class = 0x7a020c' /etc/bluetooth/main.conf; then
  echo "1/4 Bluetooth class (bluetoothd started since: the phone class again, no restart)"
  scripts/apply-bluetooth.sh --class-only >>"$LOGS/steps.log" 2>&1
else
  echo "1/4 Bluetooth class (restarts bluetoothd; kept until: tools/car-test.sh finish)"
  scripts/apply-bluetooth.sh -y >>"$LOGS/steps.log" 2>&1
fi

# Empty phonebook and message store. Started before car mode so its records are there when
# the car pairs. obexd's dummy backends read $HOME/phonebook and $MAP_ROOT.
if [ "$PHONEBOOK" = 1 ]; then
  if pgrep -x obexd >/dev/null; then
    echo "   obexd is already running; not starting the empty phonebook" | tee -a "$LOGS/steps.log"
  else
    OBEX="$STATE/obex"
    for d in telecom SIM1/telecom; do
      for f in pb ich och mch cch; do mkdir -p "$OBEX/phonebook/$d/$f"; done
    done
    for f in inbox outbox sent deleted draft; do mkdir -p "$OBEX/messages/telecom/msg/$f"; done
    PLUGINS=pbap,bluetooth
    [ "$MESSAGES" = 1 ] && PLUGINS=pbap,mas,bluetooth
    HOME="$OBEX" MAP_ROOT="$OBEX/messages" /usr/lib/bluetooth/obexd -n -d -p "$PLUGINS" \
      >"$LOGS/obexd.log" 2>&1 &
    OBEX_PID=$!
    echo "   empty phonebook served (obexd: $PLUGINS)" | tee -a "$LOGS/steps.log"
  fi
fi

# Joins the car's network (firewall rule, IPv6 ready) and starts the control advert.
car_net_ready() {
  SCOPE=$(cat "/sys/class/net/$IFACE/ifindex")
  for _ in $(seq 20); do ip -4 -br addr show "$IFACE" | grep -q ' [0-9]' && break; sleep 1; done
  CARNET=$(/usr/bin/python3 -c 'import ipaddress,sys; print(ipaddress.ip_interface(sys.argv[1]).network)' \
    "$(ip -4 -br addr show "$IFACE" | awk '{print $3}')" 2>/dev/null || true)
  if [ -n "$CARNET" ]; then
    # A rule kept by an older run, possibly for another network, goes first.
    scripts/revert-car-firewall.sh >>"$LOGS/steps.log" 2>&1 || true
    FW=1
    scripts/apply-car-firewall.sh "$CARNET" "$IFACE" >>"$LOGS/steps.log" 2>&1
    echo "   firewall: allow in on $IFACE from $CARNET (until the run ends)"
  fi
  # Our IPv6 link-local address stays "tentative" for a moment after joining (duplicate address
  # detection); connecting from it fails until then (2026-11-22, EADDRNOTAVAIL).
  for _ in $(seq 30); do
    ip -6 addr show dev "$IFACE" scope link 2>/dev/null | grep -q 'inet6' &&
      ! ip -6 addr show dev "$IFACE" scope link 2>/dev/null | grep -q tentative && break
    sleep 0.5
  done
  # CarPlay control (feature bit 37): advertise _carplay-ctrl._tcp with our Bluetooth address;
  # the head unit's invite comes there. CTRL=0 skips it.
  if [ "${CTRL:-1}" = 1 ] && [ -z "$CTRL_PID" ]; then
    BT_ADDR=$(bluetoothctl show 2>/dev/null | awk '/^Controller/ && !a {print $2; a=1}' || true)
    rm -f "$LOGS/invite"
    "$CTRL_BIN" --id "$BT_ADDR" --invite-file "$LOGS/invite" \
      --seconds "$SECS" >"$LOGS/ctrl.log" 2>&1 &
    CTRL_PID=$!
  fi
}

# WIFI_FIRST=1: join the car's Wi-Fi with the saved profile and advertise before Bluetooth, as
# an iPhone that knows the car does on a reconnect (the Toyota sends no invite when we join
# after its 5703).
EARLY_SSID=""
if [ "${WIFI_FIRST:-0}" = 1 ]; then
  EARLY_SSID=$(nmcli -g 802-11-wireless.ssid connection show carscreen-car 2>/dev/null || true)
  [ -n "$EARLY_SSID" ] || { echo "WIFI_FIRST=1 needs a saved carscreen-car profile (one earlier run)" >&2; exit 1; }
  echo "1b/4 Joining $EARLY_SSID before Bluetooth"
  WIFI=1
  if nmcli --wait 30 connection up carscreen-car ifname "$IFACE" >>"$LOGS/steps.log" 2>&1; then
    car_net_ready
    echo "   on $EARLY_SSID and advertising; connect 'laptop' from the car now"
  else
    echo "   could not join $EARLY_SSID (car Wi-Fi off?); continuing the usual way"; EARLY_SSID=""
  fi
fi

echo "2/4 Car mode on. Pair from the car: Bluetooth, add a phone, choose '$(hostname)'."
mkfifo -m 600 "$LOGS/bluetooth.in"
CARPLAY_IAP2_PLAIN_CERT_REQUEST=1 "$BT_BIN" run "${CAR_ARGS[@]}" --pair \
  --control "$LOGS/bluetooth.in" ${ORDER:+--order "$ORDER"} $([ "${PAIR_NEW:-0}" = 1 ] && echo --accept-new) \
  >"$LOGS/bluetooth.out" 2>"$LOGS/bluetooth.log" &
BT_PID=$!
status found "waiting for the car to pair with $(hostname)"
DEADLINE=$((SECONDS + SECS))
until grep -q '^wifi ssid=' "$LOGS/bluetooth.out" 2>/dev/null; do
  kill -0 "$BT_PID" 2>/dev/null || { status error "Bluetooth side exited"; echo "carplay-bluetooth exited; see $LOGS/bluetooth.log" >&2; exit 1; }
  [ "$SECONDS" -lt "$DEADLINE" ] || { status error "no Wi-Fi details from the car"; echo "no Wi-Fi details before the time limit" >&2; exit 1; }
  sleep 1
done
LINE=$(grep -m1 '^wifi ssid=' "$LOGS/bluetooth.out")
eval "$(/usr/bin/python3 - "$LINE" <<'EOF'
import json, re, shlex, sys
line = sys.argv[1]
def q(name):
    m = re.search(name + r'="((?:[^"\\]|\\.)*)"', line)
    return bytes(m.group(1), "utf-8").decode("unicode_escape") if m else ""
def v(name):
    m = re.search(name + r"=(\S*)", line)
    return m.group(1) if m else ""
# SSID and passphrase come from the 0600 details file the line points at.
with open(q("details")) as f:
    details = json.load(f)
for k, val in (("SSID", details["ssid"]), ("PSK", details.get("passphrase") or ""), ("IPV6", v("ipv6")), ("PORT", v("port")), ("WIFI_CAR", v("car"))):
    print(f"{k}={shlex.quote(val)}")
EOF
)"
echo "   car network: $SSID, receiver [$IPV6]:$PORT"
# With several cars (or a new one) the Wi-Fi details say which car this run is with.
if [ -n "$WIFI_CAR" ] && [ "$WIFI_CAR" != "$CAR" ]; then
  CAR=$WIFI_CAR
  printf '%s\n' "$CAR" > "$STATE/car-address"
  SETTINGS=$(/usr/bin/python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["settings"])' \
    "$LOGS/run.json" 2>/dev/null || true)
  /usr/bin/python3 tools/bench/run-info.py "$LOGS/run.json" "$CAR" "$SETTINGS" || true
  echo "   car: $CAR"
fi

status connecting "joining $SSID"
if [ -n "$EARLY_SSID" ] && [ "$EARLY_SSID" = "$SSID" ] && \
   [ "$(nmcli -g GENERAL.CONNECTION device show "$IFACE" 2>/dev/null)" = carscreen-car ]; then
  echo "3/4 Already on $SSID (WIFI_FIRST)"
  SCOPE=$(cat "/sys/class/net/$IFACE/ifindex")
else
  echo "3/4 Switching $IFACE to the car's Wi-Fi"
  WIFI=1
  scripts/apply-car-wifi.sh "$SSID" "$PSK" "$IFACE" >>"$LOGS/steps.log" 2>&1
  # Older head units (5703) give SSID and passphrase only; the phone then finds the AirPlay
  # receiver on the car's network: Bonjour first, then the network's gateway.
  car_net_ready
fi
if [ "${CTRL:-1}" = 1 ]; then
  status connecting "waiting for the car's CarPlay invite"
  # INVITE_WAIT=<seconds>: how long to wait for the invite before connecting anyway.
  for _ in $(seq $(( ${INVITE_WAIT:-15} * 2 ))); do [ -s "$LOGS/invite" ] && break; sleep 0.5; done
  if [ -s "$LOGS/invite" ]; then
    echo "   invited by $(cat "$LOGS/invite")" | tee -a "$LOGS/steps.log"
  else
    echo "   no invite within ${INVITE_WAIT:-15} s; connecting anyway" | tee -a "$LOGS/steps.log"
  fi
fi
RECEIVER=""
if [ -n "$IPV6" ]; then
  RECEIVER="[$IPV6%$SCOPE]:$PORT"
else
  status connecting "looking for the car's AirPlay receiver on $SSID"
  for _ in $(seq 20); do ip -4 -br addr show "$IFACE" | grep -q ' [0-9]' && break; sleep 1; done
  ip -br addr show "$IFACE" >>"$LOGS/steps.log"
  timeout 12 avahi-browse -rtpk _airplay._tcp >"$LOGS/bonjour.txt" 2>&1 || true
  
  # Resolved lines: =;iface;proto;name;type;domain;host;address;port;txt
  # Prefer IPv4; the car answered both (2026-11-22, the Peugeot: "CarPlay" on port 7000).
  LINE=$( { grep "^=;$IFACE;IPv4;" "$LOGS/bonjour.txt"; grep "^=;$IFACE;" "$LOGS/bonjour.txt"; } | head -1 || true)
  if [ -n "$LINE" ]; then
    ADDR=$(echo "$LINE" | cut -d';' -f8); P=$(echo "$LINE" | cut -d';' -f9)
    HOST=$(echo "$LINE" | cut -d';' -f7)
    # Wireless CarPlay runs over IPv6 link-local (2026-11-22: the Peugeot accepted control on
    # IPv4 but refused its event port there). Prefer the receiver's IPv6 address.
    V6=$(timeout 6 avahi-resolve-host-name -6 "$HOST" 2>/dev/null | awk '{print $2}' || true)
    echo "   $HOST: IPv4 $ADDR, IPv6 ${V6:-none}" | tee -a "$LOGS/steps.log"
    [ "${CAR_IPV4:-0}" != 1 ] && [ -n "$V6" ] && ADDR="$V6"
    case "$ADDR" in *:*) RECEIVER="[$ADDR%$SCOPE]:$P" ;; *) RECEIVER="$ADDR:$P" ;; esac
    echo "   Bonjour: $ADDR port $P"
  else
    GW=$(nmcli -g IP4.GATEWAY device show "$IFACE" 2>/dev/null | head -1 || true)
    [ -z "$GW" ] && GW=$(ip -4 route show dev "$IFACE" | awk '/default/ && !a {print $3; a=1}' || true)
    [ -z "$GW" ] && GW=$(ip -4 -br addr show "$IFACE" | awk '{print $3}' | cut -d/ -f1 | awk -F. '{print $1"."$2"."$3".1"}')
    RECEIVER="$GW:$PORT"
    echo "   no Bonjour answer; trying the gateway $RECEIVER"
  fi
fi
echo "   receiver: $RECEIVER" | tee -a "$LOGS/steps.log"

echo "4/4 Streaming CARPLAY-1 (size from the car) until $SECS s are up"
VIDEO="tools/car-video.sh {width}x{height}"
# Identity in initial setup: the adapter's Bluetooth address (the one the car just ran iAP2
# with) and this interface's MAC, as a phone sends them.
BT_ADDR=$(bluetoothctl show 2>/dev/null | awk '/^Controller/ && !a {print $2; a=1}' || true)
WIFI_MAC=$(tr 'a-f' 'A-F' < "/sys/class/net/$IFACE/address")
SENDER_OPTS=()
[ "$AUDIO" = 1 ] && SENDER_OPTS+=(--audio-cmd "$PWD/tools/car-audio.sh")
[ "$TUNNEL" = 0 ] && SENDER_OPTS+=(--no-tunnel)
[ "$FRAME_TS" = 0 ] && SENDER_OPTS+=(--no-frame-timestamps)
# TOUCH=1: the car's touches drive a uinput touchscreen (carscreen-touch) mapped to CARPLAY-1.
# The device rule is runtime only and harmless once the device is gone.
if [ "${TOUCH:-0}" = 1 ]; then
  SENDER_OPTS+=(--uinput)
  hyprctl eval 'hl.device({ name = "carscreen-touch", output = "CARPLAY-1" })' >>"$LOGS/steps.log" 2>&1 || true
fi
echo "   sender options: AUDIO=$AUDIO TUNNEL=$TUNNEL FRAME_TS=$FRAME_TS TAKE_SCREEN=${TAKE_SCREEN:-0}" | tee -a "$LOGS/steps.log"
CARSCREEN_STATS="$LOGS/capture-stats.jsonl" CARPLAY_IPHONE_IDENTITY=1 \
  RUST_LOG=info,carplay_sender=trace,carplay_bluetooth=debug \
  "$SENDER_BIN" --receiver "$RECEIVER" \
  --device-id "$BT_ADDR" --mac-address "$WIFI_MAC" \
  ${TAKE_SCREEN:+--take-screen} "${SENDER_OPTS[@]}" --stats-file "$LOGS/sender-stats.jsonl" \
  --video-cmd "$VIDEO" >"$LOGS/sender.log" 2>&1 &
TX_PID=$!
status connecting "AirPlay session with the car"
while [ "$SECONDS" -lt "$DEADLINE" ] && kill -0 "$TX_PID" 2>/dev/null; do
  if grep -q 'step 13' "$LOGS/sender.log" 2>/dev/null; then
    SIZE=$(sed 's/\x1b\[[0-9;]*m//g' "$LOGS/sender.log" | awk 'match($0, /width=[0-9]+ height=[0-9]+/) && !d {print substr($0, RSTART, RLENGTH); d=1}' | tr -dc '0-9 ' | tr ' ' x || true)
    status streaming "on the car screen${SIZE:+, $SIZE}"
    # Again once the device exists, in case the rule only applies to devices present.
    if [ "${TOUCH:-0}" = 1 ] && [ -z "${TOUCH_BOUND:-}" ]; then
      hyprctl eval 'hl.device({ name = "carscreen-touch", output = "CARPLAY-1" })' >>"$LOGS/steps.log" 2>&1 || true
      TOUCH_BOUND=1
    fi
  fi
  sleep 2
done
kill -0 "$TX_PID" 2>/dev/null || status error "sender stopped; see $LOGS/sender.log"
echo "Sender log tail:"; grep -E 'step|display size|audio:|tunnel:|modes:|ERROR|WARN' "$LOGS/sender.log" | tail -12
