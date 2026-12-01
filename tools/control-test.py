#!/usr/bin/python3
"""Runs libs/control/tests.yaml against a control server.

    tools/control-test.py                  against tools/control-stub.py
    tools/control-test.py --server CMD     against another server; CMD gets --socket <path>
                                           and --given <json>, takes `daemon` steps as JSON
                                           lines on stdin and prints "ready" once listening

Prints one line per failing case and a total; exits 1 if any failed.
"""

import argparse
import json
import os
import select
import shlex
import socket
import subprocess
import sys
import tempfile
import time

import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
TESTS = os.path.join(HERE, "..", "libs", "control", "tests.yaml")
QUIET = 0.05
TIMEOUT = 2.0


def matches(want, got):
    if isinstance(want, dict):
        return isinstance(got, dict) and all(
            k == "t" or (k in got and matches(v, got[k])) for k, v in want.items())
    if isinstance(want, list):
        return isinstance(got, list) and len(want) == len(got) and all(
            matches(w, g) for w, g in zip(want, got))
    if isinstance(want, float) or isinstance(got, float):
        return isinstance(got, (int, float)) and not isinstance(got, bool) and abs(want - got) < 1e-6
    return want == got and type(want) is type(got)


class Client:
    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(path)
        self.buf = b""
        self.lines = []

    def pump(self):
        try:
            data = self.sock.recv(65536)
        except OSError:
            data = b""
        if not data:
            return False
        self.buf += data
        while b"\n" in self.buf:
            line, self.buf = self.buf.split(b"\n", 1)
            self.lines.append(json.loads(line))
        return True

    def take(self):
        out, self.lines = self.lines, []
        return out


class Server:
    def __init__(self, cmd, given):
        self.dir = tempfile.mkdtemp(prefix="control-test-")
        self.path = os.path.join(self.dir, "control.sock")
        argv = cmd + ["--socket", self.path, "--given", json.dumps(given)]
        self.proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, text=True)
        if self.proc.stdout.readline().strip() != "ready":
            raise RuntimeError(f"server did not start: {argv}")

    def daemon(self, event):
        self.proc.stdin.write(json.dumps(event) + "\n")
        self.proc.stdin.flush()

    def stop(self):
        self.proc.kill()
        self.proc.wait()
        if os.path.exists(self.path):
            os.unlink(self.path)
        os.rmdir(self.dir)


def drain(clients, wanted):
    """Read until every client has its wanted count, then until all are quiet."""
    deadline = time.monotonic() + TIMEOUT
    while time.monotonic() < deadline:
        short = any(len(c.lines) < wanted.get(n, 0) for n, c in clients.items())
        ready, _, _ = select.select([c.sock for c in clients.values()], [], [],
                                    0.2 if short else QUIET)
        if not ready and not short:
            return
        for c in clients.values():
            if c.sock in ready:
                c.pump()


def run_exchange(cmd, case):
    server = Server(cmd, case.get("given", {}))
    clients = {}
    try:
        for i, step in enumerate(case["steps"], 1):
            name = step.get("client", "a")
            if step.get("connect"):
                clients[name] = Client(server.path)
            elif step.get("close"):
                clients.pop(name).sock.close()
            elif "send" in step:
                clients[name].sock.sendall((json.dumps(step["send"]) + "\n").encode())
            elif "send_raw" in step:
                clients[name].sock.sendall(step["send_raw"].encode())
            elif "daemon" in step:
                server.daemon(step["daemon"])
            wanted = {}
            if "expect" in step:
                wanted[name] = len(step["expect"])
            for other in clients:
                if other != name and "expect_others" in step:
                    wanted[other] = len(step["expect_others"])
            drain(clients, wanted)
            for other, c in clients.items():
                got = c.take()
                want = step.get("expect") if other == name else step.get("expect_others")
                if want is not None and not matches(want, got):
                    return f"step {i} ({other}): wanted {json.dumps(want)}\n    got {json.dumps(got)}"
        return None
    finally:
        for c in clients.values():
            c.sock.close()
        server.stop()


def run_permission(cmd, case):
    server = Server(cmd, {})
    try:
        c = Client(server.path)
        for req in ({"cmd": "hello", "id": 1, "client": "t", "role": case["role"]},
                    {"cmd": case["cmd"], "id": 2}):
            c.sock.sendall((json.dumps(req) + "\n").encode())
        reply = None
        deadline = time.monotonic() + TIMEOUT
        while reply is None and time.monotonic() < deadline:
            select.select([c.sock], [], [], 0.2)
            c.pump()
            reply = next((m for m in c.lines if m.get("event") == "reply" and m.get("id") == 2), None)
        c.sock.close()
        if reply is None:
            return "no reply"
        forbidden = (reply.get("error") or {}).get("code") == "forbidden"
        if forbidden == case["allowed"]:
            return f"wanted allowed={case['allowed']}, got {json.dumps(reply)}"
        return None
    finally:
        server.stop()


def run_feature_active(cmd, case):
    steps = []
    for n in range(case["holds"]):
        steps += [{"client": f"h{n}", "connect": True},
                  {"client": f"h{n}", "send": {"cmd": "hold", "feature": "location"}}]
    steps += [{"client": "check", "connect": True,
               "expect": [{"event": "hello"},
                          {"event": "state", "features": {"location": {"active": case["active"]}}}]}]
    return run_exchange(cmd, {"given": {"features": {"location": {"setting": case["setting"]}}},
                              "steps": steps})


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--server", default=shlex.join([sys.executable, os.path.join(HERE, "control-stub.py")]))
    ap.add_argument("--tests", default=TESTS)
    args = ap.parse_args()
    cmd = shlex.split(args.server)
    tests = yaml.safe_load(open(args.tests))
    cases = [(f"permissions: {c['role']} {c['cmd']}", run_permission, c) for c in tests["permissions"]]
    cases += [(f"feature_active: {c['setting']} with {c['holds']} holds", run_feature_active, c)
              for c in tests["feature_active"]]
    cases += [(f"exchanges: {c['name']}", run_exchange, c) for c in tests["exchanges"]]
    failed = 0
    for label, fn, case in cases:
        problem = fn(cmd, case)
        if problem:
            failed += 1
            print(f"FAIL {label}\n    {problem}")
    print(f"{len(cases) - failed}/{len(cases)} passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
