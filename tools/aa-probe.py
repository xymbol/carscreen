#!/usr/bin/python3
"""Android Auto probe: does this car accept a phone certificate we made ourselves?

Plays the phone just far enough to find out. Over Bluetooth it connects to the car's wireless
Android Auto service, answers the version request and takes the Wi-Fi details. It then joins the
car's Wi-Fi (scripts/apply-car-wifi.sh), opens the session, completes the in-band TLS handshake
with a self-signed certificate and reads the car's verdict (AUTH_COMPLETE: 0 accepted, anything
else refused). It says goodbye and puts the Wi-Fi back. No video, audio or input.

Facts about the protocol come from reading other projects for behaviour (AARE's notes and the
aasdk message definitions, both GPL-3.0; see NOTES.md "Android Auto"). No vendor key is used or shipped: the
certificate is generated on first run, or given with --cert and --key.

  tools/aa-probe.py <CAR-ADDR>            the whole probe against a paired car
  tools/aa-probe.py --tcp HOST:PORT       skip Bluetooth and Wi-Fi (a bench head unit)
  tools/aa-probe.py --selftest            run against a head unit stub inside this process

The laptop loses its Wi-Fi connection while the probe is on the car's network.
"""
import argparse
import glob
import os
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
import uuid
import warnings

AA_UUID = "4de17a00-52cb-11e6-bdf4-0800200c9a66"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
STATE = os.path.join(os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state")),
                     "carscreen", "aa-probe")

# Wireless bring-up messages on RFCOMM: [u16 length][u16 id][protobuf].
W_START_REQUEST, W_INFO_REQUEST, W_INFO_RESPONSE = 1, 2, 3
W_VERSION_REQUEST, W_VERSION_RESPONSE, W_CONNECTION_STATUS, W_START_RESPONSE = 4, 5, 6, 7
W_PING_REQUEST, W_PING_RESPONSE, W_REJECTION, W_SETUP_INFO = 8, 9, 10, 11
W_NAMES = {1: "WifiStartRequest", 2: "WifiInfoRequest", 3: "WifiInfoResponse",
           4: "WifiVersionRequest", 5: "WifiVersionResponse", 6: "WifiConnectionStatus",
           7: "WifiStartResponse", 8: "WifiPingRequest", 9: "WifiPingResponse",
           10: "ConnectionRejection", 11: "WifiSetupInfo"}
W_STATUS = {0: "success", 1: "unsolicited message", -1: "no compatible version",
            -2: "inaccessible channel", -3: "incorrect credentials",
            -4: "projection already started", -5: "Wi-Fi disabled", -6: "Wi-Fi not yet started",
            -7: "invalid host", -8: "no supported channels", -9: "check the phone",
            -10: "phone Wi-Fi disabled", -11: "network unavailable"}

# Session messages on channel 0: frame [channel][flags][u16 length], payload [u16 id][body].
M_VERSION_REQUEST, M_VERSION_RESPONSE, M_SSL, M_AUTH_COMPLETE, M_BYEBYE = 1, 2, 3, 4, 15
F_FIRST, F_LAST, F_ENCRYPTED = 1, 2, 8

LOG = None


def log(*parts):
    line = time.strftime("%H:%M:%S ") + " ".join(str(p) for p in parts)
    print(line, flush=True)
    if LOG:
        LOG.write(line + "\n")
        LOG.flush()


# --- protobuf, just what the probe needs -------------------------------------------------

def varint(n):
    n &= (1 << 64) - 1
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def field(number, value):
    if isinstance(value, int):
        return varint(number << 3) + varint(value)
    if isinstance(value, str):
        value = value.encode()
    return varint(number << 3 | 2) + varint(len(value)) + value


def parse(data):
    """Top-level fields as {number: [values]}; ints for varints, bytes otherwise."""
    out, i = {}, 0

    def read_varint():
        nonlocal i
        shift = n = 0
        while True:
            b = data[i]
            i += 1
            n |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                return n
    try:
        while i < len(data):
            key = read_varint()
            number, wire = key >> 3, key & 7
            if wire == 0:
                value = read_varint()
            elif wire == 2:
                size = read_varint()
                value = data[i:i + size]
                i += size
            elif wire == 1:
                value = data[i:i + 8]
                i += 8
            elif wire == 5:
                value = data[i:i + 4]
                i += 4
            else:
                break
            out.setdefault(number, []).append(value)
    except IndexError:
        pass
    return out


