#!/bin/bash
# Records a real iPhone doing CarPlay with a car, from the Mac, with no internet needed: the
# iPhone's network traffic (rvictl, tcpdump), its Bluetooth (PacketLogger, by hand) and its
# logs (idevicesyslog). Walks through the steps, takes timestamped notes, stops everything
# and writes a README and a first report into captures/<date>-<time>-<car>-iphone/.
#
#   tools/record-iphone.sh --check        what is ready, starts nothing
#   tools/record-iphone.sh [car]          a recording (car defaults to toyota)
#   tools/record-iphone.sh --report <dir> the report again for an earlier recording
#
# Set up the Mac first with tools/mac-setup.sh. macOS ships bash 3.2, keep it that way.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
for brew in /opt/homebrew/bin/brew /usr/local/bin/brew; do
  [[ -x $brew ]] && eval "$("$brew" shellenv)" && break
done
rvictl=/Library/Apple/usr/bin/rvictl
packetlogger=/Applications/PacketLogger.app

bold() { printf '\n\033[1m%s\033[0m\n' "$*"; }
ok() { printf '  ok    %s\n' "$*"; }
bad() { printf '  MISSING  %s\n' "$*"; problems=$((problems + 1)); }
ask() { local reply; read -r -p "$1 " reply; printf '%s' "$reply"; }
pause() { read -r -p "${1:-Press Enter to continue.} " _; }
clock() { date +%H:%M:%S; }

# Report: first look at a finished recording. Every step tolerates missing files and tshark
# errors; the raw files are what matter.
report() {
  local dir=$1 out=$1/report.txt pcap=$1/network.pcapng pklg=$1/bluetooth.pklg log=$1/syslog.log
  # Both ends on a local network: the car's Wi-Fi, not the iPhone's internet traffic.
  local lan='{10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16}'
  local car_net="(ip.src in $lan && ip.dst in $lan) || (ipv6.src == fe80::/10 && ipv6.dst == fe80::/10)"
  {
    echo "Report for $(basename "$dir"), written $(date '+%F %T')"
    echo
    echo "== Files"
    ls -lh "$dir" | sed 1d
    for f in "$pcap" "$pklg"; do
      [[ -s $f ]] && { capinfos -c -u -a -e "$f" 2>/dev/null | sed 1d || true; }
    done

    if [[ -s $pcap ]]; then
      echo
      echo "== Local network: who opened which connection (first SYNs)"
      tshark -r "$pcap" -n -Y "tcp.flags.syn == 1 && tcp.flags.ack == 0 && ($car_net)" \
        -T fields -E separator=' ' -e frame.time_relative -e ip.src -e ipv6.src \
        -e ip.dst -e ipv6.dst -e tcp.dstport 2>/dev/null | head -60 || true
      echo
      echo "== Local network: conversations"
      tshark -r "$pcap" -n -q -z "conv,tcp,$car_net" -z "conv,udp,$car_net" 2>/dev/null | head -80 || true
      echo
      echo "== mDNS: names asked and answered, by sender"
      tshark -r "$pcap" -n -Y mdns -T fields -E separator=' ' -e ip.src -e ipv6.src \
        -e dns.flags.response -e dns.qry.name -e dns.resp.name 2>/dev/null \
        | sort | uniq -c | sort -rn | head -60 || true
      echo
      echo "== AirPlay requests in the clear (before pair-verify encrypts them)"
      tshark -r "$pcap" -n -d tcp.port==7000,rtsp -Y 'rtsp.request || http.request' \
        -T fields -E separator=' ' -e frame.time_relative -e ip.src -e ip.dst -e tcp.dstport \
        -e rtsp.method -e rtsp.url -e http.request.method -e http.request.uri \
        2>/dev/null | head -60 || true
      echo
      echo "== The car's invite (/ctrl-int/), if any"
      tshark -r "$pcap" -n -Y 'frame contains "ctrl-int"' -T fields -E separator=' ' \
        -e frame.time_relative -e ip.src -e ip.dst -e tcp.dstport 2>/dev/null | head -20 || true
    fi

    if [[ -s $pklg ]]; then
      echo
      echo "== Bluetooth: connections and disconnections (reason codes)"
      tshark -r "$pklg" -n -Y 'bthci_evt.code == 0x03 || bthci_evt.code == 0x05' \
        -T fields -E separator=' ' -e frame.time_relative -e bthci_evt.code \
        -e bthci_evt.bd_addr -e bthci_evt.connection_handle -e bthci_evt.reason \
        2>/dev/null | head -40 || true
      echo
      echo "== Bluetooth: L2CAP channels opened (PSM 1 SDP, 3 RFCOMM, 23/25 AVDTP/AVCTP)"
      tshark -r "$pklg" -n -Y 'btl2cap.cmd_code == 0x02' -T fields -E separator=' ' \
        -e frame.time_relative -e btl2cap.psm 2>/dev/null | head -40 || true
      echo
      echo "== Bluetooth: RFCOMM payloads (iAP2 starts ff 5a), first 200"
      tshark -r "$pklg" -n -Y 'btrfcomm && data' -T fields -E separator=' ' \
        -e frame.time_relative -e bthci_acl.src.bd_addr -e btrfcomm.channel -e data.data \
        2>/dev/null | head -200 | cut -c1-200 || true
    fi

    if [[ -s $log ]]; then
      echo
      echo "== Logs: CarPlay lines that look like trouble, first 150"
      grep -i -E 'carplay|carkit|airplay|iap2|accessor|wireless' "$log" \
        | grep -i -E 'disconnect|error|fail|timeout|timed out|invalid|reject|denied|lost' \
        | head -150 | cut -c1-300 || true
    fi

    if [[ -s $dir/timeline.txt ]]; then
      echo
      echo "== Timeline"
      cat "$dir/timeline.txt"
    fi
  } >"$out"
  grep -i -E 'carplay|carkit|airplay|iap2|accessor|wireless' "$log" >"$dir/syslog-carplay.log" 2>/dev/null || true
  echo "Report: $out"
}

