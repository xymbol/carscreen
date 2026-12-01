"""Generate libs/bluetooth/replay.yaml: scripted head-unit conversations for testing the phone's
iAP2 exchange offline.

Spec-side tooling. Link SYNs are the CFMOTO dash's and the 2025 Peugeot's, byte for byte, from
carjack's tests (https://github.com/cfraz89/carjack, MIT or Apache-2.0), with credit. Head-unit
messages are built to libs/iap2 formats; certificates and signatures are synthetic (no Apple
material). Run from a scratch directory:
  uv run --no-project --with pyyaml python -I gen_replay.py
"""
import yaml


def s(text):  # libs/iap2 encode_string: UTF-8 plus a NUL
    return (text.encode() + b"\0").hex()


def u(value, size):
    return value.to_bytes(size, "big").hex()


def ids(*xs):
    return "".join(u(x, 2) for x in xs)


def group(params):  # libs/iap2 encode_group
    out = ""
    for p in params:
        data = bytes.fromhex(p["data"])
        out += u(4 + len(data), 2) + u(p["id"], 2) + data.hex()
    return out


def P(i, data):
    return {"id": i, "data": data}


BT = "02:11:22:33:44:55"
SENT_BY_HU = ids(0x1D01, 0xAA01, 0xAA03, 0xAA06, 0x4301, 0x5703)
ACCEPTS_ALL = ids(0x1D00, 0x1D02, 0xAA00, 0xAA02, 0xAA05, 0x4E09, 0x4E0A, 0x4E0B, 0x4E0D, 0x4300, 0x5702)
ACCEPTS_OLD = ids(0x1D00, 0x1D02, 0xAA00, 0xAA02, 0xAA05, 0x4E0A, 0x4E0B, 0x4E0D, 0x5702)
# Synthetic certificate-shaped blobs: only the presence of the EC OID prefix matters.
ECC_CERT = "3082011f" + "06092a864886f70d010702" + "06082a8648ce3d040302" + "00" * 32
RSA_CERT = "3082011f" + "06092a864886f70d010702" + "06092a864886f70d010105" + "00" * 32
SIGNATURE = "5a" * 64

ident = {"send": {"id": "1d01", "params": [P(0, s("Test Head Unit")), P(6, SENT_BY_HU), P(7, ACCEPTS_ALL)]}}
ident_old = {"send": {"id": "1d01", "params": [P(0, s("Old Head Unit")), P(6, SENT_BY_HU), P(7, ACCEPTS_OLD)]}}


def auth(cert, challenge_len, signature=SIGNATURE):
    return [
        {"expect": {"id": "aa00", "params": [P(0, "")]}},
        {"send": {"id": "aa06", "params": [P(0, s("SERIAL0001"))]}},
        {"expect": {"id": "aa00", "params": []}},
        {"send": {"id": "aa01", "params": [P(0, cert)]}},
        {"expect": {"id": "aa02", "params": [{"id": 0, "length": challenge_len}]}},
        {"send": {"id": "aa03", "params": [P(0, signature)]}},
    ]


availability = {"expect": {"id": "4300", "params": [
    P(0, group([P(0, u(0, 1))])),
    P(1, group([P(0, u(1, 1)), P(1, s(BT))])),
]}}
start_session = {"send": {"id": "4301", "params": [
    P(1, group([P(0, s("CarWiFi-1234")), P(1, s("secret-pass")), P(2, u(149, 1)),
                P(3, s("fe80::1234:56ff:fe78:9abc"))])),
    P(2, u(7000, 4)),
    P(3, s("02:11:22:33:44:55")),
    P(4, s("6f1e2d3c-4b5a-4978-8a1b-2c3d4e5f6a7b")),
    P(5, s("1.0")),
]}}
updates = [
    {"expect": {"id": "4e0b", "params": [{"id": 0, "length": 8}, {"id": 1, "length": 2}, {"id": 2, "length": 1}]}},
    {"expect": {"id": "4e0a", "params": [P(0, s("en"))]}},
    {"expect": {"id": "4e0d", "params": [P(0, u(1, 1))]}},
]
full_result = {"ssid": "CarWiFi-1234", "passphrase": "secret-pass", "channel": 149,
               "ipv6": "fe80::1234:56ff:fe78:9abc", "port": 7000,
               "homekit_id": "6f1e2d3c-4b5a-4978-8a1b-2c3d4e5f6a7b"}

