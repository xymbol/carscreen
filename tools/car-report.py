#!/usr/bin/python3
"""Summarize car session runs and compare them.

  car-report.py <run dir>              write <run dir>/summary.json and print it as a table
  car-report.py <run dir> <run dir>... compare runs, one table row per run and bench step
  car-report.py --all                  compare every run under ~/.local/state/carscreen/car-test

A run dir is a folder from tools/car-test.sh. It reads run.json, markers.jsonl (bench steps from
tools/car-bench.sh; without it the whole session is one step), sender-stats.jsonl,
capture-stats.jsonl, metrics.jsonl and sender.log.
"""
import json
import os
import re
import statistics
import sys
from pathlib import Path

STATE = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "carscreen"

# Columns of the comparison table: (key in a step summary, header, format).
COLUMNS = [
    ("effective_fps", "eff fps", "{:.1f}"),
    ("effective_fps_p10", "eff p10", "{:.1f}"),
    ("sent_fps", "sent fps", "{:.1f}"),
    ("sent_kbps", "kbps", "{:.0f}"),
    ("write_wait_ms_per_s", "wait ms/s", "{:.1f}"),
    ("write_max_ms", "max write ms", "{:.1f}"),
    ("rtt_ms_p50", "rtt p50", "{:.1f}"),
    ("rtt_ms_p95", "rtt p95", "{:.1f}"),
    ("retransmits", "retrans", "{:.0f}"),
    ("key_frame_requests", "kf req", "{:.0f}"),
    ("capture_stalls", "stalls", "{:.0f}"),
    ("signal_dbm", "signal", "{:.0f}"),
    ("tx_retries_per_s", "retries/s", "{:.1f}"),
    ("cpu_capture_pct", "cpu cap", "{:.0f}"),
    ("cpu_sender_pct", "cpu tx", "{:.0f}"),
    ("gpu_busy_pct", "gpu", "{:.0f}"),
    ("seconds", "reconnect s", "{:.0f}"),
]


def read_jsonl(path):
    rows = []
    try:
        with open(path) as f:
            for line in f:
                line = line.strip()
                if line:
                    try:
                        rows.append(json.loads(line))
                    except json.JSONDecodeError:
                        pass
    except OSError:
        pass
    return rows


def pct(values, q):
    values = sorted(v for v in values if v is not None)
    if not values:
        return None
    k = (len(values) - 1) * q
    lo, hi = int(k), min(int(k) + 1, len(values) - 1)
    return values[lo] + (values[hi] - values[lo]) * (k - lo)


def mean(values):
    values = [v for v in values if v is not None]
    return statistics.fmean(values) if values else None


def per_second(rows, key):
    return [r[key] / r["seconds"] for r in rows if key in r and r.get("seconds")]


def steps(markers, start, end):
    """(name, start, end, extra) for each bench step, or the whole session."""
    out, open_steps = [], {}
    for m in markers:
        if m.get("event") == "start":
            open_steps[m["step"]] = m["t"]
        elif m.get("event") == "end" and m["step"] in open_steps:
            out.append((m["step"], open_steps.pop(m["step"]), m["t"], {}))
        elif m.get("event") == "result":
            out.append((m["step"], m["t"], m["t"], {k: v for k, v in m.items()
                                                    if k not in ("t", "step", "event")}))
    return out or [("session", start, end, {})]


