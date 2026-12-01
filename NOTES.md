# Notes

How the cars behave, and why the code does what it does. The specs in `libs/` say what to
send; this file holds the evidence and context behind them, by topic: what each car needs,
what an iPhone does, what was measured, and the leads that did not work.

The findings come from runs with two cars, a 2025 Peugeot 208 GT (Argentina) and a 2024 Toyota
Corolla Cross with the TAS600 head unit (Brazil), plus recordings of a real iPhone with each
car (its network, its log and, for the Peugeot, its Bluetooth trace). Each fact says how it is
known: (captured) from an iPhone recording, (observed) from our own runs, (measured), (third
party) from another project's notes and not checked by us, or (hypothesis). Dates appear only
where they matter.

Addresses, host names and Wi-Fi names are placeholders: laptop `02:11:22:33:44:55`, iPhone
`02:11:22:33:44:66`, Peugeot `02:AA:BB:CC:DD:01`, Toyota `02:AA:BB:CC:DD:02`, host
`car.local`, Wi-Fi `<car Wi-Fi name>`. The recordings themselves stay in `captures/`: they hold
call history and exact positions.

## Bluetooth and pairing

- **Phone class.** Cars list only phones in "add a phone". `Class =` in
  `/etc/bluetooth/main.conf` does not stick: bluetoothd's hostname plugin sets the class from
  the chassis (laptop, 0x6c010c). `btmgmt class 2 12` (phone, smartphone) does, and the
  Peugeot listed "laptop" at once. `scripts/apply-bluetooth.sh` does this. (observed)
- **Who starts the pairing.** The Peugeot is visible in a scan; pairing from the laptop led to
  iAP2 at once, and the car opens iAP2 again on every reconnect. A bond the car made while the
  class was still wrong never did. The Toyota is never visible: it searches for phones, so the
  laptop must be discoverable, and the car's own pairing attempt is the one that works (a
  laptop attempt at the same time collides). libs/bluetooth "Who starts the pairing".
  (observed)
- **Phonebook and messages.** Without a phonebook server (PBAP) the Toyota sits on "Loading
  content..." and never opens iAP2. An empty one (BlueZ's `obexd` over empty folders) is
  enough: it pulls `pb.vcf` and `cch.vcf`, gets nothing, and goes on. It also reads an empty
  message store (MAP) when one is served. The Peugeot only complains about phonebook sync.
  `car-test.sh` serves both by default (`PHONEBOOK=1`, `MESSAGES=1`). (observed)
- **Device ID.** The Toyota reads our Device ID record (BlueZ defaults, vendor 0x1d6b) just
  before identification. An iPhone's values (vendor 0x004C, product 0x791E) changed nothing.
  (observed)
- **Profiles.** Hands-free and A2DP come up beside iAP2 and stay up. The Peugeot's SDP lists
  the iAP and CarPlay accessory UUIDs, HFP, A2DP sink, AVRCP, a PBAP client and PnP (class
  0x740408). (observed)
- **Trusted cars come back on their own.** The Toyota joins "laptop" over Bluetooth at
  start-up, before it is ready. After a failed attempt it opens iAP2 again only when "laptop"
  is reconnected from the car's device list. (observed)

## iAP2

- **Link.** The car sends the detect bytes `ff55 0200 ee10`, the phone echoes them, and the car
  opens the link with a SYN (Peugeot: max outstanding 5, max length 4096, retransmit 2000 ms,
  cumulative ack 500 ms, 30 retransmissions, 5 cumulative acks, control session 10). Layouts in
  libs/iap2. (observed)
- **Order.** The Peugeot ignores StartIdentification when it comes first (30 retransmissions,
  no ack, "connection failed") and answers when authentication comes first. The Toyota works
  both ways. An iPhone identifies first with the Toyota. carplay-bluetooth starts with
  authentication and remembers the order per car (`bluetooth/orders.json`). (observed,
  captured)
