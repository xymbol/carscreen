"""Generate libs/airplay/tests.yaml.

Spec-side tooling, not part of the library. A small Python model of every function in
libs/airplay/SPEC.md, built on standard primitives (the `cryptography` package for
ChaCha20-Poly1305 and HKDF), plus the conformance cases. Nothing here is taken from catplay's code; the audio format bit
meanings are facts read for behaviour, restated as a table of our own.

Run from a scratch directory, with throwaway dependencies:
  uv run --no-project --with cryptography --with pyyaml python -I gen_tests.py
then copy tests.yaml into libs/airplay/.
"""
import struct

import yaml
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.kdf.hkdf import HKDF


class SpecError(Exception):
    pass


def ub(x):
    return bytes.fromhex(x)


# --- TLV8 -------------------------------------------------------------------------------------

def tlv8_encode(items):
    out = bytearray()
    for it in items:
        t, v = it["type"], ub(it["value"])
        if not 0 <= t <= 255:
            raise SpecError("type")
        if not v:
            out += bytes([t, 0])
        for i in range(0, len(v), 255):
            chunk = v[i:i + 255]
            out += bytes([t, len(chunk)]) + chunk
    return out.hex()


def tlv8_decode(data):
    d = ub(data)
    items, i, last = [], 0, None  # last: (type, chunk_len) of the previous chunk
    while i < len(d):
        if i + 2 > len(d):
            raise SpecError("truncated header")
        t, n = d[i], d[i + 1]
        if i + 2 + n > len(d):
            raise SpecError("truncated value")
        chunk = d[i + 2:i + 2 + n]
        if last and last[0] == t and last[1] == 255:
            items[-1]["value"] += chunk.hex()
        else:
            items.append({"type": t, "value": chunk.hex()})
        last = (t, n)
        i += 2 + n
    return items


# --- Keys and nonces --------------------------------------------------------------------------

def hkdf_sha512(salt, ikm, info, length=32):
    if not 1 <= length <= 255 * 64:
        raise SpecError("length")
    return HKDF(hashes.SHA512(), length, salt, info).derive(ikm)


def hkdf_case(inp):
    return hkdf_sha512(inp["salt"].encode(), ub(inp["ikm"]), inp["info"].encode(), inp.get("length", 32)).hex()


CHANNELS = {
    "control": ("Control", "Read", "Write"),
    "events": ("Events", "Read", "Write"),
    "screen": ("DataStream", "Input", "Output"),
}


def channel_keys(inp):
    secret = ub(inp["shared_secret"])
    if len(secret) != 32:
        raise SpecError("secret")
    ch = inp["channel"]
    if ch not in CHANNELS:
        raise SpecError("channel")
    word, r, w = CHANNELS[ch]
    if ch == "screen":
        sid = inp.get("stream_connection_id")
        if sid is None or not 0 <= sid < 2**64:
            raise SpecError("stream id")
        salt = f"{word}-Salt{sid}"
    else:
        salt = f"{word}-Salt"
    k_r = hkdf_sha512(salt.encode(), secret, f"{word}-{r}-Encryption-Key".encode())
    k_w = hkdf_sha512(salt.encode(), secret, f"{word}-{w}-Encryption-Key".encode())
    side = inp["side"]
    if side == "client":
        return {"read_key": k_r.hex(), "write_key": k_w.hex()}
    if side == "server":
        return {"read_key": k_w.hex(), "write_key": k_r.hex()}
    raise SpecError("side")


def nonce(counter):
    if not 0 <= counter < 2**64:
        raise SpecError("counter")
    return b"\0\0\0\0" + struct.pack("<Q", counter)


def aead(key):
    k = ub(key)
    if len(k) != 32:
        raise SpecError("key")
    return ChaCha20Poly1305(k)


# --- Encrypted channel frames -----------------------------------------------------------------

def seal_frames(inp):
    c = aead(inp["key"])
    counter, pt, mx = inp["counter"], ub(inp["plaintext"]), inp.get("max_chunk", 1024)
    if not 1 <= mx <= 65535:
        raise SpecError("max_chunk")
    out = bytearray()
    for i in range(0, len(pt), mx):
        chunk = pt[i:i + mx]
        aad = struct.pack("<H", len(chunk))
        out += aad + c.encrypt(nonce(counter), chunk, aad)
        counter += 1
    return {"data": out.hex(), "counter": counter}


def open_frames(inp):
    c = aead(inp["key"])
    counter, d = inp["counter"], ub(inp["data"])
    pt, i = bytearray(), 0
    while i + 2 <= len(d):
        n = struct.unpack("<H", d[i:i + 2])[0]
        if i + 2 + n + 16 > len(d):
            break
        aad = d[i:i + 2]
        try:
            pt += c.decrypt(nonce(counter), d[i + 2:i + 2 + n + 16], aad)
        except Exception:
            raise SpecError("tag")
        counter += 1
        i += 2 + n + 16
    return {"plaintext": pt.hex(), "counter": counter, "rest": d[i:].hex()}


# --- Screen stream ----------------------------------------------------------------------------

HEADER_LEN = 128
MAX_BODY = 4 * 1024 * 1024


