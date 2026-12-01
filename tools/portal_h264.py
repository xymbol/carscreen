#!/usr/bin/python3
"""Capture the CARPLAY-1 headless output through the ScreenCast portal and write H.264 Annex B
to stdout, one access unit per delimiter, for `carplay-sender --video-cmd`.

Uses the restore token from tools/stream_tx.py, so after the one-time pick no picker appears.
Logs go to stderr. Usage: /usr/bin/python3 tools/portal_h264.py [WxH] [kbps]

Environment:
  CARSCREEN_STATS=<file>         append one JSON line per second: source buffers, frames sent to
                                 the encoder, frames whose picture changed (the effective frame
                                 rate), encoded bytes and key frames
  CARSCREEN_CAPTURE_SOURCE=test  a moving test pattern instead of the portal (bench runs: no
                                 picker, no Hyprland needed)
"""
import json
import os
import sys
import time
import zlib
from pathlib import Path

import gi

gi.require_version("Gst", "1.0")
from gi.repository import GLib, Gst  # noqa: E402

sys.path.insert(0, str(Path(__file__).parent))

FPS = 30


def encoder(width, height, kbps):
    """VA-API where available (the laptop), else Vulkan (for machines without gst-plugin-va)."""
    caps = f"video/x-raw,format=NV12,width={width},height={height},pixel-aspect-ratio=1/1"
    if Gst.ElementFactory.find("vah264enc"):
        return (f"{caps} ! identity name=enc ! vah264enc aud=true b-frames=0 key-int-max={FPS} "
                f"bitrate={kbps} rate-control=cbr target-usage=7")
    return (f"{caps} ! identity name=enc ! vulkanupload ! vulkanh264enc aud=true b-frames=0 "
            f"idr-period={FPS} bitrate={kbps} rate-control=cbr")


class Stats:
    """Per-second counters, written as JSON lines when CARSCREEN_STATS is set."""

    def __init__(self, path, width, height, source):
        self.file = open(path, "a", buffering=1) if path else None
        self.width, self.height = width, height
        self.last_crc = None
        self.reset()
        self.write({"event": "start", "source": source, "size": f"{width}x{height}", "fps": FPS})

    def reset(self):
        self.src = self.frames = self.changed = self.bytes = self.key_frames = 0
        self.started = time.monotonic()

    def write(self, extra):
        if self.file:
            self.file.write(json.dumps({"t": round(time.time(), 3), "kind": "capture", **extra}) + "\n")

    def on_src(self):
        self.src += 1

    def on_raw(self, _pad, info):
        # Frames reaching the encoder (30 per second after videorate). A frame counts as changed
        # when its luma plane differs from the previous one; repeats of a still picture do not.
        self.frames += 1
        buf = info.get_buffer()
        ok, mapped = buf.map(Gst.MapFlags.READ)
        if ok:
            try:
                crc = zlib.crc32(mapped.data[: self.width * self.height])
            finally:
                buf.unmap(mapped)
            if crc != self.last_crc:
                self.changed += 1
            self.last_crc = crc
        return Gst.PadProbeReturn.OK

    def on_encoded(self, _pad, info):
        buf = info.get_buffer()
        self.bytes += buf.get_size()
        if not buf.has_flags(Gst.BufferFlags.DELTA_UNIT):
            self.key_frames += 1
        return Gst.PadProbeReturn.OK

    def tick(self):
        seconds = time.monotonic() - self.started
        self.write({"seconds": round(seconds, 3), "src_buffers": self.src, "frames": self.frames,
                    "changed": self.changed, "bytes": self.bytes, "key_frames": self.key_frames})
        self.reset()
        return True


def main():
    size = sys.argv[1] if len(sys.argv) > 1 else "800x480"
    kbps = int(sys.argv[2]) if len(sys.argv) > 2 else 6000
    width, height = map(int, size.split("x"))
    test = os.environ.get("CARSCREEN_CAPTURE_SOURCE") == "test"
    Gst.init(None)
    keep = None
    if test:
        source = "videotestsrc name=src is-live=true pattern=ball ! video/x-raw,framerate=60/1"
    else:
        from stream_tx import portal_stream
        # portal_stream prints to stdout; keep stdout for video only.
        real_stdout = os.dup(1)
        os.dup2(2, 1)
        fd, node, keep = portal_stream((width, height))
        os.dup2(real_stdout, 1)
        source = f"pipewiresrc name=src fd={fd} path={node} do-timestamp=true keepalive-time=100"
    pipeline = Gst.parse_launch(
        f"{source} ! "
        # Constant 30 fps (repeating unchanged frames) with a key frame every second, so a head
        # unit that asks for a key frame gets one soon even on a static screen.
        f"videorate ! video/x-raw,framerate={FPS}/1 ! "
        f"queue max-size-buffers=1 leaky=downstream ! videoconvert ! videoscale ! "
        # Scale to the car size, so a monitor reset (a theme switch runs hyprctl reload) does not
        # stall caps negotiation.
        f"{encoder(width, height, kbps)} ! "
        f"h264parse name=parse ! video/x-h264,stream-format=byte-stream,alignment=au ! "
        f"fdsink fd=1 sync=false")
    stats = Stats(os.environ.get("CARSCREEN_STATS"), width, height, "test" if test else "portal")
    pipeline.get_by_name("enc").get_static_pad("sink").add_probe(Gst.PadProbeType.BUFFER, stats.on_raw)
    pipeline.get_by_name("parse").get_static_pad("src").add_probe(Gst.PadProbeType.BUFFER, stats.on_encoded)
    # pipewiresrc repeats the last frame every 100 ms, so a gap of seconds means the capture
    # stalled (the monitor was reconfigured). Exit 3 and let tools/car-video.sh start a new one.
    last = [GLib.get_monotonic_time()]

    def seen(_pad, _info):
        last[0] = GLib.get_monotonic_time()
        stats.on_src()
        return Gst.PadProbeReturn.OK

    pipeline.get_by_name("src").get_static_pad("src").add_probe(Gst.PadProbeType.BUFFER, seen)
    stalled = [False]

    def watchdog():
        if GLib.get_monotonic_time() - last[0] > 3_000_000:
            print("portal_h264: capture stalled, exiting for a restart", file=sys.stderr)
            stats.write({"event": "stall"})
            stalled[0] = True
            loop.quit()
            return False
        return True

    pipeline.set_state(Gst.State.PLAYING)
    print(f"portal_h264: {width}x{height} at {kbps} kbps to stdout", file=sys.stderr)
    loop = GLib.MainLoop()
    GLib.timeout_add(1000, watchdog)
    GLib.timeout_add(1000, stats.tick)
    bus = pipeline.get_bus()
    bus.add_signal_watch()
    bus.connect("message::error", lambda _b, m: (print(m.parse_error(), file=sys.stderr), loop.quit()))
    try:
        loop.run()
    except KeyboardInterrupt:
        pass
    pipeline.set_state(Gst.State.NULL)
    del keep
    return 3 if stalled[0] else 0


if __name__ == "__main__":
    sys.exit(main())