- **Certificate request.** A plain `aa00` (no parameters) gets the full certificate (`aa01`, a
  607-byte ECC certificate) from both cars. With an empty parameter 0 the Peugeot acknowledges
  it and never answers. An iPhone's `aa00` carries a parameter, so the car answers with its
  certificate serial (`aa06`) instead; authentication completes either way. Nothing is
  verified on our side. (observed, captured)
- **The exchange** as the Peugeot runs it, within 2 s of opening iAP2: `aa00`, `aa01`, `aa02`
  (32-byte challenge), `aa03`, `aa05`, `1d00`, `1d01`, `1d02`, `4e09`, `5702`, `5703`, then
  `4e0b`, `4e0a`, `4e0d`. The CarPlay icon appears on the dash after the first complete one.
  (observed)
- **Identification.** Each car lists the messages it accepts from the phone and those it
  sends. The Peugeot accepts `5702`, `4e0d`, `4e09`, `4e0c` and `4e0e`, not `4300`. The Toyota
  sends only `5703` and `aa06`. An iPhone sends only what the car's identification lists (it
  refused itself a `6807`). (observed, captured)
- **Wi-Fi handover.** Both cars answer `5702` with a flat `5703`: SSID and passphrase, no
  AirPlay address. So the phone finds the receiver over Bonjour (see "Discovery and the
  control invite"). libs/bluetooth "The iAP2 exchange". (observed)
- **Early updates.** The Toyota acknowledges `5702` but answers it only when DeviceTimeUpdate,
  DeviceLanguageUpdate and WirelessCarPlayUpdate (`4e0b`, `4e0a`, `4e0d`) come first; `4e0d`
  is the one that matters. Then `5703` comes within 40 ms. This is `CARPLAY_EARLY_UPDATES=1`,
  in the daemon's default set for new cars. (observed)
- **What an iPhone sends** to the Toyota on a fresh pairing: identification, then `4e0c`,
  `5702`, `4e09`, `4e0b`, `4e0a`, `4e0d`. The car answers `5703` 16 s later, when the driver
  accepts CarPlay on the car; the iPhone then sends a second `5702` with a 57-byte `4e0e`, and
  a second `5703` comes back at once. Ours: one `5702` and a 28-byte `4e0e` before any `5703`.
  (captured)
- **The car decides on Bluetooth.** On the Toyota, with our messages unchanged, `5703` comes
  5 to 7 s after `5702` on a fresh pairing (the car shows its first-time dialog meanwhile) and
  after 0.02 to 0.07 s on a reconnect. Only the first kind leads to an invite. (observed)
- **Layouts read elsewhere.** `4e0c` (a UUID string), `4e0e` (Bluetooth and USB transport ids)
  and `4300` CarPlayAvailability (USB and wireless groups) come from other projects, and some
  cars are said to stay silent until `4300` includes the USB group. libs/iap2 "Known
  parameters" marks them unverified. (third party)

## The car's Wi-Fi and the laptop

### One Wi-Fi card, one network

Two managed interfaces on the MT7925 both associate, but the radio time-shares between their
channels and both links collapse (measured; the main link on 5 GHz, the second on a 2.4 GHz
hotspot):

| | Main link download | Main link ping (avg / max) | Second link |
| --- | --- | --- | --- |
| One connection | 16 to 26 Mbit/s | 11 / 74 ms | |
| Both up, second idle | 2.3 to 4.3 Mbit/s | 105 / 313 ms | ping 314 / 773 ms |
| Both busy | 1.0 Mbit/s | 561 / 1722 ms | download did not start in 10 s |

So the built-in card switches to the car's network for the session, and the internet comes
from a separate uplink. (`scripts/apply-wifi-vif-test.sh` reproduces the test.)

### On the car's network

- **Networks.** The Peugeot's is 5 GHz, with addresses by DHCP in 192.165.100.0/24. The
  Toyota's is "Toyota Smart Connect" (the TAS600's default name) on 172.16.222.0/24, the car at
  `.1`. (observed)
