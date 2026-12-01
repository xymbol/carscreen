#!/usr/bin/python3
"""Encode a video source as H.264 and send it over RTP/UDP to tools/latency_rx.py.

Sources:
  test    timestamp stripes generated here (measures encode, network and decode only)
  portal  a Hyprland output through xdg-desktop-portal ScreenCast. The first run shows the
          normal picker; pick the car output. The restore token is kept so later runs reuse
          that choice without asking.

Every exchange starts here: the receiver only replies (both machines run a firewall that
drops unsolicited inbound UDP). Every 2 s this sends clock pings so the receiver can
correct for the clock offset between the machines.

Run with the system Python: /usr/bin/python3 tools/stream_tx.py --source test
"""
import argparse
import os
import socket
import sys
import threading
import time
from pathlib import Path

import gi

gi.require_version("Gst", "1.0")
gi.require_version("GstApp", "1.0")
from gi.repository import Gio, GLib, Gst  # noqa: E402

sys.path.insert(0, str(Path(__file__).parent))
import stripes  # noqa: E402

STATE = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "carscreen"
TOKEN_FILE = STATE / "portal-restore-token"

ENCODERS = {
    "vulkan": "video/x-raw,format=NV12 ! vulkanupload ! vulkanh264enc b-frames=0 idr-period={gop} "
              "bitrate={kbps} rate-control=cbr",
    "va": "video/x-raw,format=NV12 ! vah264enc b-frames=0 key-int-max={gop} bitrate={kbps} "
          "rate-control=cbr target-usage=7",
    "x264": "video/x-raw,format=I420 ! x264enc tune=zerolatency speed-preset=ultrafast "
            "key-int-max={gop} bitrate={kbps}",
}


def ms_now():
    return time.time_ns() // 1_000_000


class Control:
    """Clock-offset pings to the receiver's control port."""

    def __init__(self, host, port):
        self.addr = (host, port)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.settimeout(0.5)

    def ping(self):
        t1 = time.time_ns()
        self.sock.sendto(f"P {t1}".encode(), self.addr)
        try:
            data, _ = self.sock.recvfrom(256)
        except socket.timeout:
            return None
        t4 = time.time_ns()
        kind, echoed, t_rx = data.decode().split()
        if kind != "Q" or int(echoed) != t1:
            return None
        return t4 - t1, int(t_rx) - (t1 + t4) // 2  # rtt, receiver clock minus ours

    def run(self, window_s=60):
        # Wi-Fi RTT jitters by tens of ms, so trust the lowest-RTT ping of the last minute:
        # its offset error is at most half that RTT. The clocks drift far slower than that.
        recent = []
        while True:
            for _ in range(5):
                r = self.ping()
                if r:
                    recent.append((time.monotonic(), *r))
                time.sleep(0.05)
            recent = [x for x in recent if x[0] > time.monotonic() - window_s]
            if recent:
                _, rtt, offset = min(recent, key=lambda x: x[1])
                self.sock.sendto(f"OFF {offset / 1e6:.3f} {rtt / 1e6:.3f}".encode(), self.addr)
            time.sleep(1)