def encode_screen_header(h):
    params = h.get("params", [])
    if len(params) > 15:
        raise SpecError("params")
    raw = [ub(p) for p in params]
    if any(len(p) != 8 for p in raw):
        raise SpecError("param size")
    raw += [b"\0" * 8] * (15 - len(raw))
    for k, lim in (("body_size", 2**32), ("opcode", 256), ("marker", 256), ("flags", 65536)):
        if not 0 <= h.get(k, 0) < lim:
            raise SpecError(k)
    return (struct.pack("<IBBH", h.get("body_size", 0), h["opcode"], h.get("marker", 0), h.get("flags", 0))
            + b"".join(raw)).hex()


def decode_screen_header(data):
    d = ub(data)
    if len(d) != HEADER_LEN:
        raise SpecError("length")
    body_size, opcode, marker, flags = struct.unpack("<IBBH", d[:8])
    return {"body_size": body_size, "opcode": opcode, "marker": marker, "flags": flags,
            "params": [d[8 + 8 * i:16 + 8 * i].hex() for i in range(15)]}


def encode_f32_pair(inp):
    return struct.pack("<ff", inp["a"], inp["b"]).hex()


def decode_f32_pair(data):
    d = ub(data)
    if len(d) != 8:
        raise SpecError("length")
    a, b = struct.unpack("<ff", d)
    return {"a": a, "b": b}


def seal_screen_frame(inp):
    h, payload, counter = dict(inp["header"]), ub(inp["payload"]), inp["counter"]
    if h["opcode"] == 0:
        c = aead(inp["key"])
        h["body_size"] = len(payload) + 16
        hb = ub(encode_screen_header(h))
        return {"data": (hb + c.encrypt(nonce(counter), payload, hb)).hex(), "counter": counter + 1}
    h["body_size"] = len(payload)
    return {"data": (ub(encode_screen_header(h)) + payload).hex(), "counter": counter}


def open_screen_frame(inp):
    d, counter = ub(inp["data"]), inp["counter"]
    if len(d) < HEADER_LEN:
        return {"complete": False, "counter": counter, "rest": d.hex()}
    hb = d[:HEADER_LEN]
    h = decode_screen_header(hb.hex())
    n = h["body_size"]
    if n > MAX_BODY:
        raise SpecError("too big")
    if len(d) < HEADER_LEN + n:
        return {"complete": False, "counter": counter, "rest": d.hex()}
    body = d[HEADER_LEN:HEADER_LEN + n]
    if h["opcode"] == 0:
        if n < 16:
            raise SpecError("short")
        try:
            body = aead(inp["key"]).decrypt(nonce(counter), body, hb)
        except SpecError:
            raise
        except Exception:
            raise SpecError("tag")
        counter += 1
    return {"complete": True, "header": h, "payload": body.hex(), "counter": counter,
            "rest": d[HEADER_LEN + n:].hex()}


# --- H.264 ------------------------------------------------------------------------------------

def split_annexb(data):
    d = ub(data)
    i = 0
    while i < len(d) and d[i] == 0:
        i += 1
    if i == len(d):
        return []
    if i < 2 or d[i] != 1:
        raise SpecError("no start code")
    nals, start, j = [], i + 1, i + 1
    while j + 2 < len(d):
        if d[j] == 0 and d[j + 1] == 0 and d[j + 2] == 1:
            nals.append(d[start:j])
            start = j + 3
            j += 3
        else:
            j += 1
    nals.append(d[start:])
    out = [n.rstrip(b"\0") for n in nals]
    return [n.hex() for n in out if n]


def join_avcc(nals):
    out = bytearray()
    for n in nals:
        b = ub(n)
        if not b:
            raise SpecError("empty nal")
        out += struct.pack(">I", len(b)) + b
    return out.hex()


def split_avcc(data):
    d, i, out = ub(data), 0, []
    while i < len(d):
        if i + 4 > len(d):
            raise SpecError("truncated length")
        n = struct.unpack(">I", d[i:i + 4])[0]
        if n == 0 or i + 4 + n > len(d):
            raise SpecError("bad length")
        out.append(d[i + 4:i + 4 + n].hex())
        i += 4 + n
    return out


def avc_config(inp):
    sps, pps = [ub(x) for x in inp["sps"]], [ub(x) for x in inp["pps"]]
    if not sps or len(sps) > 31 or len(pps) > 255:
        raise SpecError("counts")
    if len(sps[0]) < 4:
        raise SpecError("short sps")
    if any(not x or len(x) > 65535 for x in sps + pps):
        raise SpecError("nal size")
    out = bytearray([1, sps[0][1], sps[0][2], sps[0][3], 0xFF, 0xE0 | len(sps)])
    for s in sps:
        out += struct.pack(">H", len(s)) + s
    out.append(len(pps))
    for p in pps:
        out += struct.pack(">H", len(p)) + p
    return out.hex()


def parse_avc_config(data):
    d = ub(data)
    if len(d) < 7 or d[0] != 1:
        raise SpecError("header")
    res = {"profile": d[1], "compatibility": d[2], "level": d[3], "length_size": (d[4] & 3) + 1,
           "sps": [], "pps": []}
    i, n = 6, d[5] & 0x1F

    def take(i):
        if i + 2 > len(d):
            raise SpecError("truncated")
        ln = struct.unpack(">H", d[i:i + 2])[0]
        if i + 2 + ln > len(d):
            raise SpecError("truncated")
        return d[i + 2:i + 2 + ln].hex(), i + 2 + ln

    for _ in range(n):
        x, i = take(i)
        res["sps"].append(x)
    if i >= len(d):
        raise SpecError("truncated")
    n = d[i]
    i += 1
    for _ in range(n):
        x, i = take(i)
        res["pps"].append(x)
    return res