check() {
  problems=0
  bold "Checking the Mac"
  for t in tcpdump tshark capinfos idevice_id ideviceinfo idevicesyslog; do
    if command -v $t >/dev/null; then ok "$t"; else bad "$t (run tools/mac-setup.sh, then brew install libimobiledevice)"; fi
  done
  if [[ -x $rvictl ]]; then ok rvictl; else bad "rvictl (run tools/mac-setup.sh)"; fi
  # rvictl exits 0 even when it fails, as it does without the rpmuxd daemon (not loaded on this Mac after Xcode setup).
  if launchctl print system/com.apple.rpmuxd >/dev/null 2>&1; then ok rpmuxd; else
    bad "rpmuxd, which rvictl needs: sudo launchctl bootstrap system /Library/Apple/System/Library/LaunchDaemons/com.apple.rpmuxd.plist"
  fi
  if [[ -d $packetlogger ]]; then ok PacketLogger; else bad "PacketLogger in /Applications (Additional Tools for Xcode)"; fi
  if [[ -r /dev/bpf0 ]]; then ok "packet capture without sudo"; else bad "packet capture: /dev/bpf0 not readable (Wireshark's ChmodBPF; log out and in)"; fi
  ok "free space $(df -h "$repo" | awk 'NR==2 {print $4}')"

  bold "Checking the iPhone"
  udid=$(idevice_id -l 2>/dev/null | head -1 || true)
  if [[ -z $udid ]]; then
    bad "iPhone on the cable: plug it in, unlock it, tap Trust"
  else
    model=$(ideviceinfo -u "$udid" -k ProductType 2>/dev/null || echo unknown)
    ios=$(ideviceinfo -u "$udid" -k ProductVersion 2>/dev/null || echo unknown)
    build=$(ideviceinfo -u "$udid" -k BuildVersion 2>/dev/null || echo unknown)
    ok "$model, iOS $ios ($build), UDID $udid"
  fi
  if ((problems)); then
    echo
    echo "$problems thing(s) to fix first."
    return 1
  fi
}

record() {
  local car=$1 dir started
  # Global, so cleanup sees them from the EXIT trap.
  tcpdump_pid='' syslog_pid='' rvi=''
  check || exit 1
  dir=$repo/captures/$(date +%F-%H%M)-$car-iphone
  mkdir -p "$dir"
  # Keep the Mac awake while this runs (lid open; on battery the display may still dim).
  caffeinate -dims -w $$ &

  cleanup() {
    trap - EXIT INT TERM
    bold "Stopping"
    [[ -n $tcpdump_pid ]] && kill "$tcpdump_pid" 2>/dev/null && wait "$tcpdump_pid" 2>/dev/null || true
    [[ -n $syslog_pid ]] && kill "$syslog_pid" 2>/dev/null || true
    if [[ -n $rvi ]]; then
      "$rvictl" -x "$udid" >/dev/null 2>&1 || sudo "$rvictl" -x "$udid" >/dev/null 2>&1 || true
    fi
    echo "Stopped at $(clock)."
  }
  trap cleanup EXIT
  trap 'exit 130' INT TERM

