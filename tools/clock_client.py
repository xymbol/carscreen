#!/usr/bin/python3
"""A minimal Wayland client that shows timestamp stripes (tools/stripes.py) through
waylandsink with sync off, for measuring capture latency without a browser's render pipeline.
Launch on the car output with: tools/clock-window.sh --native"""
import sys
import threading
import time
from pathlib import Path

import gi

gi.require_version("Gst", "1.0")
from gi.repository import GLib, Gst  # noqa: E402

sys.path.insert(0, str(Path(__file__).parent))
import stripes  # noqa: E402

w, h = map(int, (sys.argv[1] if len(sys.argv) > 1 else "1920x720").split("x"))  # extra args ignored
Gst.init(None)
p = Gst.parse_launch(f"appsrc name=src is-live=true format=time do-timestamp=true "
                     f"caps=video/x-raw,format=GRAY8,width={w},height={h},framerate=60/1 ! "
                     f"videoconvert ! waylandsink sync=false fullscreen=true")
src = p.get_by_name("src")
p.set_state(Gst.State.PLAYING)


def feed():
    nxt = time.monotonic()
    while True:
        src.emit("push-buffer", Gst.Buffer.new_wrapped(stripes.frame(time.time_ns() // 1_000_000, w, h)))
        nxt += 1 / 60
        time.sleep(max(0, nxt - time.monotonic()))


threading.Thread(target=feed, daemon=True).start()
GLib.MainLoop().run()