# --- HID --------------------------------------------------------------------------------------

def _signed(v, size):
    bits = 8 * size
    return v - (1 << bits) if size and v >= 1 << (bits - 1) else v


def hid_input_fields(data):
    d = ub(data)
    g = {"page": 0, "lmin": 0, "lmax": 0, "lmax_raw": (0, 0), "size": 0, "count": 0, "rid": 0}
    stack, usages, umin, umax = [], [], None, None
    offsets, coll_stack, coll_count, fields = {}, [], 0, []
    i = 0
    while i < len(d):
        p = d[i]
        if p == 0xFE:  # long item
            if i + 3 > len(d):
                raise SpecError("truncated long item")
            i += 3 + d[i + 1]
            if i > len(d):
                raise SpecError("truncated long item")
            continue
        size = (0, 1, 2, 4)[p & 3]
        typ, tag = (p >> 2) & 3, p >> 4
        if i + 1 + size > len(d):
            raise SpecError("truncated item")
        v = int.from_bytes(d[i + 1:i + 1 + size], "little")
        i += 1 + size
        if typ == 1:  # global
            if tag == 0: g["page"] = v
            elif tag == 1: g["lmin"] = _signed(v, size)
            elif tag == 2: g["lmax_raw"] = (v, size)
            elif tag == 7: g["size"] = v
            elif tag == 8: g["rid"] = v
            elif tag == 9: g["count"] = v
            elif tag == 10: stack.append(dict(g))
            elif tag == 11:
                if not stack:
                    raise SpecError("pop")
                g = stack.pop()
        elif typ == 2:  # local
            if tag == 0:
                usages.append((v >> 16, v & 0xFFFF) if size == 4 else (g["page"], v))
            elif tag == 1: umin = (v >> 16, v & 0xFFFF) if size == 4 else (g["page"], v)
            elif tag == 2: umax = (v >> 16, v & 0xFFFF) if size == 4 else (g["page"], v)
        elif typ == 0:  # main
            if tag == 10:
                coll_stack.append(coll_count)
                coll_count += 1
            elif tag == 12:
                if not coll_stack:
                    raise SpecError("end collection")
                coll_stack.pop()
            elif tag == 8:  # input
                raw, rs = g["lmax_raw"]
                lmax = _signed(raw, rs)
                if lmax < g["lmin"]:
                    lmax = raw
                ulist = list(usages)
                if umin is not None and umax is not None:
                    ulist += [(umin[0], u) for u in range(umin[1], umax[1] + 1)]
                off = offsets.get(g["rid"], 0)
                constant, variable, relative = v & 1, v & 2, v & 4
                if not constant and variable:
                    for k in range(g["count"]):
                        up, u = ulist[min(k, len(ulist) - 1)] if ulist else (None, 0)
                        fields.append({
                            "report_id": g["rid"], "usage_page": g["page"] if up is None else up, "usage": u,
                            "bit_offset": off + k * g["size"], "bit_size": g["size"],
                            "logical_min": g["lmin"], "logical_max": lmax, "relative": bool(relative),
                            "collection": coll_stack[-1] if coll_stack else -1})
                offsets[g["rid"]] = off + g["size"] * g["count"]
            elif tag in (9, 11):  # output, feature: no input bits
                pass
            usages, umin, umax = [], None, None
    return fields


def hid_read(inp):
    rep, f = ub(inp["report"]), inp["field"]
    if f["report_id"]:
        if not rep or rep[0] != f["report_id"]:
            return None
        rep = rep[1:]
    end = f["bit_offset"] + f["bit_size"]
    if f["bit_size"] < 1 or f["bit_size"] > 32 or end > 8 * len(rep):
        raise SpecError("short report")
    v = (int.from_bytes(rep, "little") >> f["bit_offset"]) & ((1 << f["bit_size"]) - 1)
    if f["logical_min"] < 0 and v >= 1 << (f["bit_size"] - 1):
        v -= 1 << f["bit_size"]
    return v


def hid_touches(inp):
    fields = hid_input_fields(inp["descriptor"])
    groups = {}
    for f in fields:
        groups.setdefault(f["collection"], []).append(f)
    out = []
    for c in sorted(groups):
        fs = groups[c]
        x = next((f for f in fs if (f["usage_page"], f["usage"]) == (1, 0x30)), None)
        y = next((f for f in fs if (f["usage_page"], f["usage"]) == (1, 0x31)), None)
        if not x or not y:
            continue
        tip = next((f for f in fs if f["usage_page"] == 0x0D and f["usage"] in (0x42, 0x33)), None)
        xv = hid_read({"report": inp["report"], "field": x})
        if xv is None:
            continue
        yv = hid_read({"report": inp["report"], "field": y})
        tv = hid_read({"report": inp["report"], "field": tip}) if tip else 1
        out.append({"tip": bool(tv), "x": xv, "y": yv, "x_min": x["logical_min"], "x_max": x["logical_max"],
                    "y_min": y["logical_min"], "y_max": y["logical_max"]})
    return out