def first(fields, number, default=None):
    return fields.get(number, [default])[0]


def signed(n):
    if n is None:
        return None
    n &= (1 << 64) - 1
    return n - (1 << 64) if n >> 63 else n


def text(value):
    return value.decode(errors="replace") if isinstance(value, bytes) else value


def read_exact(sock, n):
    buf = b""
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("the other side closed the connection")
        buf += chunk
    return buf


# --- certificate -------------------------------------------------------------------------

def own_certificate():
    os.makedirs(STATE, mode=0o700, exist_ok=True)
    cert, key = os.path.join(STATE, "phone-cert.pem"), os.path.join(STATE, "phone-key.pem")
    if not (os.path.exists(cert) and os.path.exists(key)):
        log("making a self-signed phone certificate in", STATE)
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "365",
             "-subj", "/O=carscreen/CN=carscreen probe", "-keyout", key, "-out", cert],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.chmod(key, 0o600)
    return cert, key


# --- the session: version, TLS, verdict --------------------------------------------------

def send_frame(sock, message_id, body, flags=F_FIRST | F_LAST):
    payload = struct.pack(">H", message_id) + body
    sock.sendall(struct.pack(">BBH", 0, flags, len(payload)) + payload)


def read_frame(sock):
    channel, flags, length = struct.unpack(">BBH", read_exact(sock, 4))
    if flags & F_FIRST and not flags & F_LAST:
        read_exact(sock, 4)  # total length of a fragmented message
    return channel, flags, read_exact(sock, length)


def run_session(sock, cert, key, wait=20):
    """Returns the car's AUTH_COMPLETE status, or a string describing how it stopped."""
    sock.settimeout(wait)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    try:  # older head units: allow what they offer
        context.set_ciphers("DEFAULT:@SECLEVEL=0")
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", DeprecationWarning)
            context.minimum_version = ssl.TLSVersion.TLSv1
    except (ssl.SSLError, ValueError):
        pass
    # Python's ssl cannot ask for the head unit's certificate without also checking it, so the
    # probe does not ask. Google's phone does ask; a head unit that minds will show it here.
    context.verify_mode = ssl.CERT_NONE
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    tls = context.wrap_bio(incoming, outgoing, server_side=True)
    done = False

    def flush_tls():
        data = outgoing.read()
        if data:
            send_frame(sock, M_SSL, data)

    try:
        while True:
            channel, flags, payload = read_frame(sock)
            if flags & F_ENCRYPTED:
                incoming.write(payload)
                try:
                    payload = tls.read(65536)
                except ssl.SSLError as e:
                    return f"could not decrypt a message from the head unit: {e}"
            message_id, body = struct.unpack(">H", payload[:2])[0], payload[2:]
            if message_id == M_VERSION_REQUEST:
                major, minor = struct.unpack(">HH", body[:4])
                log(f"session: head unit protocol version {major}.{minor}")
                send_frame(sock, M_VERSION_RESPONSE, struct.pack(">HHh", major, minor, 0))
            elif message_id == M_SSL:
                incoming.write(body)
                if not done:
                    try:
                        tls.do_handshake()
                        done = True
                        log(f"session: TLS handshake finished ({tls.version()}, {tls.cipher()[0]});"
                            " waiting for the head unit's verdict")
                    except ssl.SSLWantReadError:
                        pass
                    except ssl.SSLError as e:
                        flush_tls()
                        return f"TLS handshake failed: {e}"
                flush_tls()
            elif message_id == M_AUTH_COMPLETE:
                status = signed(first(parse(body), 1, 0))
                if done:
                    try:  # goodbye, reason 1 (the user chose to leave), so the car is not left waiting
                        tls.write(struct.pack(">H", M_BYEBYE) + field(1, 1))
                        record = outgoing.read()
                        sock.sendall(struct.pack(">BBH", 0, F_FIRST | F_LAST | F_ENCRYPTED,
                                                 len(record)) + record)
                    except (ssl.SSLError, OSError):
                        pass
                return status
            else:
                log(f"session: message {message_id} on channel {channel} ({len(body)} bytes), ignored")
    except socket.timeout:
        return ("no verdict within %d s after the TLS handshake" % wait) if done else \
            "the head unit went quiet before the TLS handshake finished"
    except ConnectionError as e:
        return f"{e} ({'after' if done else 'before'} the TLS handshake finished)"