- **IPv6.** The receiver is reached over IPv6 link-local as well as IPv4, so sockets keep the
  interface scope. The laptop's link-local address stays tentative for a moment after
  joining; connecting at once fails with `EADDRNOTAVAIL`. (observed)
- **Firewall.** The car sends UDP timing requests to the laptop, and ufw drops unsolicited
  inbound traffic. One rule allows inbound on the car card from the car's subnet and IPv6
  link-local (`scripts/apply-car-firewall.sh`). (observed)
- **Regulatory domain.** Laptop station mode covers 5 GHz channels 36 to 165 (`US`); 52 to 144
  are DFS. Worth checking if a car's access point picks a channel the local table treats
  differently. (measured)

### Uplinks

- Ethernet (from a travel router) is best: wired routes win and there is no second radio.
  The laptop has no built-in port.
- A phone over USB tethering works. A phone that knows the car also joins the car's Wi-Fi on
  its own: turn its Wi-Fi off during sessions. It does not disturb the session (the Toyota's
  drop was the same without it), but its adverts make ours appear as "iPhone #2".
- A second Wi-Fi card (a USB adapter on `rtw88_8821au`) works through its own profile,
  `carscreen-uplink`. Saved networks are tied to the built-in card, so it gets a clone.
- A slow uplink makes streamed music choppy (275 ms, about 28 KB/s); local sound stays steady.
- Moving the internet mid-session cuts off whatever is driving the test, so `car-test.sh`
  never does it. Restoring the usual Wi-Fi when it is out of range takes about 90 s.

## Discovery and the control invite

- **The receiver.** Both cars advertise `_airplay._tcp` "CarPlay" on their own host, port
  7000. The Peugeot's TXT: `deviceid=<its address>`, `features=0x4040280,0x61`, `flags=0x4`,
  `model=Crony 2010Peugeot`, `srcvers=320.17.6`, `fv=10.01.03`. The Toyota has the same
  `features` and `srcvers=320.17.8`. Both have the CarPlay-control bit (37). (observed)
- **The invite.** Once the phone is on the car's network and advertises `_carplay-ctrl._tcp`,
  the car opens that port and sends `GET /ctrl-int/1/connect`; the phone then connects to
  port 7000. The iPhone gets the invite before it connects to 7000 with both cars. libs/session
  "Before the session". (captured)
- **The Peugeot** invites within 3 s every time. When the laptop connected before the invite,
  the car accepted the initial SETUP and then ended the session (it closed the control
  connection on `GET /info` and refused the events port). Waiting for the invite fixed it.
  (observed)
- **The Toyota** invites only an advert copied from the iPhone it invited (instance `iPhone`,
  TXT `id` first and in lower case, `srcvers=1005.13.1`, `_device-info._tcp` model `V53AP`;
  `CARPLAY_CTRL_IPHONE=1`), and only right after its first-time CarPlay dialog. The invite
  came 0.03 s after the iPhone's mDNS answer carrying the advert, and 1 to 3 s after the
  laptop joined the car's Wi-Fi. (captured, observed)
- **The Toyota does not browse.** It sends no mDNS queries; it only answers ours for
  `_airplay._tcp`. On a reconnect it sends nothing on Wi-Fi at all until we browse, even with
  our advert up 75 s before Bluetooth connected. (observed)
- **Advert values elsewhere.** An Audi (same `features`, `srcvers` 320.17.7) is reported to
  invite an advert named "sender" with `srcvers` 950.7.1 and not "iPhone" with 566.25.21, our
  old default; the failing build also sent placeholder addresses the car checks, so the lead
  is weak. (third party: cardeck notes)

## The AirPlay session

- **Pairing.** pair-setup (SRP, code 3939) once per car, with the receiver's signature
  verified; later sessions run pair-verify only. `/auth-setup` (MFi) is skipped; neither car
  asks for it. libs/session "Pairing". (observed)