def summarize_step(name, t0, t1, extra, video, capture, metrics):
    within = lambda rows: [r for r in rows if t0 < r["t"] <= t1 + 0.5]  # noqa: E731
    v, c, m = within(video), within(capture), within(metrics)
    c_ticks = [r for r in c if "seconds" in r]
    s = {"step": name, "duration_s": round(t1 - t0, 1), **extra}
    eff = per_second(c_ticks, "changed")
    rtts = [r["rtt_us"] / 1000 for r in v if "rtt_us" in r]
    retrans = [r["total_retrans"] for r in v if "total_retrans" in r]
    s.update({
        "effective_fps": mean(eff),
        "effective_fps_p10": pct(eff, 0.10),
        "source_fps": mean(per_second(c_ticks, "src_buffers")),
        "capture_kbps": mean([8 * x / 1000 for x in per_second(c_ticks, "bytes")]),
        "capture_stalls": sum(1 for r in c if r.get("event") == "stall"),
        "capture_starts": sum(1 for r in c if r.get("event") == "start"),
        "sent_fps": mean(per_second(v, "frames")),
        "sent_kbps": mean([8 * x / 1000 for x in per_second(v, "bytes")]),
        "key_frames": sum(r.get("key_frames", 0) for r in v),
        "key_frame_requests": sum(r.get("key_frame_requests", 0) for r in v),
        "write_wait_ms_per_s": mean([x / 1000 for x in per_second(v, "write_us_total")]),
        "write_max_ms": max((r["write_us_max"] / 1000 for r in v if "write_us_max" in r), default=None),
        "rtt_ms_p50": pct(rtts, 0.5),
        "rtt_ms_p95": pct(rtts, 0.95),
        "retransmits": (max(retrans) - min(retrans)) if retrans else None,
        "outq_kb_max": max((r["outq"] / 1024 for r in v if "outq" in r), default=None),
        "signal_dbm": mean([r.get("signal_dbm") for r in m]),
        "tx_bitrate_mbps": pct([r.get("tx_bitrate_mbps") for r in m], 0.5),
        "tx_retries_per_s": mean([r.get("tx_retries") for r in m]),
        "tx_failed": sum(r.get("tx_failed", 0) for r in m),
        "cpu_pct": mean([r.get("cpu_pct") for r in m]),
        "cpu_capture_pct": mean([r.get("cpu_capture_pct") for r in m]),
        "cpu_sender_pct": mean([r.get("cpu_sender_pct") for r in m]),
        "gpu_busy_pct": mean([r.get("gpu_busy_pct") for r in m]),
    })
    return {k: (round(val, 2) if isinstance(val, float) else val) for k, val in s.items()}


def car_facts(run):
    """Display size, max fps and model from the logs, when present."""
    facts = {}
    try:
        log = re.sub(r"\x1b\[[0-9;]*m", "", (run / "sender.log").read_text(errors="replace"))
        m = re.search(r"width=(\d+) height=(\d+)\s+display size from /info", log)
        if m:
            facts["display"] = f"{m.group(1)}x{m.group(2)}"
        m = re.search(r'"maxFPS": Integer\((\d+)\)|maxFPS[^0-9]{1,20}(\d+)', log)
        if m:
            facts["max_fps"] = int(m.group(1) or m.group(2))
    except OSError:
        pass
    try:
        m = re.search(r'"model=([^"]+)"', (run / "bonjour.txt").read_text(errors="replace"))
        if m:
            facts["model"] = m.group(1)
    except OSError:
        pass
    return facts


def summarize(run):
    run = Path(run)
    info = {}
    try:
        info = json.loads((run / "run.json").read_text())
    except (OSError, json.JSONDecodeError):
        pass
    video = [r for r in read_jsonl(run / "sender-stats.jsonl") if r.get("kind") == "video"]
    capture = read_jsonl(run / "capture-stats.jsonl")
    metrics = read_jsonl(run / "metrics.jsonl")
    markers = read_jsonl(run / "markers.jsonl")
    times = [r["t"] for r in video + capture]
    start, end = (min(times), max(times)) if times else (0, 0)
    summary = {
        "run": run.name,
        **{k: info.get(k) for k in ("label", "car_name", "commit", "settings")},
        **car_facts(run),
        "steps": [summarize_step(n, a, b, x, video, capture, metrics)
                  for n, a, b, x in steps(markers, start, end)],
    }
    (run / "summary.json").write_text(json.dumps(summary, indent=1))
    return summary


def table(summaries):
    header = ["run", "car", "step"] + [h for _, h, _ in COLUMNS]
    lines = ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
    for s in summaries:
        car = s.get("car_name") or s.get("model") or ""
        name = s.get("label") or s["run"]
        for st in s["steps"]:
            cells = [name, car, st["step"]]
            for key, _, fmt in COLUMNS:
                val = st.get(key)
                cells.append(fmt.format(val) if isinstance(val, (int, float)) else "")
            lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__.strip())
        return 1
    if args == ["--all"]:
        args = sorted(str(p) for p in (STATE / "car-test").glob("*/") if (p / "sender-stats.jsonl").exists())
    summaries = [summarize(a) for a in args]
    for s in summaries:
        facts = ", ".join(f"{k} {s[k]}" for k in ("car_name", "model", "display", "max_fps", "commit") if s.get(k))
        print(f"{s.get('label') or s['run']}: {facts}")
    print()
    print(table(summaries))
    return 0


if __name__ == "__main__":
    sys.exit(main())