# --- Audio packets ----------------------------------------------------------------------------

RTP_HEADER_LEN = 12
RTP_MAX = 1500
RTP_OVERHEAD = RTP_HEADER_LEN + 16 + 8


def _rtp_header(h):
    pt, seq, ts, ssrc = h["payload_type"], h["seq"], h["timestamp"], h.get("ssrc", 0)
    marker = h.get("marker", False)
    for v, lim in ((pt, 128), (seq, 2**16), (ts, 2**32), (ssrc, 2**32)):
        if not 0 <= v < lim:
            raise SpecError("header field")
    return bytes([0x80, (0x80 if marker else 0) | pt]) + struct.pack(">HII", seq, ts, ssrc)


def seal_audio_packet(inp):
    payload, counter = ub(inp["payload"]), inp["counter"]
    if not payload:
        raise SpecError("empty payload")
    if RTP_OVERHEAD + len(payload) > RTP_MAX:
        raise SpecError("too big")
    hb = _rtp_header(inp["header"])
    sealed = aead(inp["key"]).encrypt(nonce(counter), payload, hb[4:12])
    return {"data": (hb + sealed + struct.pack("<Q", counter)).hex(), "counter": counter + 1}


def open_audio_packet(inp):
    d = ub(inp["data"])
    if not RTP_OVERHEAD < len(d) <= RTP_MAX:
        raise SpecError("length")
    if d[0] >> 6 != 2:
        raise SpecError("version")
    counter = struct.unpack("<Q", d[-8:])[0]
    try:
        payload = aead(inp["key"]).decrypt(nonce(counter), d[RTP_HEADER_LEN:-8], d[4:12])
    except SpecError:
        raise
    except Exception:
        raise SpecError("tag")
    seq, ts, ssrc = struct.unpack(">HII", d[2:12])
    header = {"payload_type": d[1] & 0x7F, "marker": bool(d[1] & 0x80), "seq": seq, "timestamp": ts, "ssrc": ssrc}
    return {"header": header, "payload": payload.hex(), "counter": counter}


AUDIO_FORMATS = {}
for _i, (_r, _b, _c) in enumerate([(8000, 16, 1), (8000, 16, 2), (16000, 16, 1), (16000, 16, 2), (24000, 16, 1),
                                   (24000, 16, 2), (32000, 16, 1), (32000, 16, 2), (44100, 16, 1), (44100, 16, 2),
                                   (44100, 24, 1), (44100, 24, 2), (48000, 16, 1), (48000, 16, 2), (48000, 24, 1),
                                   (48000, 24, 2)]):
    AUDIO_FORMATS[2 + _i] = ("pcm", _r, _b, _c)
for _bit, _v in {18: ("alac", 44100, 16, 2), 19: ("alac", 44100, 24, 2), 20: ("alac", 48000, 16, 2),
                 21: ("alac", 48000, 24, 2), 22: ("aac-lc", 44100, None, 2), 23: ("aac-lc", 48000, None, 2),
                 24: ("aac-eld", 44100, None, 2), 25: ("aac-eld", 48000, None, 2), 26: ("aac-eld", 16000, None, 1),
                 27: ("aac-eld", 24000, None, 1), 28: ("opus", 16000, None, 1), 29: ("opus", 24000, None, 1),
                 30: ("opus", 48000, None, 1), 31: ("aac-eld", 44100, None, 1), 32: ("aac-eld", 48000, None, 1)}.items():
    AUDIO_FORMATS[_bit] = _v


def audio_format(value):
    if value <= 0 or value & (value - 1):
        raise SpecError("not one bit")
    bit = value.bit_length() - 1
    if bit not in AUDIO_FORMATS:
        raise SpecError("unknown bit")
    codec, rate, bits, ch = AUDIO_FORMATS[bit]
    return {"codec": codec, "sample_rate": rate, "bits": bits, "channels": ch}


# --- Cases ------------------------------------------------------------------------------------

FNS = {
    "tlv8_encode": tlv8_encode, "tlv8_decode": tlv8_decode, "hkdf_sha512": hkdf_case,
    "channel_keys": channel_keys, "nonce": lambda c: nonce(c).hex(),
    "seal_frames": seal_frames, "open_frames": open_frames,
    "encode_screen_header": encode_screen_header, "decode_screen_header": decode_screen_header,
    "encode_f32_pair": encode_f32_pair, "decode_f32_pair": decode_f32_pair,
    "seal_screen_frame": seal_screen_frame, "open_screen_frame": open_screen_frame,
    "split_annexb": split_annexb, "join_avcc": join_avcc, "split_avcc": split_avcc,
    "avc_config": avc_config, "parse_avc_config": parse_avc_config,
    "hid_input_fields": hid_input_fields, "hid_read": hid_read, "hid_touches": hid_touches,
    "seal_audio_packet": seal_audio_packet, "open_audio_packet": open_audio_packet, "audio_format": audio_format,
}
T = {k: [] for k in FNS}


def ok(fn, name, inp):
    T[fn].append({"name": name, "input": inp, "output": FNS[fn](inp)})