def verdict(result):
    if result == 0:
        log("RESULT: accepted. The car takes a self-made phone certificate (AUTH_COMPLETE 0).")
        return 0
    if isinstance(result, int):
        log(f"RESULT: refused. The car answered AUTH_COMPLETE {result}"
            + (" (authentication failure)." if result == -3 else "."))
        return 2
    log("RESULT: no verdict:", result)
    return 3


# --- Bluetooth: the wireless bring-up ----------------------------------------------------

def rfcomm_connect(car, timeout=30):
    """Connects to the car's Android Auto RFCOMM service through BlueZ and returns a socket."""
    import dbus
    import dbus.mainloop.glib
    import dbus.service
    from gi.repository import GLib

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SystemBus()
    loop = GLib.MainLoop()
    result = {}

    class Profile(dbus.service.Object):
        @dbus.service.method("org.bluez.Profile1", in_signature="oha{sv}", out_signature="")
        def NewConnection(self, device, fd, properties):
            result["fd"] = fd.take()
            loop.quit()

        @dbus.service.method("org.bluez.Profile1", in_signature="o", out_signature="")
        def RequestDisconnection(self, device):
            pass

        @dbus.service.method("org.bluez.Profile1", in_signature="", out_signature="")
        def Release(self):
            pass

    path = "/carscreen/aa_probe"
    profile = Profile(bus, path)
    manager = dbus.Interface(bus.get_object("org.bluez", "/org/bluez"), "org.bluez.ProfileManager1")
    manager.RegisterProfile(path, AA_UUID, {"Role": "client", "AutoConnect": False,
                                            "RequireAuthentication": True})
    adapters = [str(p) for p, i in dbus.Interface(
        bus.get_object("org.bluez", "/"), "org.freedesktop.DBus.ObjectManager"
    ).GetManagedObjects().items() if "org.bluez.Adapter1" in i]
    if not adapters:
        raise RuntimeError("no Bluetooth adapter")
    device_path = adapters[0] + "/dev_" + car.upper().replace(":", "_")
    device = dbus.Interface(bus.get_object("org.bluez", device_path), "org.bluez.Device1")

    def failed(error):
        result["error"] = str(error)
        loop.quit()

    device.ConnectProfile(AA_UUID, reply_handler=lambda: None, error_handler=failed,
                          timeout=timeout)
    GLib.timeout_add_seconds(timeout, lambda: (result.setdefault("error", "timed out"), loop.quit()))
    loop.run()
    try:
        manager.UnregisterProfile(path)
    except dbus.DBusException:
        pass
    profile.remove_from_connection()
    if "fd" not in result:
        raise RuntimeError(f"could not open the car's Android Auto service: {result.get('error')}")
    sock = socket.socket(fileno=result["fd"])
    sock.setblocking(True)
    return sock


def wpp_send(sock, lock, message_id, body=b"", quiet=False):
    with lock:
        sock.sendall(struct.pack(">HH", len(body), message_id) + body)
    if not quiet:
        log(f"bluetooth: sent {W_NAMES.get(message_id, message_id)}")