- **Initial SETUP** returns only `keepAlivePort`, `eventPort` and `timingPort`. Leaving out
  `et` after pairing selects ChaCha20-Poly1305 streams. (observed)
- **`/info`.** The Peugeot reports one display, 1060x480 (202x92 mm), `maxFPS` 30, no
  `hevcInfo`, touchscreen, buttons and telephone keys as HID devices, media audio formats per
  `audioType`, `keepAliveSendStatsAsBody` and `nightMode`. The Toyota reports 1280x720, a
  `ButtonInput` device and `limitedUI` (already true while parked, so not a driving signal).
  (observed)
- **Events channel.** The Peugeot sends `iAPSendMessage` with the detect bytes once a second
  after setup. The Toyota sends nothing on it unless it invited the phone. (observed)
- **Claiming the screen.** At the start `/info` lists screen and audio as the head unit's.
  Without a `modesChanged` taking the screen after RECORD, the Peugeot stays on its own screen
  and asks for a key frame about every 3 s. With it, the car switches to CarPlay at once.
  (observed)
- **Ending.** TEARDOWN at the end of a session goes unanswered by both cars; they go quiet
  anyway, with no error. A new session with the saved pairing streams again in about a minute.
  (observed)

### Leaving CarPlay and coming back

When the driver opens the car's own menus, the car sends `changeModes` taking the screen (the
audio stays with the phone, so sound keeps playing). What an iPhone does, the same with both
cars (captured):

1. answers 200, sends `modesChanged` (screen to the car), closes the screen connection and
   sends one more request (hypothesis: TEARDOWN of the screen stream), within 25 ms; then
   only keep-alives;
2. on the car's `requestUI` (the driver taps CarPlay): answers 200, sends `modesChanged`
   (screen to the phone), a new SETUP for the screen stream, connects to the new port and
   streams again. No second RECORD.

Keeping the screen stream open instead does not work: the Peugeot never sends `requestUI`,
and the Toyota sends it but stays on its menu. Doing as the iPhone does is
`CARPLAY_SCREEN_SUSPEND=1` (libs/session "Answering changeModes"): the Peugeot came back 5 of 5
times, mostly within 1 to 2 s; the Toyota 1.4 s after the tap, but only with the tunnel
answers (see "The iAP2 tunnel"). (observed)

### Borrows: reversing camera and ignition off

- **Reversing camera.** The car borrows the screen (`changeModes`, `borrowID` `backupCamera`,
  unborrow constraint 1000), and ends the borrow with an unborrow or, after 19 s in reverse
  once, a take of its own. Either way it shows CarPlay again only after the phone takes the
  screen back with `modesChanged`; without that it asks for key frames and waits for the
  driver to pick CarPlay. The sender takes the screen back whenever a borrow ends: three
  reverses, CarPlay back on its own each time (Peugeot). Whether an iPhone does the same is
  not captured. (observed)
- **`displayOff`** borrows are handled with the stream kept running. (observed)
- **Ignition off.** The car borrows the screen with `borrowID` `uiNotification`, and about 80 s
  later takes main audio. The CarPlay button stays, but tapping it sends nothing while the
  tunnel stays busy. Switching the ignition back on is not tried yet. (observed, Peugeot)

## Video

- **Format.** H.264 only (no `hevcInfo` in either car). The Peugeot needs key frames that open
  on the IDR slice, with SPS and PPS only in the config frame; the config body is a bare avcC
  record. libs/session "Screen stream". (observed)
- **Frame rate.** The Peugeot reports `maxFPS` 30, and the capture runs at a fixed 30 fps; frames
  are damage driven, so an idle screen sends few. Sessions hold 30 fps; the Toyota at about
  1.2 Mbit/s with a 7 ms round trip and no key frame requests. (measured)
- **Size.** The car gets CARPLAY-1 at its full pixel size; Hyprland's scale makes things
  bigger. Scale 1 is too small to touch on both cars. 1.25 (848x384 points) suits the Peugeot;
  1.5 becomes 1.67, since Hyprland needs a scale that divides the size evenly. (observed)
