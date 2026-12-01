"""Generate libs/session/tests.yaml: SRP, timing, media clock, audio setup and modes vectors.

The modes model follows the rules in SPEC.md "Modes", which restate in our own words what
catplay's resource manager does (read for behaviour).

Spec-side tooling. Run from a scratch directory:
  uv run --no-project --with pyyaml python -I gen_tests.py
"""
import hashlib
import copy
import struct

import yaml

N = int(
    "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DD"
    "EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED"
    "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F"
    "83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3B"
    "E39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA0510"
    "15728E5A8AAAC42DAD33170D04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7DB3970F85A6E1E4C7"
    "ABF5AE8CDB0933D71E8C94E04A25619DCEE3D2261AD2EE6BF12FFA06D98A0864D87602733EC86A64521F2B18177B200C"
    "BBE117577A615D6C770988C0BAD946E208E24FA074E5AB3143DB5BFCE0FD108E4B82D120A93AD2CAFFFFFFFFFFFFFFFF", 16)
G = 5
NLEN = 384


def b(n):
    return n.to_bytes((n.bit_length() + 7) // 8 or 1, "big")


def H(*parts):
    h = hashlib.sha512()
    for p in parts:
        h.update(p)
    return h.digest()


def hi(*parts):
    return int.from_bytes(H(*parts), "big")


def srp_client(inp):
    salt, a, B = bytes.fromhex(inp["salt"]), int(inp["a"], 16), int(inp["b_pub"], 16)
    user, pw = inp.get("username", "Pair-Setup").encode(), inp["password"].encode()
    if B % N == 0:
        raise ValueError("B")
    A = pow(G, a, N)
    k = hi(b(N), G.to_bytes(NLEN, "big"))
    x = hi(salt, H(user, b":", pw))
    u = hi(b(A), b(B))
    S = pow((B - k * pow(G, x, N)) % N, a + u * x, N)
    K = H(b(S))
    hng = bytes(p ^ q for p, q in zip(H(b(N)), H(b(G))))
    M1 = H(hng, H(user), salt, b(A), b(B), K)
    M2 = H(b(A), M1, K)
    return {"a_pub": b(A).hex(), "session_key": K.hex(), "client_proof": M1.hex(), "server_proof": M2.hex()}


def srp_server_pub(salt, pw, bpriv, user=b"Pair-Setup"):
    k = hi(b(N), G.to_bytes(NLEN, "big"))
    x = hi(salt, H(user, b":", pw))
    v = pow(G, x, N)
    return (k * v + pow(G, bpriv, N)) % N


NTP_UNIX = 2208988800


def timing_response(inp):
    req, now = bytes.fromhex(inp["request"]), inp["now"]
    if len(req) != 32 or req[0] >> 6 != 2 or req[1] != 0xD2 or struct.unpack(">H", req[2:4])[0] != 7:
        raise ValueError("bad request")
    t3 = req[24:32]
    return (bytes([0x80, 0xD3]) + struct.pack(">HI", 7, 0) + t3 + struct.pack(">QQ", now, now)).hex()


def ntp_from_nanos(ns):
    if ns < 0:
        raise ValueError("negative")
    secs, frac = divmod(ns, 1_000_000_000)
    return ((secs & 0xFFFFFFFF) << 32) | ((frac << 32) // 1_000_000_000)


def media_times(ns):
    if ns < 0:
        raise ValueError("negative")
    return {"frame": ntp_from_nanos(ns), "timing": ntp_from_nanos(ns + NTP_UNIX * 1_000_000_000)}


# --- Audio setup ------------------------------------------------------------------------------

def choose_audio_format(inp):
    for entry in inp["audio_formats"]:
        if entry.get("type") == inp["stream_type"] and entry.get("audioType") == inp["audio_type"]:
            offered = entry.get("audioOutputFormats", 0)
            for bit in inp["supported"]:
                if offered & bit:
                    return bit
            return None
    return None


def audio_setup(inp):
    sid = inp["stream_connection_id"]
    if not 1 <= sid < 2**63:
        raise ValueError("stream id")
    fmt = inp["audio_format"]
    if fmt <= 0 or fmt & (fmt - 1):
        raise ValueError("format")
    if not 1 <= inp["control_port"] <= 65535:
        raise ValueError("port")
    return {"streams": [{
        "type": inp.get("stream_type", 100),
        "streamConnectionID": sid,
        "audioType": inp.get("audio_type", "media"),
        "audioFormat": fmt,
        "audioLatencyMs": inp.get("latency_ms", 75),
        "controlPort": inp["control_port"],
        "input": False,
        "supportsHighAccuracyTimestamps": True,
        "supportsRTPPacketRedundancy": False,
    }]}


# --- Modes ------------------------------------------------------------------------------------
# A resource is {user, owner, take_constraint, borrow_constraint, unborrow_constraint, borrows}.
# user and owner are entities: 0 none, 1 controller (phone), 2 accessory (car). Unclaimed is
# user 0, owner 0. A constraint is met by a priority at least as large, and 1000 (never) by none.

ANY = 100
RES = {1: "screen", 2: "audio"}


def res(user, owner, take=ANY, borrow=ANY, unborrow=ANY, borrows=0):
    return {"user": user, "owner": owner, "take_constraint": take, "borrow_constraint": borrow,
            "unborrow_constraint": unborrow, "borrows": borrows}


def meets(priority, constraint):
    return constraint < 1000 and priority >= constraint


def fresh_state():
    return {"screen": res(1, 1), "audio": res(1, 1), "phone_call": 0, "turn_by_turn": 0,
            "speech": {"entity": 0, "mode": -1}}


def speech_from(mode):
    return {"entity": 2 if mode in (1, 2) else 0, "mode": mode if mode in (1, 2) else -1}


def modes_from_info(m):
    st = fresh_state()
    for e in m.get("initialPermanentEntity", []):
        key = RES[e["resourceID"]]
        if e.get("permanentEntity") == 1:
            st[key] = res(1, 1)
        elif e.get("permanentEntity") == 2:
            st[key] = res(2, 2, e.get("takeConstraint", ANY), e.get("borrowConstraint", ANY))
    for r in m.get("resources", []):
        key, t = RES[r["resourceID"]], r["transferType"]
        if t == 1:
            st[key] = res(2, 2, r.get("takeConstraint", ANY), r.get("borrowConstraint", ANY))
        elif t == 3 and st[key]["owner"] in (0, 1):
            st[key] = res(2, 1, unborrow=r.get("unborrowConstraint", ANY), borrows=1)
    for a in m.get("appStates", []):
        i = a["appStateID"]
        if i == 1:
            st["speech"] = speech_from(a.get("speechMode", -1))
        elif i == 2:
            st["phone_call"] = 2 if a.get("state", False) else 0
        elif i == 3:
            st["turn_by_turn"] = 2 if a.get("state", False) else 0
    return st


def _take(r, actor, req):
    if not all(k in req for k in ("transferPriority", "takeConstraint", "borrowConstraint")):
        return None
    other = 3 - actor
    p = req["transferPriority"]
    if (r["user"], r["owner"]) == (actor, actor):
        pass
    elif (r["user"], r["owner"]) == (other, actor):
        if not meets(p, r["unborrow_constraint"]):
            return None
    elif not meets(p, r["take_constraint"]):
        return None
    return res(actor, actor, req["takeConstraint"], req["borrowConstraint"])


def _bare(req):
    return not any(k in req for k in ("transferPriority", "takeConstraint", "borrowConstraint", "unborrowConstraint"))


def _untake(r, actor, req):
    if not _bare(req):
        return None
    return res(0, 0) if r["owner"] == actor else r


def _borrow(r, actor, req):
    if "transferPriority" not in req or "unborrowConstraint" not in req:
        return None
    if "takeConstraint" in req or "borrowConstraint" in req:
        return None
    other = 3 - actor
    pair = (r["user"], r["owner"])
    if pair == (actor, other):
        return dict(r, borrows=r["borrows"] + 1)
    if pair in ((actor, actor), (other, actor)):
        return None
    if not meets(req["transferPriority"], r["borrow_constraint"]):
        return None
    return dict(r, user=actor, owner=other, unborrow_constraint=req["unborrowConstraint"], borrows=1)


def _unborrow(r, actor, req):
    if not _bare(req):
        return None
    other = 3 - actor
    pair = (r["user"], r["owner"])
    if pair == (actor, other):
        if r["borrows"] > 1:
            return dict(r, borrows=r["borrows"] - 1)
        return dict(r, user=other, unborrow_constraint=ANY, borrows=0)
    if pair == (other, actor):
        return None
    return r


OPS = {1: _take, 2: _untake, 3: _borrow, 4: _unborrow}


def _app_state(st, a, actor):
    i = a.get("appStateID")
    if i == 1:
        if "speechMode" not in a:
            return False
        st["speech"] = speech_from(a["speechMode"]) if actor == 2 else st["speech"]
    elif i in (2, 3):
        if "state" not in a:
            return False
        key = "phone_call" if i == 2 else "turn_by_turn"
        if a["state"]:
            if i == 2 and st[key] == 3 - actor:
                return False
            st[key] = actor
        elif st[key] == actor:
            st[key] = 0
    else:
        return False
    return True


def modes_apply(inp):
    st = copy.deepcopy(inp["state"])
    actor = {"accessory": 2, "controller": 1}[inp["from"]]
    req = inp["request"]
    for a in req.get("appStates", []):
        if not _app_state(st, a, actor):
            return {"accepted": False, "state": inp["state"]}
    for r in req.get("resources", []):
        key = RES.get(r.get("resourceID"))
        op = OPS.get(r.get("transferType"))
        if key is None or op is None:
            return {"accepted": False, "state": inp["state"]}
        new = op(st[key], actor, r)
        if new is None:
            return {"accepted": False, "state": inp["state"]}
        st[key] = new
    return {"accepted": True, "state": st}


def modes_changed(st):
    def pair(r):
        return (1, 1) if (r["user"], r["owner"]) == (0, 0) else (r["user"], r["owner"])
    resources = []
    for rid in (1, 2):
        u, o = pair(st[RES[rid]])
        resources.append({"resourceID": rid, "entity": u, "permanentEntity": o})
    return {"resources": resources, "appStates": [
        {"appStateID": 2, "entity": st["phone_call"]},
        {"appStateID": 3, "entity": st["turn_by_turn"]},
        {"appStateID": 1, "entity": st["speech"]["entity"], "speechMode": st["speech"]["mode"]}]}


PHONE_TAKE_SCREEN = {"resources": [{"resourceID": 1, "transferType": 1, "transferPriority": 500,
                                    "takeConstraint": ANY, "borrowConstraint": ANY}]}
PHONE_TAKE_AUDIO = {"resources": [{"resourceID": 2, "transferType": 1, "transferPriority": 500,
                                   "takeConstraint": ANY, "borrowConstraint": ANY}]}


def modes_scenario(inp):
    st = modes_from_info(inp["info_modes"])
    out = []
    for step in inp["steps"]:
        ev = step["event"]
        if ev == "changeModes":
            r = modes_apply({"state": st, "from": "accessory", "request": step["request"]})
            st = r["state"]
            reply = {"status": 0, "params": modes_changed(st)} if r["accepted"] else {"status": 1}
            out.append({"reply": reply, "send": None})
        elif ev in ("requestUI", "start", "audio"):
            reqs = {"requestUI": [PHONE_TAKE_SCREEN], "start": [PHONE_TAKE_SCREEN], "audio": [PHONE_TAKE_AUDIO]}[ev]
            sent = False
            for q in reqs:
                r = modes_apply({"state": st, "from": "controller", "request": q})
                st = r["state"]
                sent = sent or r["accepted"]
            out.append({"reply": None, "send": modes_changed(st) if sent else None})
        else:
            raise ValueError("event")
    return out


T = {k: [] for k in ("srp_client", "timing_response", "ntp_from_nanos", "media_times", "choose_audio_format",
                     "audio_setup", "modes_from_info", "modes_apply", "modes_changed", "modes_scenario")}


def ok(fn, name, inp, f):
    T[fn].append({"name": name, "input": inp, "output": f(inp)})


def err(fn, name, inp, f):
    try:
        f(inp)
    except ValueError:
        T[fn].append({"name": name, "input": inp, "error": True})
        return
    raise AssertionError(name)


salt = bytes(range(16))
for name, apriv, bpriv, pw in (("pin 3939", "11" * 64, 0x22 * 7 + 12345, "3939"),
                                ("pin 3939, other keys", "a5" * 32, 0xDEADBEEF << 400, "3939"),
                                ("other password", "01" + "00" * 63, 999, "1234")):
    B = srp_server_pub(salt, pw.encode(), bpriv)
    ok("srp_client", name, {"salt": salt.hex(), "a": apriv, "b_pub": b(B).hex(), "password": pw}, srp_client)
err("srp_client", "B equal to N is rejected", {"salt": salt.hex(), "a": "11" * 64, "b_pub": b(N).hex(), "password": "3939"}, srp_client)

req = (bytes([0x80, 0xD2]) + struct.pack(">HI", 7, 0) + b"\0" * 16 + struct.pack(">Q", 0x83AA7E80_12345678)).hex()
ok("timing_response", "echo t3 as t1, now as t2 and t3", {"request": req, "now": 0x83AA7E81_80000000}, timing_response)
err("timing_response", "wrong packet type", {"request": "80d3" + req[4:], "now": 0}, timing_response)
err("timing_response", "short packet", {"request": req[:-2], "now": 0}, timing_response)
err("timing_response", "wrong length field", {"request": req[:4] + "0008" + req[8:], "now": 0}, timing_response)
ok("ntp_from_nanos", "zero", 0, ntp_from_nanos)
ok("ntp_from_nanos", "one and a half seconds", 1_500_000_000, ntp_from_nanos)
ok("ntp_from_nanos", "unix epoch on the NTP scale", NTP_UNIX * 1_000_000_000, ntp_from_nanos)
ok("ntp_from_nanos", "one nanosecond rounds down", 1, ntp_from_nanos)
err("ntp_from_nanos", "negative", -1, ntp_from_nanos)

ok("media_times", "start of the media clock", 0, media_times)
ok("media_times", "frame timestamp is one epoch below the timing reply", 944789_370_000_000, media_times)
err("media_times", "negative", -1, media_times)

PEUGEOT_FORMATS = [
    {"audioInputFormats": 84, "audioOutputFormats": 32852, "audioType": "compatibility", "type": 100},
    {"audioOutputFormats": 16384, "audioType": "compatibility", "type": 101},
    {"audioInputFormats": 805306448, "audioOutputFormats": 805306448, "audioType": "default", "type": 100},
    {"audioOutputFormats": 1073758208, "audioType": "default", "type": 101},
    {"audioOutputFormats": 32768, "audioType": "media", "type": 100},
    {"audioOutputFormats": 8388608, "audioType": "media", "type": 102},
    {"audioInputFormats": 805306452, "audioOutputFormats": 805306452, "audioType": "telephony", "type": 100},
    {"audioInputFormats": 536870976, "audioOutputFormats": 536870976, "audioType": "speechRecognition", "type": 100},
    {"audioOutputFormats": 1073758208, "audioType": "alert", "type": 100},
]
ok("choose_audio_format", "Peugeot media on type 100: PCM 48 kHz stereo (captured)",
   {"audio_formats": PEUGEOT_FORMATS, "audio_type": "media", "stream_type": 100, "supported": [32768, 16384]}, choose_audio_format)
ok("choose_audio_format", "Peugeot media on type 102 offers only AAC-LC (captured)",
   {"audio_formats": PEUGEOT_FORMATS, "audio_type": "media", "stream_type": 102, "supported": [32768]}, choose_audio_format)
ok("choose_audio_format", "preference follows the supported list",
   {"audio_formats": PEUGEOT_FORMATS, "audio_type": "compatibility", "stream_type": 100, "supported": [64, 32768]}, choose_audio_format)
ok("choose_audio_format", "no entry for the audio type",
   {"audio_formats": PEUGEOT_FORMATS, "audio_type": "media", "stream_type": 101, "supported": [32768]}, choose_audio_format)
ok("choose_audio_format", "empty list", {"audio_formats": [], "audio_type": "media", "stream_type": 100, "supported": [32768]}, choose_audio_format)

ok("audio_setup", "media PCM 48 kHz stereo on type 100",
   {"stream_connection_id": 6148914691236517205, "audio_format": 32768, "control_port": 50001}, audio_setup)
ok("audio_setup", "latency given", {"stream_connection_id": 1, "audio_format": 32768, "control_port": 50001, "latency_ms": 120}, audio_setup)
err("audio_setup", "stream id 0", {"stream_connection_id": 0, "audio_format": 32768, "control_port": 50001}, audio_setup)
err("audio_setup", "two format bits", {"stream_connection_id": 1, "audio_format": 32768 | 16384, "control_port": 50001}, audio_setup)

CAR_TAKE = {"transferPriority": 500, "takeConstraint": 500, "borrowConstraint": 100}
PEUGEOT_MODES = {
    "appStates": [{"appStateID": 2, "state": False}, {"speechMode": -1, "appStateID": 1}, {"appStateID": 3, "state": False}],
    "resources": [dict(CAR_TAKE, resourceID=1, transferType=1), dict(CAR_TAKE, resourceID=2, transferType=1)],
}
ok("modes_from_info", "Peugeot: car owns screen and audio, take 500, borrow 100 (captured)", PEUGEOT_MODES, modes_from_info)
ok("modes_from_info", "empty modes: the phone owns both", {}, modes_from_info)
ok("modes_from_info", "permanent owners, then a borrow",
   {"initialPermanentEntity": [{"resourceID": 1, "permanentEntity": 2, "takeConstraint": 500, "borrowConstraint": 1000},
                               {"resourceID": 2, "permanentEntity": 1}],
    "resources": [{"resourceID": 2, "transferType": 3, "transferPriority": 100, "unborrowConstraint": 500}],
    "appStates": [{"appStateID": 1, "speechMode": 2}, {"appStateID": 3, "state": True}]}, modes_from_info)
ok("modes_from_info", "untake and unborrow change nothing at start",
   {"resources": [{"resourceID": 1, "transferType": 2}, {"resourceID": 2, "transferType": 4}]}, modes_from_info)

P = modes_from_info(PEUGEOT_MODES)
PHONE = modes_apply({"state": P, "from": "controller", "request": PHONE_TAKE_SCREEN})["state"]
PHONE2 = modes_apply({"state": PHONE, "from": "controller", "request": PHONE_TAKE_AUDIO})["state"]
CARS = modes_apply({"state": PHONE2, "from": "accessory", "request": {"resources": [dict(CAR_TAKE, resourceID=1, transferType=1)]}})["state"]


def apply_case(name, state, frm, req):
    ok("modes_apply", name, {"state": state, "from": frm, "request": req}, modes_apply)


def take(rid, p, tc=100, bc=100):
    return {"resources": [{"resourceID": rid, "transferType": 1, "transferPriority": p, "takeConstraint": tc, "borrowConstraint": bc}]}


def borrow(rid, p, uc=100):
    return {"resources": [{"resourceID": rid, "transferType": 3, "transferPriority": p, "unborrowConstraint": uc}]}


def bare(rid, t):
    return {"resources": [{"resourceID": rid, "transferType": t}]}


apply_case("phone takes the Peugeot's screen with priority 500 (meets take 500)", P, "controller", take(1, 500))
apply_case("phone take with priority 100 is refused by take 500", P, "controller", take(1, 100))
apply_case("car takes the screen back from the phone (Peugeot values)", PHONE2, "accessory",
           {"resources": [dict(CAR_TAKE, resourceID=1, transferType=1)]})
apply_case("phone takes back the screen the car took, priority 500", CARS, "controller", take(1, 500))
apply_case("car takes again while it owns: constraints replaced", CARS, "accessory", take(1, 100, 1000, 1000))
apply_case("take constraint 1000 refuses even priority 500", modes_apply({"state": PHONE2, "from": "accessory", "request": take(1, 500, 1000, 100)})["state"], "controller", take(1, 500))
apply_case("car borrows the phone's screen", PHONE2, "accessory", borrow(1, 100))
BOR = modes_apply({"state": PHONE2, "from": "accessory", "request": borrow(1, 100, 1000)})["state"]
apply_case("second borrow counts", BOR, "accessory", borrow(1, 100, 1000))
apply_case("unborrow returns the screen to the phone", BOR, "accessory", bare(1, 4))
BOR2 = modes_apply({"state": BOR, "from": "accessory", "request": borrow(1, 100, 1000)})["state"]
apply_case("unborrow with two borrows keeps it borrowed", BOR2, "accessory", bare(1, 4))
apply_case("phone cannot take during a borrow with unborrow 1000", BOR, "controller", take(1, 500))
BOR500 = modes_apply({"state": PHONE2, "from": "accessory", "request": borrow(1, 100, 500)})["state"]
apply_case("phone take ends a borrow with unborrow 500", BOR500, "controller", take(1, 500))
apply_case("car borrow refused by the phone's borrow constraint", modes_apply({"state": P, "from": "controller", "request": take(1, 500, 100, 500)})["state"], "accessory", borrow(1, 100))
apply_case("car cannot borrow what it owns", P, "accessory", borrow(1, 100))
apply_case("car untakes: screen unclaimed", CARS, "accessory", bare(1, 2))
apply_case("untake by a side that does not own it changes nothing", PHONE2, "accessory", bare(1, 2))
apply_case("unborrow while not borrowing changes nothing", PHONE2, "accessory", bare(1, 4))
apply_case("phone takes an unclaimed screen", modes_apply({"state": CARS, "from": "accessory", "request": bare(1, 2)})["state"], "controller", take(1, 100))
apply_case("take without constraints is refused", PHONE2, "accessory", {"resources": [{"resourceID": 1, "transferType": 1, "transferPriority": 500}]})
apply_case("untake with a priority is refused", CARS, "accessory", {"resources": [{"resourceID": 1, "transferType": 2, "transferPriority": 500}]})
apply_case("borrow with a take constraint is refused", PHONE2, "accessory",
           {"resources": [{"resourceID": 1, "transferType": 3, "transferPriority": 100, "unborrowConstraint": 100, "takeConstraint": 100}]})
apply_case("one refused resource refuses the whole request", P, "accessory",
           {"resources": [{"resourceID": 2, "transferType": 2}, {"resourceID": 1, "transferType": 3, "transferPriority": 100, "unborrowConstraint": 100}]})
apply_case("unknown resource id is refused", PHONE2, "accessory", {"resources": [{"resourceID": 3, "transferType": 2}]})
apply_case("car starts a phone call and turn by turn", PHONE2, "accessory",
           {"appStates": [{"appStateID": 2, "state": True}, {"appStateID": 3, "state": True}]})
apply_case("car speech: speechMode 2 is active", PHONE2, "accessory", {"appStates": [{"appStateID": 1, "speechMode": 2}]})
apply_case("speechMode 0 means no speech", PHONE2, "accessory", {"appStates": [{"appStateID": 1, "speechMode": 0}]})
apply_case("phone call app state without state is refused", PHONE2, "accessory", {"appStates": [{"appStateID": 2}]})
apply_case("car cannot start a call while the phone owns one", dict(PHONE2, phone_call=1), "accessory", {"appStates": [{"appStateID": 2, "state": True}]})
apply_case("car turn by turn replaces the phone's (last one wins)", dict(PHONE2, turn_by_turn=1), "accessory", {"appStates": [{"appStateID": 3, "state": True}]})
apply_case("car ending turn by turn it does not own changes nothing", dict(PHONE2, turn_by_turn=1), "accessory", {"appStates": [{"appStateID": 3, "state": False}]})

ok("modes_changed", "Peugeot initial state", P, modes_changed)
ok("modes_changed", "phone owns screen and audio", PHONE2, modes_changed)
ok("modes_changed", "car borrowing the screen", BOR, modes_changed)
ok("modes_changed", "unclaimed reads as the phone's", modes_apply({"state": CARS, "from": "accessory", "request": bare(1, 2)})["state"], modes_changed)

ok("modes_scenario", "Peugeot: phone claims screen and audio after RECORD (captured initial modes)",
   {"info_modes": PEUGEOT_MODES, "steps": [{"event": "start"}, {"event": "audio"}]}, modes_scenario)
ok("modes_scenario", "car took the screen for its own UI, then requestUI (Peugeot values)",
   {"info_modes": PEUGEOT_MODES, "steps": [
       {"event": "start"}, {"event": "audio"},
       {"event": "changeModes", "request": {"resources": [dict(CAR_TAKE, resourceID=1, transferType=1)]}},
       {"event": "requestUI"}]}, modes_scenario)
ok("modes_scenario", "requestUI while the phone already shows its screen re-asserts the modes",
   {"info_modes": PEUGEOT_MODES, "steps": [{"event": "start"}, {"event": "requestUI"}]}, modes_scenario)
ok("modes_scenario", "requestUI refused while the car holds the screen with take constraint 1000",
   {"info_modes": PEUGEOT_MODES, "steps": [
       {"event": "start"},
       {"event": "changeModes", "request": take(1, 500, 1000, 1000)},
       {"event": "requestUI"}]}, modes_scenario)
ok("modes_scenario", "car borrows the screen and gives it back",
   {"info_modes": PEUGEOT_MODES, "steps": [
       {"event": "start"},
       {"event": "changeModes", "request": borrow(1, 100, 100)},
       {"event": "changeModes", "request": bare(1, 4)}]}, modes_scenario)
ok("modes_scenario", "refused changeModes gets status 1",
   {"info_modes": PEUGEOT_MODES, "steps": [{"event": "changeModes", "request": borrow(1, 100)}]}, modes_scenario)

doc = {"version": "0.2.0"}
doc.update(T)
with open("tests.yaml", "w") as f:
    f.write("# Conformance cases for session. See SPEC.md, section Testing.\n"
            "# Generated by scripts/session-ref/gen_tests.py; do not edit by hand.\n")
    yaml.SafeDumper.ignore_aliases = lambda *args: True
    yaml.safe_dump(doc, f, sort_keys=False, width=100)
print(sum(len(v) for v in T.values()), "cases")