  bold "Before starting"
  cat <<EOF
  - The laptop's Bluetooth is off (or it is far away), so the car takes the iPhone.
  - The iPhone's Wi-Fi and Bluetooth are on, and it has restarted since the logging profile
    was installed (the profile expires after a few days).
  - The car is on (engine running) and CarPlay is not connected yet. If the iPhone is
    already connected to the car, turn the iPhone's Bluetooth off for now.
EOF
  pause
  local mode
  mode=$(ask "Is this a fresh pairing (f) or a reconnect of an iPhone the car knows (r)?")
  case $mode in f* | F*) mode="fresh pairing" ;; *) mode="reconnect" ;; esac

  bold "1/3 Network"
  "$rvictl" -s "$udid" >/dev/null 2>&1 || true
  if ifconfig rvi0 >/dev/null 2>&1; then
    rvi=1
  else
    echo "rvictl could not start rvi0. Run --check; otherwise unplug and replug the iPhone." >&2
    exit 1
  fi
  sleep 1
  # -P: pcapng. Without it macOS tcpdump writes rvi0's PKTAP frames as pcapng blocks behind a
  # pcap header, and nothing can read the file.
  tcpdump -i rvi0 -n -s 0 -U -P -w "$dir/network.pcapng" 2>"$dir/tcpdump.err" &
  tcpdump_pid=$!
  sleep 2
  if kill -0 "$tcpdump_pid" 2>/dev/null; then ok "recording the iPhone's network on rvi0"; else
    echo "tcpdump stopped:" >&2; cat "$dir/tcpdump.err" >&2; exit 1
  fi

  bold "2/3 Logs"
  idevicesyslog -u "$udid" --no-colors >"$dir/syslog.log" 2>"$dir/syslog.err" &
  syslog_pid=$!
  sleep 3
  if kill -0 "$syslog_pid" 2>/dev/null && [[ -s $dir/syslog.log ]]; then
    ok "recording the iPhone's logs"
  else
    syslog_pid=''
    echo "  idevicesyslog is not working. Instead: open Console.app, pick the iPhone on the left,"
    echo "  press Start streaming. At the end, select all and save as $dir/syslog.log"
    open -a Console
    pause "Press Enter when Console is streaming."
  fi

  bold "3/3 Bluetooth (PacketLogger)"
  open -a "$packetlogger"
  sleep 2
  # PacketLogger has no scripting dictionary and opens on the Mac's own Bluetooth. Clicking
  # File, New iOS Trace through System Events (needs Accessibility for the terminal) opens a
  # live trace of the plugged-in iPhone without a picker.
  local window
  window=$(osascript -e 'tell application "System Events" to tell process "PacketLogger"
    set frontmost to true
    click menu item "New iOS Trace" of menu "File" of menu bar 1
    delay 3
    return name of front window
  end tell' 2>/dev/null || true)
  if [[ $window == *iPhone* ]]; then
    ok "PacketLogger window \"$window\""
    echo "  Check that packets scroll in it; close any other PacketLogger window."
  else
    cat <<EOF
  Could not open the iOS trace by itself. PacketLogger opens on the Mac's own Bluetooth,
  which is not what we want: choose File, New iOS Trace and pick the iPhone. Packets should
  start to scroll in that new window. If the iPhone is not offered, the logging profile is
  missing or expired, or the iPhone has not restarted since it was installed.
EOF
  fi
  pause "Press Enter when the trace is running."

  started=$(date +%s)
  echo "$(clock) +0s recording started ($mode)" >"$dir/timeline.txt"
  bold "Recording. Now connect the iPhone to the car."
  cat <<EOF
  Type a note and Enter whenever something happens; each gets the time. Ideas:
  bt on, paired, carplay on screen, music, map, switched to car menu, back to carplay,
  error on screen, carplay gone. Keep going for at least 2 minutes after CarPlay appears
  (the laptop is dropped 60 s in). Type "stop" to finish; Enter alone shows the time.
EOF
  local note elapsed
  while true; do
    elapsed=$(($(date +%s) - started))
    read -r -p "[$(clock) +${elapsed}s] " note || break
    [[ $note == stop ]] && break
    [[ -z $note ]] && continue
    echo "$(clock) +$(($(date +%s) - started))s $note" >>"$dir/timeline.txt"
  done
  echo "$(clock) +$(($(date +%s) - started))s recording stopped" >>"$dir/timeline.txt"
  cleanup

  bold "Save the Bluetooth trace"
  printf '%s' "$dir/bluetooth.pklg" | pbcopy
  cat <<EOF
  In PacketLogger, in the iPhone window: stop the trace, then File, Save As, and save it as
    $dir/bluetooth.pklg
  (the path is on the clipboard: in the save dialog press Cmd-Shift-G and paste it).
EOF
  while [[ ! -s $dir/bluetooth.pklg ]]; do
    [[ $(ask "Press Enter once saved, or type skip:") == skip ]] && break
  done

  local notes
  notes=$(ask "Anything else to note about this run (one line, optional)?")
  cat >"$dir/README.md" <<EOF
# $car, iPhone, $(date +%F)

- Car: $car
- iPhone: $model, iOS $ios ($build)
- Connection: $mode
- Recorded on the Mac with tools/record-iphone.sh, $(head -1 "$dir/timeline.txt" | cut -d' ' -f1)
  to $(tail -1 "$dir/timeline.txt" | cut -d' ' -f1) (Mac clock)
- Files: network.pcapng (rvictl, the iPhone's own traffic), bluetooth.pklg (PacketLogger),
  syslog.log (idevicesyslog or Console), timeline.txt, report.txt
${notes:+- Notes: $notes
}
## Timeline

\`\`\`
$(cat "$dir/timeline.txt")
\`\`\`
EOF
  rm -f "$dir/tcpdump.err"
  [[ -s $dir/syslog.err ]] || rm -f "$dir/syslog.err"

  bold "Writing the report"
  report "$dir"
  echo
  echo "Done: $dir"
  echo "Another run: tools/record-iphone.sh $car. Back online, ask Claude to read this folder."
}

case ${1:-} in
  --check) check ;;
  --report) report "${2:?usage: --report <capture dir>}" ;;
  -h | --help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) record "${1:-toyota}" ;;
esac