def err(fn, name, inp):
    try:
        FNS[fn](inp)
    except SpecError:
        T[fn].append({"name": name, "input": inp, "error": True})
        return
    raise AssertionError(f"{fn} / {name} did not fail")


def pat(n, seed=0):
    return bytes((seed + i * 7) & 0xFF for i in range(n)).hex()


SECRET = bytes(range(32)).hex()
KEY = bytes(range(0x40, 0x60)).hex()
KEY2 = bytes(range(0x80, 0xA0)).hex()

# TLV8
ok("tlv8_encode", "no items", [])
ok("tlv8_encode", "pair-setup M1: method 0, state 1", [{"type": 0, "value": "00"}, {"type": 6, "value": "01"}])
ok("tlv8_encode", "empty value is a zero-length item", [{"type": 6, "value": ""}])
ok("tlv8_encode", "255-byte value fits one item", [{"type": 3, "value": pat(255)}])
ok("tlv8_encode", "300-byte value splits 255 + 45", [{"type": 3, "value": pat(300)}])
ok("tlv8_encode", "510-byte value is two full items, no empty tail", [{"type": 5, "value": pat(510)}])
ok("tlv8_encode", "same type twice with a separator between", [{"type": 1, "value": "aa"}, {"type": 255, "value": ""}, {"type": 1, "value": "bb"}])
err("tlv8_encode", "type above 255", [{"type": 256, "value": "00"}])
ok("tlv8_decode", "empty input", "")
ok("tlv8_decode", "pair-setup M1", "000100060101")
ok("tlv8_decode", "zero-length item", "0600")
ok("tlv8_decode", "fragment after a 255-byte chunk joins it", tlv8_encode([{"type": 3, "value": pat(300)}]))
ok("tlv8_decode", "same type after a short chunk stays separate", "0101aa0101bb")
ok("tlv8_decode", "255-byte chunk then a different type", tlv8_encode([{"type": 3, "value": pat(255)}, {"type": 6, "value": "02"}]))
ok("tlv8_decode", "separator item is kept", "0101aaff000101bb")
err("tlv8_decode", "type byte without length", "06")
err("tlv8_decode", "length past the end", "060201")

# HKDF
ok("hkdf_sha512", "pair-verify session key strings", {"salt": "Pair-Verify-Encrypt-Salt", "ikm": SECRET, "info": "Pair-Verify-Encrypt-Info"})
ok("hkdf_sha512", "empty salt", {"salt": "", "ikm": SECRET, "info": "x"})
ok("hkdf_sha512", "64-byte output", {"salt": "s", "ikm": SECRET, "info": "i", "length": 64})
err("hkdf_sha512", "zero length", {"salt": "s", "ikm": SECRET, "info": "i", "length": 0})

# Channel keys
for ch in ("control", "events"):
    for side in ("client", "server"):
        ok("channel_keys", f"{ch}, {side}", {"shared_secret": SECRET, "channel": ch, "side": side})
ok("channel_keys", "screen, client, stream 0", {"shared_secret": SECRET, "channel": "screen", "stream_connection_id": 0, "side": "client"})
ok("channel_keys", "screen, server, large stream id", {"shared_secret": SECRET, "channel": "screen", "stream_connection_id": 18446744073709551615, "side": "server"})
ok("channel_keys", "screen, client, typical stream id", {"shared_secret": SECRET, "channel": "screen", "stream_connection_id": 1234567890123, "side": "client"})
err("channel_keys", "screen without a stream id", {"shared_secret": SECRET, "channel": "screen", "side": "client"})
err("channel_keys", "unknown channel", {"shared_secret": SECRET, "channel": "audio", "side": "client"})
err("channel_keys", "unknown side", {"shared_secret": SECRET, "channel": "control", "side": "connector"})
err("channel_keys", "31-byte secret", {"shared_secret": SECRET[:-2], "channel": "control", "side": "client"})

# Nonce
ok("nonce", "zero", 0)
ok("nonce", "one", 1)
ok("nonce", "little-endian counter", 0x0102030405060708)
ok("nonce", "largest counter", 2**64 - 1)
err("nonce", "negative", -1)
err("nonce", "too large", 2**64)

# Channel frames
ok("seal_frames", "empty plaintext sends nothing", {"key": KEY, "counter": 0, "plaintext": ""})
ok("seal_frames", "short RTSP request", {"key": KEY, "counter": 0, "plaintext": b"GET /info RTSP/1.0\r\nCSeq: 1\r\n\r\n".hex()})
ok("seal_frames", "counter carries on", {"key": KEY, "counter": 7, "plaintext": "00"})
ok("seal_frames", "1024 bytes is one frame", {"key": KEY, "counter": 0, "plaintext": pat(1024)})
ok("seal_frames", "1025 bytes is two frames", {"key": KEY, "counter": 0, "plaintext": pat(1025)})
ok("seal_frames", "custom max_chunk", {"key": KEY, "counter": 3, "plaintext": pat(10), "max_chunk": 4})
err("seal_frames", "max_chunk 0", {"key": KEY, "counter": 0, "plaintext": "00", "max_chunk": 0})
err("seal_frames", "short key", {"key": KEY[:-2], "counter": 0, "plaintext": "00"})
two = seal_frames({"key": KEY, "counter": 5, "plaintext": pat(1500)})["data"]
ok("open_frames", "two frames", {"key": KEY, "counter": 5, "data": two})
ok("open_frames", "partial second frame stays in rest", {"key": KEY, "counter": 5, "data": two[:-20]})
ok("open_frames", "only a length byte", {"key": KEY, "counter": 0, "data": "05"})
ok("open_frames", "empty input", {"key": KEY, "counter": 0, "data": ""})
zero = (b"\0\0" + ChaCha20Poly1305(ub(KEY)).encrypt(nonce(0), b"", b"\0\0")).hex()
ok("open_frames", "zero-length frame is valid", {"key": KEY, "counter": 0, "data": zero})
err("open_frames", "wrong counter fails the tag", {"key": KEY, "counter": 6, "data": two})
err("open_frames", "wrong key fails the tag", {"key": KEY2, "counter": 5, "data": two})
bad = bytearray(ub(two))
bad[0] ^= 1
err("open_frames", "tampered length fails the tag", {"key": KEY, "counter": 5, "data": bad.hex()})