- **Theme switches.** `hyprctl reload` resets CARPLAY-1 to 1920x1080, and the capture then
  stops producing frames without an error. The pipeline scales to the car's size, the
  theme-set hook puts the size back, and the capture restarts after 3 s without frames
  through the portal's restore token (no picker). (observed)
- **Capture.** The ScreenCast portal's picker is the user's consent and is never answered by
  a script. The token from the first pick (`persist_mode` 2) is reused afterwards, also after a
  mode change; a capture of the wrong size is refused.

## Audio

- **Inside the session.** Media audio is a second stream (type 100, format 32768, PCM),
  claimed with `modesChanged` after the screen. Neither car sends anything on the audio
  control port. On the Peugeot, sound plays with the picture, lip sync is good and the car's
  volume knob controls it. libs/session "Audio". (observed)
- **The Toyota needs the tunnel answers.** With the tunnel up but its subscriptions
  unanswered, the CarPlay source shows "nothing playing" and stays silent while packets flow.
  With the answers (`CARPLAY_IAP2_ANSWERS`), sound, the volume knob and the source name
  ("Laptop audio" by "carscreen") work; `playing` or `stopped` makes no difference. (observed)
- **Packets are right.** An independent receiver decoded every packet of a 440 Hz test tone
  (3361 of 3361, 352-frame steps, 1444-byte datagrams). (measured)
- **The sink.** `tools/car-audio.sh` makes a PipeWire sink and records its monitor. The
  recorder needs `node.dont-move=true`: otherwise picking the laptop speaker in the audio menu
  moves it to the speaker's monitor and the car echoes the speaker. (observed)
- **Bluetooth audio (A2DP)** reaches the car's speakers, but the car plays it only with its
  source on Bluetooth. Picking that source takes the screen back from CarPlay, tapping CarPlay
  afterwards sends nothing, and the Peugeot closed the session two minutes later. Sound has to
  stay inside the session. (observed)

## Touch

- The car's touchscreen is a HID device described in `/info`. The sender makes the uinput
  device `carscreen-touch` at the car's size, mapped to CARPLAY-1, and touch follows the
  scale. (observed)