def portal_stream(expect_size):
    """Return (pipewire fd, node id) for one monitor chosen through the ScreenCast portal."""
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    sender = bus.get_unique_name()[1:].replace(".", "_")
    loop = GLib.MainLoop()
    counter = [0]

    def request(method, args_builder):
        counter[0] += 1
        token = f"carplay{os.getpid()}_{counter[0]}"
        path = f"/org/freedesktop/portal/desktop/request/{sender}/{token}"
        result = {}

        def on_response(_c, _s, _p, _i, _sig, params):
            code, results = params.unpack()
            result["code"], result["results"] = code, results
            loop.quit()

        sub = bus.signal_subscribe("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request",
                                   "Response", path, None, Gio.DBusSignalFlags.NO_MATCH_RULE,
                                   on_response)
        bus.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
                      "org.freedesktop.portal.ScreenCast", method, args_builder(token), None,
                      Gio.DBusCallFlags.NONE, -1, None)
        loop.run()
        bus.signal_unsubscribe(sub)
        if result["code"] != 0:
            sys.exit(f"portal {method} failed or was cancelled (code {result['code']})")
        return result["results"]

    session = request("CreateSession", lambda t: GLib.Variant("(a{sv})", ({
        "handle_token": GLib.Variant("s", t),
        "session_handle_token": GLib.Variant("s", t + "s")},)))["session_handle"]

    options = {
        "types": GLib.Variant("u", 1),          # monitors only
        "multiple": GLib.Variant("b", False),
        "cursor_mode": GLib.Variant("u", 2),    # cursor drawn into the frames
        "persist_mode": GLib.Variant("u", 2),   # keep the choice until revoked
    }
    if TOKEN_FILE.exists():
        options["restore_token"] = GLib.Variant("s", TOKEN_FILE.read_text().strip())
    request("SelectSources", lambda t: GLib.Variant("(oa{sv})", (session, {
        **options, "handle_token": GLib.Variant("s", t)})))

    started = request("Start", lambda t: GLib.Variant("(osa{sv})", (session, "", {
        "handle_token": GLib.Variant("s", t)})))
    if "restore_token" in started:
        STATE.mkdir(parents=True, exist_ok=True)
        TOKEN_FILE.write_text(started["restore_token"])
    (node, props), = started["streams"]
    size = tuple(props.get("size", (0, 0)))
    print(f"portal: node {node}, size {size[0]}x{size[1]}, position {props.get('position')}")
    if expect_size and size != expect_size:
        sys.exit(f"portal picked a {size[0]}x{size[1]} output, expected {expect_size[0]}x"
                 f"{expect_size[1]}; delete {TOKEN_FILE} and pick the car output")

    reply, fds = bus.call_with_unix_fd_list_sync(
        "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast", "OpenPipeWireRemote",
        GLib.Variant("(oa{sv})", (session, {})), None, Gio.DBusCallFlags.NONE, -1, None, None)
    fd = fds.get(reply.unpack()[0])
    return fd, node, bus  # keep the bus alive: closing it ends the session


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--source", choices=["test", "portal"], default="test")
    ap.add_argument("--size", default="1920x720")
    ap.add_argument("--fps", type=int, default=60)
    ap.add_argument("--encoder", choices=ENCODERS, default="vulkan")
    ap.add_argument("--kbps", type=int, default=8000)
    ap.add_argument("--host", required=True, help="the receiver's address")
    ap.add_argument("--port", type=int, default=5600)
    ap.add_argument("--seconds", type=float, default=0, help="stop after this long (0: run)")
    args = ap.parse_args()
    width, height = map(int, args.size.split("x"))

    Gst.init(None)
    enc = ENCODERS[args.encoder].format(gop=args.fps, kbps=args.kbps)
    sink = (f"h264parse config-interval=-1 ! rtph264pay pt=96 mtu=1200 config-interval=-1 ! "
            f"udpsink host={args.host} port={args.port} sync=false async=false")

    keep = None
    if args.source == "test":
        src = (f"appsrc name=src is-live=true format=time do-timestamp=true "
               f"caps=video/x-raw,format=GRAY8,width={width},height={height},framerate={args.fps}/1")
    else:
        fd, node, keep = portal_stream((width, height))
        src = f"pipewiresrc fd={fd} path={node} do-timestamp=true keepalive-time=100"
    pipeline = Gst.parse_launch(f"{src} ! queue max-size-buffers=1 leaky=downstream ! "
                                f"videoconvert ! {enc} ! {sink}")
    pipeline.set_state(Gst.State.PLAYING)

    threading.Thread(target=Control(args.host, args.port + 1).run, daemon=True).start()

    if args.source == "test":
        appsrc = pipeline.get_by_name("src")

        def feed():
            period = 1 / args.fps
            nxt = time.monotonic()
            while True:
                buf = Gst.Buffer.new_wrapped(stripes.frame(ms_now(), width, height))
                appsrc.emit("push-buffer", buf)
                nxt += period
                time.sleep(max(0, nxt - time.monotonic()))

        threading.Thread(target=feed, daemon=True).start()

    print(f"streaming {args.source} {width}x{height}@{args.fps} via {args.encoder} "
          f"to {args.host}:{args.port}")
    loop = GLib.MainLoop()
    bus = pipeline.get_bus()
    bus.add_signal_watch()
    bus.connect("message::error", lambda _b, m: (print(m.parse_error()), loop.quit()))
    if args.seconds:
        GLib.timeout_add(int(args.seconds * 1000), loop.quit)
    try:
        loop.run()
    except KeyboardInterrupt:
        pass
    pipeline.set_state(Gst.State.NULL)
    del keep


if __name__ == "__main__":
    main()