def bring_up(sock, adapter_address):
    """Runs the exchange until the car has given an address and its Wi-Fi details."""
    lock = threading.Lock()
    stop = threading.Event()
    state = {"start": None, "wifi": None, "asked_start": False}

    def pinger():
        while not stop.wait(1):
            try:
                wpp_send(sock, lock, W_PING_REQUEST, field(1, int(time.time() * 1000)), quiet=True)
            except OSError:
                return

    def ask_info():
        wpp_send(sock, lock, W_INFO_REQUEST)

    version_at = None
    sock.settimeout(1)
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline and not (state["start"] and state["wifi"]):
        try:
            length, message_id = struct.unpack(">HH", read_exact(sock, 4))
            body = read_exact(sock, length) if length else b""
        except socket.timeout:
            # A car that waits for the phone to ask: an empty start request 5 s after the versions.
            if version_at and not state["start"] and not state["asked_start"] \
                    and time.monotonic() - version_at > 5:
                state["asked_start"] = True
                wpp_send(sock, lock, W_START_REQUEST)
            continue
        fields = parse(body)
        if message_id == W_PING_RESPONSE:
            continue
        log(f"bluetooth: got {W_NAMES.get(message_id, message_id)} ({length} bytes)")
        if message_id == W_VERSION_REQUEST:
            major, minor = first(fields, 1, 1), first(fields, 2, 0)
            log(f"   head unit wireless version {major}.{minor}")
            reply = field(1, major) + field(2, minor) + field(3, uuid.uuid4().hex[:16]) + field(4, 0)
            if 3 in fields:
                reply += field(5, first(fields, 3))
            reply += field(6, field(1, str(uuid.uuid4())) + field(3, "laptop")
                           + field(4, adapter_address))
            wpp_send(sock, lock, W_VERSION_RESPONSE, reply)
            version_at = time.monotonic()
            threading.Thread(target=pinger, daemon=True).start()
        elif message_id == W_START_REQUEST:
            state["start"] = (text(first(fields, 1, b"")), first(fields, 2, 0))
            log(f"   session address {state['start'][0]}:{state['start'][1]}")
            wpp_send(sock, lock, W_START_RESPONSE, field(3, 0))
            ask_info()
        elif message_id == W_START_RESPONSE:
            status = signed(first(fields, 3, 0))
            log(f"   status {status} ({W_STATUS.get(status, 'unknown')})")
            if status == 0 and first(fields, 1):
                state["start"] = (text(first(fields, 1)), first(fields, 2, 0))
                log(f"   session address {state['start'][0]}:{state['start'][1]}")
                ask_info()
            elif status in (-4, -6):
                state["asked_start"] = False  # ask again on the next quiet spell
                version_at = time.monotonic() - 3
        elif message_id == W_INFO_RESPONSE:
            state["wifi"] = {"ssid": text(first(fields, 1, b"")), "psk": text(first(fields, 2, b"")),
                             "bssid": text(first(fields, 3, b"")), "security": first(fields, 4),
                             "ap_type": first(fields, 5)}
            log(f"   Wi-Fi ssid {state['wifi']['ssid']!r}, bssid {state['wifi']['bssid']},"
                f" security mode {state['wifi']['security']}, passphrase of"
                f" {len(state['wifi']['psk'])} characters")
        elif message_id == W_REJECTION:
            raise RuntimeError(f"the car rejected the connection, reason {first(fields, 1)}")
    if not (state["start"] and state["wifi"]):
        raise RuntimeError("the car did not give " + (
            "a session address" if not state["start"] else "its Wi-Fi details") + " within 60 s")
    return state, lambda status: wpp_send(sock, lock, W_CONNECTION_STATUS, field(1, status)), stop


def adapter_address():
    try:
        out = subprocess.run(["bluetoothctl", "show"], capture_output=True, text=True, timeout=5)
        return out.stdout.split()[1]
    except (OSError, IndexError, subprocess.TimeoutExpired):
        return "00:00:00:00:00:00"


def probe_car(car, iface, cert, key):
    log(f"connecting to the Android Auto service of {car} over Bluetooth")
    bt = rfcomm_connect(car)
    log("bluetooth: channel open")
    joined = False
    try:
        state, report, stop = bring_up(bt, adapter_address())
        wifi, (host, port) = state["wifi"], state["start"]
        log(f"switching {iface} to the car's Wi-Fi")
        joined = True
        join = subprocess.run([os.path.join(ROOT, "scripts/apply-car-wifi.sh"), wifi["ssid"],
                               wifi["psk"], iface], capture_output=True, text=True)
        if join.returncode != 0:
            report(-11)
            raise RuntimeError("could not join the car's Wi-Fi: "
                               + (join.stderr or join.stdout).strip().splitlines()[-1])
        for _ in range(20):
            if subprocess.run(["ip", "-4", "-br", "addr", "show", iface], capture_output=True,
                              text=True).stdout.split()[2:]:
                break
            time.sleep(1)
        report(0)
        result = None
        for attempt in range(3):
            try:
                tcp = socket.create_connection((host, port), timeout=10)
            except OSError as e:
                result = f"could not connect to {host}:{port}: {e}"
                log("session:", result)
                time.sleep(2)
                continue
            log(f"session: connected to {host}:{port}")
            with tcp:
                result = run_session(tcp, cert, key)
            break
        stop.set()
        return result
    finally:
        try:
            bt.close()
        except OSError:
            pass
        if joined:
            log(f"putting {iface} back")
            subprocess.run([os.path.join(ROOT, "scripts/revert-car-wifi.sh"), iface],
                           capture_output=True, text=True)