- Accuracy (nine targets, Peugeot, driver's seat): taps land on average 18 px right and 6 px
  low, worst 29 px. The offset does not grow across the screen, so the mapping is right; it is
  larger on the top row, which fits reaching over from the driver's seat. Not corrected.
  (measured)
- The Toyota's touch is finer (1280x720) but feels slower. Not measured; touch-to-frame time
  would tell whether it is the car's reports, our encoder or the car's decoder.
- Both cars also list button HID devices (the Peugeot `Buttons`, the Toyota `ButtonInput`,
  plus telephone keys). They are not used yet (PROGRESS.md "Next").

## The iAP2 tunnel

iAP2 also runs over the events channel (`iAPSendMessage`), after the Bluetooth exchange.
libs/session "iAP2 tunnel" and libs/bluetooth "After the tunnel exchange".

- **Opening it.** The Peugeot opens it itself with the detect bytes. The Toyota opens it only
  when it invited the phone, and never sends its own detect; the sender sends one after 3 s
  of silence (`CARPLAY_TUNNEL_DETECT`), which an uninvited Toyota accepts and never answers.
  (observed)
- **Subscriptions.** Over the tunnel the car subscribes to updates: `5000` now playing, `4154`
  call state, `4157` communications, `4170` recent calls and favourites, `4c00` media library,
  `5200` route guidance (`5203` stops it) and `6800` a HID component. They are not requests
  for the screen. (observed)
- **An iPhone's answers** (Toyota): `5001` (then about every second), `4155`, `4158`, `4171`
  (real call history), `4c01`, `4c04` per media library; nothing for `6800`. Before the car
  subscribes it sends `4e0c`, `4e09`, `4e0a`, `4e0d` and `4e0e` again. (captured)
- **Ours** (`CARPLAY_IAP2_ANSWERS=stopped`): empty answers that say nothing plays, which is
  what unlocks the Toyota's sound. The Peugeot works without them. (observed)
- **Location.** On `fffa` the car sends `fffb` with NMEA sentences, `GGA`, `RMC` and `PASCD`,
  about once a second, the first 3 s after the request (the Peugeot one sentence per message,
  the Toyota all three in one). Each car has its own receiver: the two fixes agree within a few
  metres. `CARPLAY_LOCATION=1`; libs/bluetooth "Location over the tunnel". (captured,
  observed)
- **Vehicle speed.** `PASCD` is proprietary: speed and gear (layout a guess, libs/iap2 "Known
  parameters"). While moving its speed matches GPS speed (median difference 0.33 km/h over
  1182 pairs). Once the car stops measuring, it repeats the last measured speed (`n=1`, 7 km/h
  in P once), so the sender reports 0 in P. (measured)
- **Night mode.** `/info` `nightMode` matched the time of day in every run (false in 6 morning
  runs, true in 36 evening ones). The Peugeot sent `setNightMode` with `{nightMode: false}`
  once. No run has crossed dusk yet. (observed)
- **Not offered.** Neither car lists a vehicle status message (range, outside temperature).
  Beyond location a car gives the phone its screen, night mode, steering side, make and model,
  HID devices and, on the Toyota, its own icon. (observed)
- **`disableBluetooth`** is answered 200 by the Toyota, which keeps Bluetooth up anyway.
  (observed)

## Per car

### Peugeot 208 GT

2025, Argentina. Head unit `PEUGEOT_CAR`, `srcvers` 320.17.6, 1060x480. Everything works:
picture, sound, touch, the car's menus and back, the reversing camera with CarPlay back on its
own, GPS and night mode for the apps. A 30 min drive held 30 fps with no audio packets
dropped. (observed)

It needs, all of them: authentication before identification with a plain `aa00`; Bonjour and
the control invite, since `5703` carries no address; IPv6 link-local with its scope kept; key
frames that open on the IDR slice; a `modesChanged` claiming the screen after RECORD; and
`CARPLAY_SCREEN_SUSPEND=1` for the menus. Open: the ignition switched back on mid-session.

### Toyota Corolla Cross

2024, Brazil. Head unit TAS600 ("Toyota Smart Connect"), firmware 1.25.101, `srcvers`
320.17.8, 1280x720. After a fresh pairing everything works: invite, tunnel, picture, touch,
sound, the volume knob, the car's menus and back; a 15 min session held one Bluetooth link and
30 fps. (observed)

It needs: the laptop discoverable (the car searches for phones); an empty phonebook server;
the early updates before `5702`; the iPhone's control advert; the tunnel answers; and
`CARPLAY_SCREEN_SUSPEND=1`, which without the answers makes it drop the phone.

**Reconnects (open).** Without the first-time dialog, which comes only after deleting "laptop"
in the car and pairing again, the car answers `5702` at once, never invites, never opens the
tunnel, and closes Bluetooth about 60 s after it opened iAP2. The close is deliberate (RFCOMM,
mux, L2CAP, then ACL with reason 0x13, remote user terminated), with nothing sent by either
side for the 59 s before it. The AirPlay session keeps streaming: picture and touch, no sound,
and the car's menus say no CarPlay device is connected. The car seems to decide on Bluetooth,
before Wi-Fi. (observed) Hypothesis: on a reconnect the car takes a path we do not complete.
Next: record a real iPhone reconnecting cold, and compare our SETUP and RECORD bodies with an
iPhone's. Leads already tried are under "What did not work".

TAS600 is Toyota's "Smart Connect" platform (also in European Yaris, C-HR and Corolla). Its
license disclosure names Harman and a Linux on an NXP i.MX. Owners report the unit dropping
phones, wired and wireless, and unstable CarPlay with recent iPhones, so part of what we see
may be the car's own weakness. (third party)

## Laptop and performance

The test laptop is a Framework Laptop 13 (AMD Ryzen AI 5 340, Radeon 840M) with a MediaTek
MT7925 for Wi-Fi 7 and Bluetooth, BlueZ 5.87, NetworkManager with wpa_supplicant, and
PipeWire. Only the MT7925 has been tried in a car.

- **No USB device mode.** There is no `/sys/class/udc`; the Type-C ports' data roles are the
  PD controller's view only. So the laptop cannot be the USB device a wired car expects.
- **Encoding.** `vah264enc` (VA-API, `gst-plugin-va`) is the default; `vulkanh264enc` measures
  the same on loopback (16.5 vs 17.2 ms p50).
- **Touch** needs write access to `/dev/uinput` (`scripts/apply-uinput.sh`).

### Latency

Measured on the laptop against a second machine on the same Wi-Fi network, before any car:
from a timestamp on CARPLAY-1 to the decoded frame on the receiver, 60 fps, VA-API H.264
(`tools/README.md` has the setup).

| Source | Size | Path | p50 | p95 |
| --- | --- | --- | --- | --- |
| generated, no capture | 800x480 | to receiver | 8 ms | 12 ms |
| portal, native client | 800x480 | to receiver | 14 ms | 19 ms |
| portal, native client | 1920x720 | loopback | 28 ms | 30 ms |
| portal, native client | 1920x720 | to receiver | 33 ms | 94 ms |
| portal, Chromium page | 1920x720 | to receiver | 93 ms | 355 ms |

Portal capture costs about one frame (11 ms). Chromium adds about 40 ms of its own, so latency
checks use the native clock client. The long p95 at 1920x720 is the shared Wi-Fi; in a car the
link is the head unit's own. On the receiver, `vulkanh264dec` backs up; `avdec_h264` does not.

## Recording an iPhone with a car

`tools/record-iphone.sh` (after `tools/mac-setup.sh`) records from a Mac over USB: the
iPhone's network through `rvictl` and tcpdump, and its log. Things that cost time:

- tcpdump on `rvi0` needs `-P` (pcapng), or the file cannot be read; the script passes it.
- `rvictl` needs the `rpmuxd` daemon loaded, and returns 0 even when it prints FAILED.
- PacketLogger opens on the Mac's own Bluetooth; the iPhone's is under File, New iOS Trace.
  Failing that, a sysdiagnose holds `logs/Bluetooth/bluetoothd-hci-latest.pklg`, whose
  timestamps tshark reads 3 hours early.
- With the iPhone's Bluetooth off, CarPlay goes on; with its Wi-Fi off, it ends.

## Spec reference checks

- **airplay.** The Python model in `scripts/airplay-ref/` was checked against an independent
  implementation's codecs: 14 of 14 frames agree byte for byte (control and events framing
  both ways, screen video frames, a keep-alive).