SYN = "0101100003e801f40f00020002"  # CFMOTO 1000MT-X (captured): control session id 2

PEUGEOT_SYN = "0105100007d001f41e050a0001"  # 2025 Peugeot (captured 2026-11-22): control session 10

scenarios = [
    {"name": "auth first: Peugeot SYN, ECC certificate, CarPlayStartSession",
     "order": "auth-first", "syn": PEUGEOT_SYN, "control_session_id": 10,
     "steps": auth(ECC_CERT, 32)
     + [{"expect": {"id": "aa05", "params": []}},
        {"expect": {"id": "1d00", "params": []}}, ident, {"expect": {"id": "1d02", "params": []}},
        {"expect": {"id": "4e09", "params": [{"id": 0, "kind": "string"}]}},
        availability, start_session] + updates,
     "result": full_result},
    {"name": "modern head unit, ECC certificate, CarPlayStartSession",
     "order": "identification-first", "syn": SYN, "control_session_id": 2,
     "steps": [{"expect": {"id": "1d00", "params": []}}, ident, {"expect": {"id": "1d02", "params": []}}]
     + auth(ECC_CERT, 32)
     + [{"expect": {"id": "aa05", "params": []}},
        {"expect": {"id": "4e09", "params": [{"id": 0, "kind": "string"}]}},
        availability, start_session] + updates
     + [start_session],  # a repeat only gets acknowledged: no further messages
     "result": full_result},
    {"name": "RSA certificate gets a 20-byte challenge",
     "order": "identification-first", "syn": SYN, "control_session_id": 2,
     "steps": [{"expect": {"id": "1d00", "params": []}}, ident, {"expect": {"id": "1d02", "params": []}}]
     + auth(RSA_CERT, 20)
     + [{"expect": {"id": "aa05", "params": []}},
        {"expect": {"id": "4e09", "params": [{"id": 0, "kind": "string"}]}},
        availability, start_session] + updates,
     "result": full_result},
    {"name": "older head unit: no 4300 or 4e09 accepted, flat Wi-Fi details",
     "order": "identification-first", "syn": SYN, "control_session_id": 2,
     "steps": [{"expect": {"id": "1d00", "params": []}}, ident_old, {"expect": {"id": "1d02", "params": []}}]
     + auth(ECC_CERT, 32)
     + [{"expect": {"id": "aa05", "params": []}},
        {"expect": {"id": "5702", "params": []}},
        {"send": {"id": "5703", "params": [P(1, s("OldCarWiFi")), P(2, s("old-pass"))]}}] + updates,
     "result": {"ssid": "OldCarWiFi", "passphrase": "old-pass", "channel": None, "ipv6": None,
                "port": None, "homekit_id": None}},
    {"name": "empty signature: the phone stops before AuthenticationSucceeded",
     "order": "identification-first", "syn": SYN, "control_session_id": 2,
     "steps": [{"expect": {"id": "1d00", "params": []}}, ident, {"expect": {"id": "1d02", "params": []}}]
     + auth(ECC_CERT, 32, signature=""),
     "result": None},
]

doc = {"version": "0.2.0", "bluetooth_address": BT, "scenarios": scenarios}
with open("replay.yaml", "w") as f:
    f.write("# Scripted head-unit conversations for libs/bluetooth. See SPEC.md, section Testing.\n"
            "# Generated by scripts/bluetooth-ref/gen_replay.py; do not edit by hand.\n")
    yaml.safe_dump(doc, f, sort_keys=False, width=100)
print(len(scenarios), "scenarios")