# --- a head unit stub, to check the probe itself -----------------------------------------

def selftest(cert, key):
    """A stub head unit over a socket pair: version, TLS as client, then a verdict."""
    def head_unit(sock, status):
        send_frame(sock, M_VERSION_REQUEST, struct.pack(">HH", 1, 7))
        _, _, payload = read_frame(sock)
        assert struct.unpack(">HHHh", payload) == (M_VERSION_RESPONSE, 1, 7, 0), payload
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        tls = context.wrap_bio(incoming, outgoing)
        while True:
            try:
                tls.do_handshake()
                break
            except ssl.SSLWantReadError:
                data = outgoing.read()
                if data:
                    send_frame(sock, M_SSL, data)
                _, _, payload = read_frame(sock)
                incoming.write(payload[2:])
        data = outgoing.read()
        if data:
            send_frame(sock, M_SSL, data)
        send_frame(sock, M_AUTH_COMPLETE, field(1, status))
        _, flags, record = read_frame(sock)
        incoming.write(record)
        goodbye = tls.read(100)
        assert flags & F_ENCRYPTED and goodbye == struct.pack(">H", M_BYEBYE) + b"\x08\x01", goodbye

    ok = True
    for status in (0, -3):
        ours, theirs = socket.socketpair()
        errors = []

        def guarded():
            try:
                head_unit(theirs, status)
            except Exception as e:  # noqa: BLE001 - report whatever the stub hit
                errors.append(repr(e))

        thread = threading.Thread(target=guarded, daemon=True)
        thread.start()
        result = run_session(ours, cert, key, wait=5)
        thread.join(5)
        ours.close()
        theirs.close()
        good = result == status and not errors
        ok &= good
        log(f"selftest: stub answered {status}, probe read {result!r}:",
            "ok" if good else f"FAILED {errors}")
    # The small protobuf reader and writer, including a negative status.
    fields = parse(field(1, "a") + field(2, 5288) + field(3, -3))
    ok &= (text(first(fields, 1)), first(fields, 2), signed(first(fields, 3))) == ("a", 5288, -3)
    log("selftest:", "passed" if ok else "FAILED")
    return 0 if ok else 1


def car_wifi():
    """CAR_WIFI, otherwise the first built-in (PCI) Wi-Fi card, or None."""
    if os.environ.get("CAR_WIFI"):
        return os.environ["CAR_WIFI"]
    for d in sorted(glob.glob("/sys/class/net/*/wireless")):
        d = os.path.dirname(d)
        if os.path.basename(os.path.realpath(os.path.join(d, "device/subsystem"))) == "pci":
            return os.path.basename(d)
    return None


def main():
    global LOG
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("car", nargs="?", help="the car's Bluetooth address (it must be paired)")
    ap.add_argument("--tcp", metavar="HOST:PORT", help="probe a head unit directly over TCP")
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--iface", default=car_wifi(), help="default: CAR_WIFI or the built-in Wi-Fi card")
    ap.add_argument("--cert", help="phone certificate (PEM); default: a generated self-signed one")
    ap.add_argument("--key", help="its private key (PEM)")
    args = ap.parse_args()
    os.makedirs(STATE, mode=0o700, exist_ok=True)
    LOG = open(os.path.join(STATE, time.strftime("%Y%m%d-%H%M%S.log")), "w")
    if bool(args.cert) != bool(args.key):
        ap.error("--cert and --key go together")
    cert, key = (args.cert, args.key) if args.cert else own_certificate()
    if args.selftest:
        return selftest(cert, key)
    try:
        if args.tcp:
            host, _, port = args.tcp.rpartition(":")
            with socket.create_connection((host, int(port)), timeout=10) as tcp:
                log(f"session: connected to {args.tcp}")
                return verdict(run_session(tcp, cert, key))
        if not args.car:
            ap.error("give the car's Bluetooth address, --tcp or --selftest")
        if not args.iface:
            ap.error("no built-in Wi-Fi card: pass --iface or set CAR_WIFI")
        return verdict(probe_car(args.car, args.iface, cert, key))
    except (RuntimeError, OSError) as e:
        log("STOPPED:", e)
        return 3
    finally:
        log("log:", LOG.name)


if __name__ == "__main__":
    sys.exit(main())