- **iap2.** `scripts/iap2-ref/refcheck` runs the cases against carjack's `iap2-proto`: 133 of
  141 agree. The 8 that differ are on purpose: the spec is stricter on short or malformed
  lengths, a wrong start, partial SYN entries and unknown SYN session types; it checksums the
  raw header bytes where the reference recomputes them from parsed fields; and the reference
  writes an id outside its table little endian. Several of carjack's "iPhone" packets fail
  their own checksums (identifiers edited); only those that verify are marked captured.
- **Blind test.** An independent agent implemented `libs/iap2` in Ruby from the spec and
  vectors alone; every case passed and it reported no ambiguities, only missing boundary
  cases, since added.

## Wired CarPlay

Research only. Over a cable the car is the USB host and the phone the device, which needs a
small board between car and laptop (README.md "Why wired is not supported yet").

- LIVI's head unit stays USB host: it asks the iPhone for USB configuration 6 and uses its NCM
  function, so the phone never switches roles. Some cars may still ask for the older role
  switch; carjack's message table has `7e00` StartUSBHostMode for it. (third party)
- A phone-side gadget may need more than a stock configfs function: catplay ships its own
  composite driver for head units with "deep USB heuristics". (third party, hypothesis)

## Android Auto

Research and a probe (`tools/aa-probe.py`), no product code. The protocol is documented in open
source, and a Linux phone side over wireless is feasible. The obstacle is the phone's TLS
certificate: most factory head units accept only the one Google's app presents, whose key
ships inside that app. Self-made certificates are reported refused on a 2024 RAV4 (Denso), a
2023 Corolla Touring Sports (Panasonic) and Stellantis NAC units, and accepted on a Mazda 3,
a VW in Brazil and a Mercedes Sprinter. (third party) Under the no-vendor-keys rule, the most
carscreen could do is let a user supply a certificate. The probe asks a car whether it accepts
a self-made one.

