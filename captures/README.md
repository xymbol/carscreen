# Captures

Local only. Everything here except this README is gitignored, because captures contain
device identifiers. Each capture gets a sibling README: car, iPhone model, iOS version, what was
done.

## Recording an iPhone with a car

What a real iPhone does with a car is the reference when our laptop does something different.
The recording is made on a Mac with the iPhone on a USB cable. The laptop's Bluetooth must be
off, so the car takes the iPhone.

### Once: setup

- iPhone: in Safari, open developer.apple.com/bug-reporting/profiles-and-logs, sign in with any
  Apple ID, download "Bluetooth for iOS", then install it from the top of Settings ("Profile
  Downloaded"). Restart if asked. It expires after a few days; reinstall when needed.
- Mac: the full Xcode app from the App Store (the command line tools alone lack `rvictl` and
  `xctrace`), and "Additional Tools for Xcode" of the same version as Xcode (search for it on
  developer.apple.com/download/all, which lists every version), then drag
  Hardware/PacketLogger.app to /Applications. Then run `tools/mac-setup.sh`: it installs
  Homebrew, git, gh, uv and Wireshark, finishes Xcode's first launch (device support and
  `rvictl`), and lists what is still missing.
- Plug the iPhone into the Mac and tap Trust.

### Each recording

`tools/record-iphone.sh [car]` does all of this offline: it checks the Mac and the iPhone
(`--check` alone does only that), starts the network and log recordings, opens PacketLogger,
takes timestamped notes, stops everything, and writes the README and a first report
(`report.txt`) into `captures/<date>-<time>-<car>-iphone/`. It uses `idevicesyslog`
(`brew install libimobiledevice`) for the logs and falls back to Console.app. The steps by hand:

Start all three before the iPhone connects to the car, then run CarPlay for two minutes (more
if the question is about something later, such as switching screens).

1. **Network**, the iPhone's own traffic, readable up to AirPlay pairing (its adverts, the car's
   invite, the session start):
   ```sh
   xcrun xctrace list devices        # the iPhone's UDID
   rvictl -s <UDID>
   sudo tcpdump -i rvi0 -w <name>.pcap
   ```
2. **Bluetooth**: PacketLogger, File, New iOS Trace; save it as `<name>.pklg`. Wireshark and
   `btmon -r` read it. PacketLogger opens on a trace of the Mac's own Bluetooth; the iPhone
   needs its own window, File, New iOS Trace (the script clicks it through System Events). A
   sysdiagnose also holds the trace (AssistiveTouch with Single-Tap set to Analytics; the file
   is `logs/Bluetooth/bluetoothd-hci-latest.pklg`). The iPhone's log already holds every iAP2
   message in full (`accessoryd` `LOG;` lines), so the trace matters only for Bluetooth itself.
3. **Logs**: Console.app, select the iPhone, Start streaming, filter on `CarPlay` or `carkit`;
   save as `<name>.log`.

Afterwards: stop tcpdump, `rvictl -x <UDID>`, and copy the files to the laptop as
`captures/<date>-<car>-iphone/`, with a README: car, iPhone model, iOS version (Settings,
General, About), what was done and when (with clock times, so steps line up with the
recordings).

A sysdiagnose (both volume buttons and the side button for about a second; the file appears
after about 10 minutes under Settings, Privacy & Security, Analytics & Improvements,
Analytics Data) holds the same Bluetooth log when no Mac is at hand. It also holds a lot of
personal data: keep it local and take only the Bluetooth log from it.