# Screen header
pts = struct.pack("<Q", 0x0000000123456789).hex()
size = struct.pack("<ff", 800.0, 480.0).hex()
ok("encode_screen_header", "keep-alive, all zero", {"opcode": 2})
ok("encode_screen_header", "video frame with timestamp and marker", {"body_size": 1000, "opcode": 0, "marker": 16, "params": [pts]})
ok("encode_screen_header", "config with flags and size", {"body_size": 40, "opcode": 1, "flags": 0x0114, "params": [pts, size]})
ok("encode_screen_header", "all 15 params", {"opcode": 5, "params": [pat(8, i) for i in range(15)]})
err("encode_screen_header", "16 params", {"opcode": 5, "params": [pat(8, i) for i in range(16)]})
err("encode_screen_header", "param of 7 bytes", {"opcode": 0, "params": [pat(7)]})
err("encode_screen_header", "flags above 16 bits", {"opcode": 0, "flags": 65536})
ok("decode_screen_header", "config header", encode_screen_header({"body_size": 40, "opcode": 1, "flags": 0x0114, "params": [pts, size]}))
ok("decode_screen_header", "unknown opcode kept as a number", encode_screen_header({"opcode": 200}))
err("decode_screen_header", "127 bytes", "00" * 127)
err("decode_screen_header", "129 bytes", "00" * 129)
ok("encode_f32_pair", "800 x 480", {"a": 800.0, "b": 480.0})
ok("encode_f32_pair", "fractions and negatives", {"a": -0.5, "b": 1920.25})
ok("decode_f32_pair", "800 x 480", size)
err("decode_f32_pair", "7 bytes", size[:-2])

# Screen frames
vh = {"opcode": 0, "marker": 16, "params": [pts]}
ok("seal_screen_frame", "video frame is encrypted, header as AAD", {"key": KEY, "counter": 0, "header": vh, "payload": pat(64)})
ok("seal_screen_frame", "video frame counter carries on", {"key": KEY, "counter": 41, "header": {"opcode": 0, "params": [pts]}, "payload": pat(5)})
ok("seal_screen_frame", "body_size in the input is ignored", {"key": KEY, "counter": 0, "header": {"opcode": 0, "body_size": 9, "params": [pts]}, "payload": "aa"})
ok("seal_screen_frame", "config frame is sent in the clear", {"key": KEY, "counter": 3, "header": {"opcode": 1, "flags": 0x0114, "params": [pts, size]}, "payload": pat(20)})
ok("seal_screen_frame", "keep-alive has no body", {"key": KEY, "counter": 3, "header": {"opcode": 2}, "payload": ""})
v = seal_screen_frame({"key": KEY, "counter": 9, "header": vh, "payload": pat(100)})["data"]
ka = seal_screen_frame({"key": KEY, "counter": 10, "header": {"opcode": 2}, "payload": ""})["data"]
ok("open_screen_frame", "video frame", {"key": KEY, "counter": 9, "data": v})
ok("open_screen_frame", "video frame followed by a keep-alive", {"key": KEY, "counter": 9, "data": v + ka})
ok("open_screen_frame", "keep-alive does not use the counter", {"key": KEY, "counter": 4, "data": ka})
ok("open_screen_frame", "header only, body missing", {"key": KEY, "counter": 9, "data": v[:300]})
ok("open_screen_frame", "fewer than 128 bytes", {"key": KEY, "counter": 9, "data": v[:100]})
err("open_screen_frame", "wrong counter", {"key": KEY, "counter": 8, "data": v})
tam = bytearray(ub(v))
tam[20] ^= 1
err("open_screen_frame", "tampered header fails the tag", {"key": KEY, "counter": 9, "data": tam.hex()})
err("open_screen_frame", "video body shorter than a tag", {"key": KEY, "counter": 0, "data": encode_screen_header({"body_size": 8, "opcode": 0}) + "00" * 8})
err("open_screen_frame", "body over 4 MiB", {"key": KEY, "counter": 0, "data": encode_screen_header({"body_size": MAX_BODY + 1, "opcode": 1})})