- Our cars: the Toyota advertises the wireless Android Auto RFCOMM service
  (`4de17a00-52cb-11e6-bdf4-0800200c9a66`); the Peugeot does not list it. (observed)
- Bluetooth: the phone connects to that service as RFCOMM client; frames are a u16 length, a
  u16 message id and protobuf (WifiStartRequest 1, WifiInfoRequest 2, WifiInfoResponse 3 with
  SSID, password, BSSID and security, versions 4 and 5, WifiConnectionStatus 6,
  WifiStartResponse 7). The car is the access point and names the TCP address and port.
- Session: the phone is the TLS 1.2 server, inside channel 0 message 3, then AUTH_COMPLETE (4)
  with status 0 or -3. Video is H.264 Baseline at 800x480, 1280x720 or 1920x1080, 30 or 60
  fps, after a video focus request, within `max_unacked`; audio is PCM16.
- Sources, read for behaviour only: prototux/AARE (GPL-3.0, phone-side app, notes on about 50
  cars), khimaros/behead (GPL-3.0, phone side in Rust, no wireless), opencardev/aasdk and
  openauto (GPL-3.0, head-unit side, the protobuf definitions), manio/aa-proxy-rs (GPL-2.0),
  nisargjhaveri/WirelessAndroidAutoDongle (MIT).

## What did not work

Ruled-out leads, so nobody repeats them.

- `Class =` in main.conf for the phone class: overridden by the hostname plugin.
- Identification before authentication on the Peugeot: ignored.
- `aa00` with an empty parameter 0: acknowledged, never answered (Peugeot).
- Two Wi-Fi connections on the built-in card: both collapse.
- Connecting to the Peugeot before its invite: the session ends after SETUP. Identity fields
  in SETUP, real Bluetooth and Wi-Fi addresses, IPv4 against IPv6, the `/info` body and the
  firewall made no difference there.
- Bluetooth audio (A2DP) for sound: the car takes the screen back.
- Keeping the screen stream open when the car takes the screen: no way back to CarPlay.
- Suspending on the reversing camera borrow and resuming without a take, or streaming
  through it: the car waits for the driver to pick CarPlay.
- `CARPLAY_SCREEN_SUSPEND=1` on the Toyota without the tunnel answers: the car drops the phone.
- The Toyota's 60 s drop and uninvited reconnects, none of which changed them: no tunnel
  (`TUNNEL=0`); our own tunnel detect; Bluetooth keep-alive acks
  (`CARPLAY_LINK_KEEPALIVE=5`); an empty message store; `4e0c` and `4e0e`, so every message it
  accepts; no audio (`AUDIO=0`); `disableBluetooth` at once or with the address in lower case;
  an iPhone's Device ID; connecting earlier (`CTRL=0`) or waiting longer for the invite
  (`INVITE_WAIT=90`); a full car restart; the uplink iPhone off the car's Wi-Fi;
  identification first; joining the car's Wi-Fi before Bluetooth (`WIFI_FIRST=1`).
- Answering Google Maps' location request again every second: it asks once per tap and ignores
  later answers (OpenStreetMap follows the car; AGENTS.md `browser/`).
- Scale 1.5 on CARPLAY-1: Hyprland makes it 1.67.