# H.264, from the laptop's VA-API encoder (800x480, High profile)
AUD, SPS, PPS = "09f0", "2764001fac7230320f6ffc0004000440000003004000001e27c2211920", "28ee3c30"
IDR = ("258880801909b8155bd3ff059843eb933c99b457f63f38c4de6ec1bd00000300000300000302645a")
AU = "00000001" + AUD + "00000001" + SPS + "00000001" + PPS + "00000001" + IDR
ok("split_annexb", "access unit from the encoder (captured, truncated slice)", AU)
ok("split_annexb", "3-byte start codes", "000001" + SPS + "000001" + PPS)
ok("split_annexb", "trailing zero bytes are not part of a NAL", "000001" + PPS + "0000" + "00000001" + AUD)
ok("split_annexb", "emulation prevention bytes are kept", "00000001" + "6500000301")
ok("split_annexb", "empty input", "")
ok("split_annexb", "only zeros", "000000")
err("split_annexb", "no start code", SPS)
err("split_annexb", "single zero before 01 is not a start code", "0001" + SPS)
ok("join_avcc", "slice", [IDR])
ok("join_avcc", "AUD and slice", [AUD, IDR])
ok("join_avcc", "no NALs", [])
err("join_avcc", "empty NAL", [""])
ok("split_avcc", "two NALs", join_avcc([AUD, IDR]))
ok("split_avcc", "empty input", "")
err("split_avcc", "truncated length", "000000")
err("split_avcc", "length past the end", "0000000aff")
err("split_avcc", "zero length", "00000000")
ok("avc_config", "one SPS and one PPS from the encoder (captured)", {"sps": [SPS], "pps": [PPS]})
ok("avc_config", "two PPS", {"sps": [SPS], "pps": [PPS, "28ee3c31"]})
ok("avc_config", "no PPS", {"sps": [SPS], "pps": []})
err("avc_config", "no SPS", {"sps": [], "pps": [PPS]})
err("avc_config", "SPS shorter than 4 bytes", {"sps": ["276400"], "pps": [PPS]})
ok("parse_avc_config", "encoder config", avc_config({"sps": [SPS], "pps": [PPS]}))
ok("parse_avc_config", "two-byte NAL lengths", "0164001ffd" + avc_config({"sps": [SPS], "pps": [PPS]})[10:])
err("parse_avc_config", "version 2", "02" + avc_config({"sps": [SPS], "pps": [PPS]})[2:])
err("parse_avc_config", "truncated SPS", avc_config({"sps": [SPS], "pps": [PPS]})[:30])

# HID: CFMOTO 1000MT-X descriptors, as recorded in carjack's tests, with credit
# (https://github.com/cfraz89/carjack, MIT or Apache-2.0)
TOUCH = ("050d0904a101050d0922a102050d09331500250175019501810275079501810105010930150026200375109501"
         "8102093115002600057510950181 02c0c0").replace(" ", "")
KNOB = ("05010908a1010509090115002501750195018102050c0a2402950181029506810105010937158125"
        "7f7508950181 06c0").replace(" ", "")
MEDIA = ("050c0901a10115002501 09b009b109b509b609cd950575018102950375018101c0").replace(" ", "")
MT = (  # two-finger touchscreen with report id 1, written for this spec (not captured)
    "050d0904a1018501"
    "0922a102 09421500250175019501 8102 7507 8101 05010930 26ff0f 7510 8102 0931 8102 c0"
    "050d 0922a102 09421500250175019501 8102 7507 8101 05010930 26ff0f 7510 8102 0931 8102 c0"
    "c0").replace(" ", "")
ok("hid_input_fields", "CFMOTO touchscreen (captured)", TOUCH)
ok("hid_input_fields", "CFMOTO knob and buttons (captured)", KNOB)
ok("hid_input_fields", "CFMOTO media buttons (captured)", MEDIA)
ok("hid_input_fields", "two fingers with a report id", MT)
ok("hid_input_fields", "push and pop restore globals", "0501 1500 257f 7508 9501 a4 1581 257f b4 0930 8102".replace(" ", ""))
ok("hid_input_fields", "a usage takes the page current when it is declared", "0501 0930 0509 0901 7508 9502 8102".replace(" ", ""))
ok("hid_input_fields", "4-byte usage carries its own page", "050175089501 0b30000d00 8102".replace(" ", ""))
ok("hid_input_fields", "usage minimum and maximum", "0509 1901 2903 150025017501 9503 8102".replace(" ", ""))
ok("hid_input_fields", "1-byte logical maximum 0xff reads as 255 when minimum is 0", "0501 0930 150025ff75089501 8102".replace(" ", ""))
ok("hid_input_fields", "output and feature items add no input bits", "0501 0930 75089501 9102 b102 0931 8102".replace(" ", ""))
ok("hid_input_fields", "long item is skipped", "fe020011aa 0501 0930 75089501 8102".replace(" ", ""))
err("hid_input_fields", "truncated item", "2620")
err("hid_input_fields", "end collection without a collection", "c0")
err("hid_input_fields", "pop without push", "b4")
tf = hid_input_fields(TOUCH)
ok("hid_read", "touch x (captured descriptor)", {"report": "019001 8002".replace(" ", ""), "field": tf[1]})
ok("hid_read", "touch tip bit", {"report": "019001 8002".replace(" ", ""), "field": tf[0]})
kf = hid_input_fields(KNOB)
ok("hid_read", "knob dial, signed +127 (captured)", {"report": "007f", "field": kf[2]})
ok("hid_read", "knob dial, signed -127 (captured)", {"report": "0081", "field": kf[2]})
mf = hid_input_fields(MT)
ok("hid_read", "report id matches", {"report": "01" + "01" + "3412" + "7856" + "00" + "0000" + "0000", "field": mf[1]})
ok("hid_read", "report id does not match", {"report": "02" + "01" + "3412" + "7856" + "00" + "0000" + "0000", "field": mf[1]})
err("hid_read", "report too short", {"report": "0190", "field": tf[2]})
ok("hid_touches", "CFMOTO touch down at 400,640 (captured descriptor)", {"descriptor": TOUCH, "report": "0190018002"})
ok("hid_touches", "CFMOTO touch up", {"descriptor": TOUCH, "report": "0090018002"})
ok("hid_touches", "two fingers", {"descriptor": MT, "report": "01" + "01" + "e803" + "f401" + "00" + "d007" + "b80b"})
ok("hid_touches", "knob has no touches", {"descriptor": KNOB, "report": "0000"})
ok("hid_touches", "other report id gives no touches", {"descriptor": MT, "report": "02" + "00" * 10})

# Audio packets
ah = {"payload_type": 100, "seq": 0, "timestamp": 0}
ok("seal_audio_packet", "first packet, timestamp 0, counter 0", {"key": KEY, "counter": 0, "header": ah, "payload": pat(16)})
ok("seal_audio_packet", "later packet: seq, timestamp and counter move on",
   {"key": KEY, "counter": 7, "header": {"payload_type": 100, "seq": 7, "timestamp": 7 * 352}, "payload": pat(16, 3)})
ok("seal_audio_packet", "ssrc and marker are carried",
   {"key": KEY, "counter": 1, "header": {"payload_type": 100, "seq": 65535, "timestamp": 0xFFFFFFFF, "ssrc": 0x11223344, "marker": True}, "payload": "00"})
full = pat(352 * 4, 9)
ok("seal_audio_packet", "352 stereo 16-bit frames fill one packet", {"key": KEY, "counter": 2, "header": {"payload_type": 100, "seq": 2, "timestamp": 704}, "payload": full})
err("seal_audio_packet", "empty payload", {"key": KEY, "counter": 0, "header": ah, "payload": ""})
err("seal_audio_packet", "packet over 1500 bytes", {"key": KEY, "counter": 0, "header": ah, "payload": pat(1465)})
err("seal_audio_packet", "payload type above 127", {"key": KEY, "counter": 0, "header": {"payload_type": 128, "seq": 0, "timestamp": 0}, "payload": "00"})
err("seal_audio_packet", "wrong key size", {"key": KEY[:-2], "counter": 0, "header": ah, "payload": "00"})
ap = seal_audio_packet({"key": KEY, "counter": 5, "header": {"payload_type": 100, "seq": 5, "timestamp": 1760, "ssrc": 9}, "payload": pat(32)})["data"]
ok("open_audio_packet", "nonce comes from the packet tail", {"key": KEY, "data": ap})
ok("open_audio_packet", "full packet", {"key": KEY, "data": seal_audio_packet({"key": KEY, "counter": 2, "header": {"payload_type": 100, "seq": 2, "timestamp": 704}, "payload": full})["data"]})
err("open_audio_packet", "wrong key", {"key": KEY2, "data": ap})
t = bytearray(ub(ap))
t[7] ^= 1
err("open_audio_packet", "altered timestamp fails the tag", {"key": KEY, "data": t.hex()})
t = bytearray(ub(ap))
t[3] ^= 1
ok("open_audio_packet", "sequence number is not authenticated", {"key": KEY, "data": t.hex()})
t = bytearray(ub(ap))
t[-1] ^= 1
err("open_audio_packet", "altered nonce fails the tag", {"key": KEY, "data": t.hex()})
err("open_audio_packet", "36 bytes, no payload", {"key": KEY, "data": ap[:24] + ap[-48:]})
err("open_audio_packet", "version 1", {"key": KEY, "data": "40" + ap[2:]})
ok("audio_format", "bit 15: PCM 48 kHz 16-bit stereo (the Peugeot's media format)", 32768)
ok("audio_format", "bit 23: AAC-LC 48 kHz stereo", 8388608)
ok("audio_format", "bit 2: PCM 8 kHz mono", 4)
ok("audio_format", "bit 17: PCM 48 kHz 24-bit stereo", 131072)
ok("audio_format", "bit 32: AAC-ELD 48 kHz mono", 2**32)
err("audio_format", "two bits", 32768 | 16384)
err("audio_format", "zero", 0)
err("audio_format", "bit 0 is not a format", 1)
err("audio_format", "bit 33 is not known", 2**33)

doc = {"version": "0.3.0"}
doc.update(T)
with open("tests.yaml", "w") as f:
    f.write("# Conformance cases for airplay. See SPEC.md, section Testing.\n"
            "# Generated by scripts/airplay-ref/gen_tests.py; do not edit by hand.\n")
    yaml.safe_dump(doc, f, sort_keys=False, width=100, allow_unicode=True)
print(sum(len(v) for v in T.values()), "cases")
