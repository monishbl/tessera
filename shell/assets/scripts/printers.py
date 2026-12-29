#!/usr/bin/env python3
"""Printers (Settings → Printers; host-system's printers.rs), with CUPS as it
is on this computer: Tessera never writes a file of CUPS' own.

  printers.py status            one JSON object: what's set up, the printers
                                with their state, the jobs waiting, your jobs
                                that failed lately
  printers.py find              one JSON object: printers on the network
                                (mDNS, through Avahi) and on USB, each with
                                what it takes ("kind": "ready" | "setup" |
                                "driver")
  printers.py add --uri=U --name=N [--location=L]
  printers.py add --address=A   a driverless printer (IPP Everywhere,
                                AirPrint), found or by its address
  printers.py remove NAME | default NAME | test NAME | resume NAME
  printers.py cancel JOB | retry JOB
                                each: {"ok", "error"}

Reading is IPP to CUPS itself (over its local socket, or the server
client.conf names), so a printer's or a document's name can hold anything.
Changing is CUPS' own tools (lpadmin, lp, cancel), always as a list of
arguments, never through a shell, and never waiting for a password: CUPS lets
the groups in its SystemGroup (wheel, on Arch) change printers at this
computer, and others are told it takes an administrator.

A printer added here is not shared with the network. Names and addresses from
the network are untrusted: cleaned for showing, checked before they're used.

TESSERA_SYSTEM_ROOT moves /sys, /etc and /run somewhere else (tests).
"""
import concurrent.futures
import getpass
import grp
import http.client
import ipaddress
import json
import os
import pwd
import re
import shutil
import socket
import struct
import subprocess
import sys
import time
import urllib.parse

ROOT = os.environ.get("TESSERA_SYSTEM_ROOT", "/")
SOCKET = "/run/cups/cups.sock"
# (cups-filters' page, which names the printer and what it can do)
TEST_PAGES = ("/usr/share/cups/data/testprint", "/usr/share/cups/data/default-testpage.pdf")
FAILED_WITHIN = 15 * 60  # (s: an older failure isn't news)


def path(p):
    return os.path.join(ROOT, p.lstrip("/"))


def read(p):
    try:
        with open(p, errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def clean(text, limit=120):
    """Text from a printer or the network as one plain line."""
    text = "".join(c if c.isprintable() else " " for c in str(text or ""))
    return " ".join(text.split())[:limit]


# ── IPP (RFC 8010): enough to ask CUPS and printers what they are ────────
GET_JOBS, GET_PRINTER, CUPS_DEFAULT, CUPS_PRINTERS = 0x000A, 0x000B, 0x4001, 0x4002
OPERATION, JOB, END, PRINTER = 0x01, 0x02, 0x03, 0x04
INTEGER, BOOLEAN, ENUM, NAME, KEYWORD, URI, CHARSET, LANGUAGE = 0x21, 0x22, 0x23, 0x42, 0x44, 0x45, 0x47, 0x48


class Unreachable(Exception):
    pass


def ipp_request(op, attrs, version=(2, 0)):
    out = struct.pack(">BBHIB", version[0], version[1], op, 1, OPERATION)
    for tag, name, values in [(CHARSET, "attributes-charset", ["utf-8"]), (LANGUAGE, "attributes-natural-language", ["en"])] + attrs:
        for i, v in enumerate(values):
            n = name.encode() if i == 0 else b""
            v = struct.pack(">i", v) if tag in (INTEGER, ENUM) else (b"\1" if v else b"\0") if tag == BOOLEAN else str(v).encode()
            out += struct.pack(">BH", tag, len(n)) + n + struct.pack(">H", len(v)) + v
    return out + bytes([END])


def ipp_answer(data):
    """(status, [(group tag, {name: [values]})]); ValueError when it isn't IPP."""
    if len(data) < 9:
        raise ValueError("too short")
    status, at = struct.unpack(">H", data[2:4])[0], 8
    groups, last, depth = [], None, 0

    def take(n):
        nonlocal at
        if at + n > len(data):
            raise ValueError("cut short")
        at += n
        return data[at - n:at]

    while True:
        tag = take(1)[0]
        if tag == END:
            return status, groups
        if tag < 0x10:
            groups.append((tag, {}))
            last, depth = None, 0
            continue
        name = take(struct.unpack(">H", take(2))[0]).decode("utf-8", "replace")
        value = take(struct.unpack(">H", take(2))[0])
        # (a collection's members aren't read: nothing here needs one)
        if tag == 0x34:
            depth += 1
        if tag == 0x37:
            depth -= 1
        if depth or tag in (0x34, 0x37) or not groups:
            continue
        if name:
            last = groups[-1][1].setdefault(name, [])
        if last is None:
            raise ValueError("a value without a name")
        if tag in (INTEGER, ENUM) and len(value) == 4:
            last.append(struct.unpack(">i", value)[0])
        elif tag == BOOLEAN:
            last.append(value != b"\0")
        elif tag in (0x35, 0x36) and len(value) >= 4:  # (text with its language)
            n = struct.unpack(">H", value[:2])[0]
            last.append(value[4 + n:].decode("utf-8", "replace"))
        elif tag >= 0x40:
            last.append(value.decode("utf-8", "replace"))


class Local(http.client.HTTPConnection):
    """HTTP over CUPS' local socket"""

    def __init__(self, where, timeout):
        super().__init__("localhost", timeout=timeout)
        self.where = where

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.where)


def server():
    """Where CUPS is, as its own tools find it: CUPS_SERVER, client.conf's
    ServerName (yours, then the system's), else this computer's socket.
    A path, or (host, port)."""
    name = os.environ.get("CUPS_SERVER", "")
    for f in (os.path.expanduser("~/.cups/client.conf"), path("/etc/cups/client.conf")):
        if not name:
            m = re.search(r"^\s*ServerName\s+(\S+)", read(f), re.M | re.I)
            name = m[1] if m else ""
    if not name:
        return path(SOCKET)
    if name.startswith("/"):
        return name
    u = urllib.parse.urlsplit("//" + name)
    try:
        return u.hostname or "localhost", u.port or 631
    except ValueError:
        return u.hostname or "localhost", 631


def ask(where, op, attrs, resource="/", timeout=8):
    """One IPP request: the answer's groups. Unreachable when nobody answers."""
    conn = Local(where, timeout) if isinstance(where, str) else http.client.HTTPConnection(where[0], where[1], timeout=timeout)
    try:
        conn.request("POST", resource, ipp_request(op, attrs), {"Content-Type": "application/ipp"})
        r = conn.getresponse()
        data = r.read(16 << 20)
        if r.status != 200:
            raise Unreachable(f"HTTP {r.status}")
        return ipp_answer(data)
    except (OSError, http.client.HTTPException, ValueError) as e:
        raise Unreachable(str(e)) from e
    finally:
        conn.close()


# ── What CUPS says ──────────────────────────────────────────────────────
NO_ANSWER = "It isn't answering: check it's on and connected"
# A printer's own word for its trouble → ours, worst first. (The -report,
# -warning and -error ends are how bad it is: only an error, or a word with
# no end, stops printing)
TROUBLE = [("media-jam", "Paper jam"), ("cover-open", "A cover is open"), ("door-open", "A door is open"),
           ("interlock-open", "A cover is open"), ("media-empty", "Out of paper"), ("media-needed", "Needs paper"),
           ("input-tray-missing", "A paper tray is missing"), ("output-area-full", "The output tray is full"),
           ("toner-empty", "Out of toner"), ("marker-supply-empty", "Out of ink or toner"), ("marker-waste-full", "The waste container is full"),
           ("offline", NO_ANSWER), ("timed-out", NO_ANSWER),
           ("shutdown", "It's off"), ("cups-missing-filter", "Its driver is missing"), ("cups-insecure-filter", "Its driver was refused"),
           ("toner-low", "Toner is low"), ("marker-supply-low", "Ink or toner is low"), ("media-low", "Paper is low")]


# CUPS keeps trying a printer that's off or away and calls that printing, with
# no reason, only one of these (its ipp and socket backends; seen with 2.4.21).
# In another system language only connecting-to-device tells it
UNREACHED = ("The printer may not exist or is unavailable at this time.", "The printer is not responding.",
             "The printer is unreachable at this time.")
UNREACHED_AFTER = 30  # seconds: one waking up answers sooner


def unreached(a):
    """A document sent to its printer for a while that hasn't got there"""
    took = first(a, "job-printer-up-time", 0), first(a, "time-at-processing", 0)
    if first(a, "job-state", 3) != 5 or not all(isinstance(t, int) and t for t in took) or took[0] - took[1] < UNREACHED_AFTER:
        return False
    return first(a, "job-printer-state-message") in UNREACHED or "connecting-to-device" in a.get("job-printer-state-reasons", [])


def trouble(reasons):
    """(what's wrong in words, whether it stops printing); ("", False)"""
    found = ("", False)
    for word, said in TROUBLE:
        for r in reasons:
            m = re.fullmatch(re.escape(word) + r"(?:-(report|warning|error))?", r)
            if not m:
                continue
            stops = m[1] in (None, "error") and not word.endswith("-low") or word in ("offline", "timed-out", "shutdown")
            if stops:
                return said, True
            if not found[0]:
                found = (said, False)
    return found


def first(a, k, d=""):
    v = a.get(k) or [d]
    return v[0]


def printer(a, default):
    reasons = [r for r in a.get("printer-state-reasons", []) if isinstance(r, str) and r != "none"]
    state = {4: "printing", 5: "stopped"}.get(first(a, "printer-state", 3), "idle")
    said, stops = trouble(reasons)
    name = str(first(a, "printer-name"))
    return {"name": name, "info": clean(first(a, "printer-info")) or clean(name), "location": clean(first(a, "printer-location")),
            "model": clean(first(a, "printer-make-and-model")), "state": state, "accepting": bool(first(a, "printer-is-accepting-jobs", True)),
            "trouble": said, "stops": stops, "message": clean(first(a, "printer-state-message"), 200),
            "uri": str(first(a, "device-uri")), "jobs": 0, "default": name == default}


def job(a, me):
    user = str(first(a, "job-originating-user-name"))
    name = clean(first(a, "job-name"))
    return {"id": first(a, "job-id", 0), "printer": urllib.parse.unquote(str(first(a, "job-printer-uri")).rsplit("/", 1)[-1]),
            "name": name if name and name.lower() not in ("unknown", "withheld") else "Document",
            "state": {4: "held", 5: "printing", 6: "stopped", 7: "cancelled", 8: "failed", 9: "done"}.get(first(a, "job-state", 3), "waiting"),
            "message": clean(first(a, "job-printer-state-message"), 200), "user": clean(user), "mine": user == me,
            "kb": first(a, "job-k-octets", 0), "at": next((t for t in (first(a, "time-at-completed", 0), first(a, "time-at-creation", 0)) if isinstance(t, int) and t), 0),
            "unreached": unreached(a)}


PRINTER_ATTRS = ["printer-name", "printer-info", "printer-location", "printer-make-and-model", "printer-state", "printer-state-reasons",
                 "printer-state-message", "printer-is-accepting-jobs", "device-uri"]
JOB_ATTRS = ["job-id", "job-name", "job-state", "job-printer-state-message", "job-printer-uri", "job-originating-user-name", "job-k-octets", "time-at-completed",
             "time-at-creation", "time-at-processing", "job-printer-up-time", "job-printer-state-reasons"]


def own_default():
    """Your own default printer (lpoptions -d), which apps take before CUPS'"""
    for f in (os.path.expanduser("~/.cups/lpoptions"), path("/etc/cups/lpoptions")):
        m = re.search(r"^Default\s+([^\s/]+)", read(f), re.M | re.I)
        if m:
            return m[1]
    return ""


def queues(where, me):
    """CUPS' printers, the jobs waiting and your failed ones."""
    # (its groups are only the printers' or jobs' own; an empty list is
    # "not found", which isn't an error here)
    who = (NAME, "requesting-user-name", [me])
    _, g = ask(where, CUPS_PRINTERS, [who, (KEYWORD, "requested-attributes", PRINTER_ATTRS)])
    raw = [a for t, a in g if t == PRINTER and a.get("printer-name")]
    names = {str(first(a, "printer-name")) for a in raw}
    default = own_default()
    if default not in names:
        _, g = ask(where, CUPS_DEFAULT, [who, (KEYWORD, "requested-attributes", ["printer-name"])])
        default = next((str(first(a, "printer-name")) for t, a in g if t == PRINTER), "")
    printers = [printer(a, default) for a in raw]

    def jobs(which, mine, limit):
        _, g = ask(where, GET_JOBS, [(URI, "printer-uri", ["ipp://localhost/"]), who, (INTEGER, "limit", [limit]), (KEYWORD, "requested-attributes", JOB_ATTRS),
                                     (KEYWORD, "which-jobs", [which]), (BOOLEAN, "my-jobs", [mine])])
        return [job(a, me) for t, a in g if t == JOB and first(a, "job-id", 0)]

    waiting = jobs("not-completed", False, 100)
    now = time.time()
    failed = [j for j in jobs("completed", True, 20) if j["state"] == "failed" and 0 <= now - j["at"] + 60 <= FAILED_WITHIN + 60]
    for p in printers:
        own = [j for j in waiting if j["printer"] == p["name"]]
        p["jobs"] = len(own)
        if not p["stops"] and any(j["unreached"] for j in own):
            p["trouble"], p["stops"] = NO_ANSWER, True
    return sorted(printers, key=lambda p: (not p["default"], p["info"].lower())), waiting, failed


def admin_groups():
    """CUPS' SystemGroup (its file is root's on some systems: Arch's own then)"""
    m = re.search(r"^\s*SystemGroup\s+(.+)$", read(path("/etc/cups/cups-files.conf")), re.M)
    return m[1].split() if m else ["sys", "root", "wheel", "lpadmin"]


def is_admin():
    if os.getuid() == 0:
        return True
    try:
        me = pwd.getpwuid(os.getuid())
        mine = {grp.getgrgid(g).gr_name for g in os.getgrouplist(me.pw_name, me.pw_gid)}
    except (KeyError, OSError):
        return False
    return bool(mine & set(admin_groups()))


def hosts_mdns(text):
    """nsswitch.conf's hosts line finds .local names through Avahi"""
    m = re.search(r"^\s*hosts:(.*)$", text, re.M)
    return bool(m and re.search(r"\bmdns\w*", m[1].split("#")[0]))


def status():
    where = server()
    out = {"installed": bool(shutil.which("lpadmin")), "on": False, "admin": is_admin(), "remote": not isinstance(where, str),
           "mdns": hosts_mdns(read(path("/etc/nsswitch.conf"))), "ippUsb": bool(shutil.which("ipp-usb")),
           "printers": [], "jobs": [], "failed": [], "error": ""}
    if isinstance(where, str) and not os.path.exists(where):
        return out
    try:
        out["printers"], out["jobs"], out["failed"] = queues(where, getpass.getuser())
        out["on"] = True
    except Unreachable:
        out["error"] = "The print service isn't answering."
    return out


# ── Finding printers ────────────────────────────────────────────────────
def unescape(s):
    """avahi-browse -p's names: \\DDD (a byte) and \\x (that character)"""
    out, i, raw = bytearray(), 0, s.encode()
    while i < len(raw):
        if raw[i] == 0x5C and i + 1 < len(raw):
            d = raw[i + 1:i + 4]
            if len(d) == 3 and d.isdigit() and int(d) < 256:
                out.append(int(d))
                i += 4
                continue
            out.append(raw[i + 1])
            i += 2
            continue
        out.append(raw[i])
        i += 1
    return out.decode("utf-8", "replace")


def browsed(text):
    """avahi-browse -rpk's resolved lines: [{name, type, host, address, port, txt}]"""
    out = []
    for line in text.splitlines():
        f = line.split(";", 9)
        if len(f) < 9 or f[0] != "=" or not f[8].isdigit() or not 0 < int(f[8]) < 65536:
            continue
        txt = {}
        for m in re.finditer(r'"((?:[^"\\]|\\.)*)"', f[9] if len(f) > 9 else ""):
            k, _, v = unescape(m[1]).partition("=")
            txt.setdefault(k.lower(), v)
        out.append({"name": unescape(f[3]), "type": f[4], "host": f[6].rstrip("."), "address": f[7], "port": int(f[8]), "txt": txt})
    return out


HOST = re.compile(r"(?=.{1,253}\Z)[A-Za-z0-9_](?:[A-Za-z0-9_-]{0,62})(?:\.[A-Za-z0-9_](?:[A-Za-z0-9_-]{0,62}))*\Z")
DRIVERLESS = ("image/urf", "image/pwg-raster", "application/pdf")


def host_ok(h):
    try:
        ipaddress.ip_address(h)
        return True
    except ValueError:
        return bool(HOST.match(h))


def uri_of(scheme, host, port, resource):
    """ipp://host:port/path from checked parts ("" when one isn't fit)"""
    if scheme not in ("ipp", "ipps") or not host_ok(host) or not 0 < port < 65536:
        return ""
    h = f"[{host}]" if ":" in host else host
    return f"{scheme}://{h}:{port}/" + urllib.parse.quote(resource.lstrip("/"), safe="/-._~%?=&")


def uri_ok(uri):
    """An address `add` takes: one uri_of made"""
    try:
        u = urllib.parse.urlsplit(uri)
        return u.scheme in ("ipp", "ipps") and not u.username and not u.fragment and bool(u.hostname) and \
            uri == uri_of(u.scheme, u.hostname if ":" in u.hostname else uri.split("://", 1)[1].split("/", 1)[0].rsplit(":", 1)[0], u.port or 0, u.path + ("?" + u.query if u.query else ""))
    except ValueError:
        return False


# The package with the driver, for makers' older printers (USB vendor, a word
# in its name): Arch's own, or the AUR's
DRIVERS = [("03f0", ("hp", "hewlett"), "hplip"), ("04b8", ("epson",), "epson-inkjet-printer-escpr (AUR)"),
           ("04a9", ("canon",), "cnijfilter2 (AUR)"), ("04f9", ("brother",), "brlaser (AUR)"), ("04e8", ("samsung",), "splix (AUR)")]


def driver_hint(name, vendor=""):
    words = name.lower().split()
    for v, makers, package in DRIVERS:
        if v == vendor or any(w in makers for w in words):
            return package
    return ""


def on_network(entries):
    """One entry per printer from the browsed services (the same one answers
    on each network and address, and as ipp, ipps and older ways)."""
    found = {}
    for e in entries:
        t, txt = e["type"], e["txt"]
        name = clean(e["name"], 100)
        if not name:
            continue
        loop = e["host"] == "localhost" or e["address"] == "::1" or e["address"].startswith("127.")
        p = found.setdefault(name, {"name": name, "model": "", "location": "", "where": "usb" if loop else "network", "uri": "", "backup": "", "kind": "driver", "host": e["host"]})
        p["model"] = p["model"] or clean(txt.get("ty", ""))
        p["location"] = p["location"] or clean(txt.get("note", ""))
        if t not in ("_ipp._tcp", "_ipps._tcp"):
            continue
        formats = [x.strip().lower() for x in txt.get("pdl", "").split(",")]
        if not ("urf" in txt or any(f in DRIVERLESS for f in formats)):
            continue
        uri = uri_of("ipps" if t == "_ipps._tcp" else "ipp", "localhost" if loop else e["host"], e["port"], txt.get("rp") or "ipp/print")
        if not uri:
            continue
        p["kind"] = "ready"
        # (encrypted when it offers that; the plain one if that doesn't work)
        if t == "_ipps._tcp":
            p["uri"], p["backup"] = uri, p["backup"] or (p["uri"] if p["uri"].startswith("ipp:") else "")
        elif p["uri"].startswith("ipps:"):
            p["backup"] = p["backup"] or uri
        else:
            p["uri"] = p["uri"] or uri
    return list(found.values())


def on_usb():
    """Printers on USB, by their interfaces: 07/01/04 (and HP's own ff/09/01)
    is IPP over USB, driverless through ipp-usb; any other 07 takes its
    maker's driver."""
    base, out = path("/sys/bus/usb/devices"), []
    for d in sorted(os.listdir(base)) if os.path.isdir(base) else []:
        dev = os.path.join(base, d)
        if ":" in d or not os.path.isfile(os.path.join(dev, "idVendor")):
            continue
        g = lambda *f: read(os.path.join(dev, *f)).strip()
        vendor = g("idVendor").lower()
        # (the interfaces are beside the device in /sys/bus/usb/devices, and inside its own folder)
        ifs = {tuple(g(i, k).lower() for k in ("bInterfaceClass", "bInterfaceSubClass", "bInterfaceProtocol")) for i in os.listdir(dev) if i.startswith(d + ":")}
        ipp = ("07", "01", "04") in ifs or (vendor == "03f0" and ("ff", "09", "01") in ifs)
        if not ipp and not any(i[0] == "07" for i in ifs):
            continue
        maker, model = clean(g("manufacturer")), clean(g("product"))
        name = model if not maker or model.lower().startswith(maker.lower().split()[0]) else f"{maker} {model}"
        out.append({"name": name or "USB printer", "model": model, "location": "", "where": "usb", "uri": "", "backup": "", "host": "",
                    "kind": "setup" if ipp else "driver", "vendor": vendor, "serial": g("serial")})
    return out


def same(p, uris):
    """Is this found printer one CUPS has already?"""
    for u in uris:
        low = urllib.parse.unquote(u).lower()
        if any(x and x.lower() == low for x in (p["uri"], p["backup"])):
            return True
        if low.startswith("dnssd://") and low.startswith("dnssd://" + p["name"].lower() + "._"):
            return True
        if p["where"] == "network" and p["host"] and p["host"].lower() == (urllib.parse.urlsplit(u).hostname or ""):
            return True
        if p.get("serial") and low.startswith("usb://") and "serial=" + p["serial"].lower() in low:
            return True
    return False


def find(run=subprocess.run):
    services = ["_ipp._tcp", "_ipps._tcp", "_pdl-datastream._tcp", "_printer._tcp"]

    def browse(t):
        try:
            return run(["avahi-browse", "-rptk", t], capture_output=True, text=True, errors="replace", timeout=12, stdin=subprocess.DEVNULL).stdout or ""
        except subprocess.TimeoutExpired as e:
            return (e.stdout or b"").decode("utf-8", "replace") if isinstance(e.stdout, bytes) else e.stdout or ""
        except OSError:
            return ""

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        found = on_network([e for text in pool.map(browse, services) for e in browsed(text)])
    usb = on_usb()
    # (once ipp-usb runs, its printers answer on this computer's own address)
    through = any(p["where"] == "usb" for p in found)
    found += [p for p in usb if p["kind"] == "driver" or not through]
    try:
        have = [p["uri"] for p in queues(server(), getpass.getuser())[0]]
    except Unreachable:
        have = []
    out = []
    for p in found:
        if same(p, have):
            continue
        if p["kind"] == "driver":
            p["driver"] = driver_hint(p["name"] + " " + p["model"], p.get("vendor", ""))
        out.append({k: p.get(k, "") for k in ("name", "model", "location", "where", "uri", "backup", "kind", "driver")})
    return {"found": sorted(out, key=lambda p: (p["kind"] == "driver", p["name"].lower())), "avahi": bool(shutil.which("avahi-browse")),
            "ippUsb": bool(shutil.which("ipp-usb"))}


# ── Changing (CUPS' own tools) ──────────────────────────────────────────
class Failed(Exception):
    pass


def tool(cmd, run=subprocess.run, timeout=30):
    """One of CUPS' tools: nothing to type into and no terminal, so one that
    wants a password fails instead of waiting."""
    try:
        r = run(cmd, capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL, start_new_session=True,
                env=dict(os.environ, LC_ALL="C.UTF-8", LANGUAGE=""))
    except FileNotFoundError as e:
        raise Failed("CUPS, which does the printing, isn't installed.") from e
    except subprocess.TimeoutExpired as e:
        raise Failed("The printer didn't answer in time. Check it's on, then try again.") from e
    except OSError as e:
        raise Failed(clean(e, 200)) from e
    if r.returncode == 0:
        return r.stdout
    said = clean(((r.stderr or r.stdout or "").strip().splitlines() or [""])[-1], 200)
    low = said.lower()
    if any(w in low for w in ("forbidden", "unauthorized", "not authorized", "password for", "not allowed")):
        raise Failed("This takes an administrator of this computer.")
    raise Failed(re.sub(r"^[a-z]+:\s*(Error -\s*)?", "", said) or "The print service refused it.")


def queue_name(info, taken):
    """A CUPS name (no spaces, slashes or #) from what the printer calls itself"""
    base = re.sub(r"[^A-Za-z0-9]+", "_", info).strip("_")[:60] or "Printer"
    low, name, n = {t.lower() for t in taken}, base, 2
    while name.lower() in low:
        name, n = f"{base}_{n}", n + 1
    return name


def known(name):
    """The printer as CUPS has it (only its own names go on to a tool)"""
    try:
        printers = queues(server(), getpass.getuser())[0]
    except Unreachable as e:
        raise Failed("The print service isn't answering.") from e
    p = next((p for p in printers if p["name"] == name), None)
    if not p or name.startswith("-"):
        raise Failed("That printer isn't there any more.")
    return p, printers


def by_address(text):
    """What's at an address someone typed: (addresses to try, its name)"""
    text = text.strip()
    if "://" in text:
        if not text.startswith(("ipp://", "ipps://")):
            raise Failed("Give the printer's name or IP address, or an address that starts with ipp://.")
        u = urllib.parse.urlsplit(text)
        scheme, rest = [u.scheme], (u.path or "/ipp/print")
    else:
        u = urllib.parse.urlsplit("//" + (f"[{text}]" if text.count(":") > 1 and not text.startswith("[") else text))
        scheme, rest = ["ipps", "ipp"], u.path if u.path.strip("/") else "/ipp/print"
    try:
        host, port = u.hostname or "", u.port or 631
    except ValueError:
        host, port = "", 631
    uris = [x for x in (uri_of(s, host, port, rest) for s in scheme) if x]
    if not uris or u.username:
        raise Failed("That isn't a printer's address. It looks like 192.168.1.20 or printer.local.")
    try:
        _, g = ask((host, port), GET_PRINTER, [(URI, "printer-uri", [uri_of("ipp", host, port, rest)]),
                                               (KEYWORD, "requested-attributes", ["printer-info", "printer-name", "printer-make-and-model", "document-format-supported"])],
                   resource=rest, timeout=6)
    except Unreachable:
        # (one that only takes encrypted connections: lpadmin finds out)
        return uris, host
    a = next((a for t, a in g if t == PRINTER), {})
    formats = [str(f).lower() for f in a.get("document-format-supported", [])]
    if formats and not any(f in DRIVERLESS for f in formats):
        raise Failed("That printer needs its maker's driver.")
    return uris, clean(first(a, "printer-info") or first(a, "printer-make-and-model") or host, 100)


def add(uris, info, location="", run=subprocess.run):
    if not is_admin():
        raise Failed("This takes an administrator of this computer.")
    uris = [u for u in uris if u]
    if not uris or not all(uri_ok(u) for u in uris):
        raise Failed("That printer's address can't be used.")
    try:
        printers = queues(server(), getpass.getuser())[0]
    except Unreachable as e:
        raise Failed("The print service isn't answering.") from e
    info = clean(info, 100) or "Printer"
    name = queue_name(info, [p["name"] for p in printers])
    why = None
    for uri in uris:
        try:
            # (-E after -p: turned on and taking jobs; never shared)
            tool(["lpadmin", "-p", name, "-E", "-v", uri, "-D", info, "-L", clean(location, 100), "-m", "everywhere", "-o", "printer-is-shared=false"], run, 60)
            break
        except Failed as e:
            why = why or e
    else:
        # (a half-made one isn't left behind; `name` was nobody's)
        try:
            if any(p["name"] == name for p in queues(server(), getpass.getuser())[0]):
                tool(["lpadmin", "-x", name], run)
        except (Unreachable, Failed):
            pass
        raise why
    if not any(p["default"] for p in printers):
        make_default(name, run)
    return name


def make_default(name, run=subprocess.run):
    """CUPS' default; yours too where you have one of your own (lpoptions),
    which apps take first, or where only an administrator can set CUPS'"""
    admin = is_admin()
    if admin:
        tool(["lpadmin", "-d", name], run)
    if own_default() or not admin:
        tool(["lpoptions", "-d", name], run)


def do(cmd, args, run=subprocess.run):
    opts = dict(a[2:].split("=", 1) for a in args if a.startswith("--") and "=" in a)
    plain = [a for a in args if not a.startswith("--")]
    if cmd == "add" and "address" in opts:
        uris, info = by_address(opts["address"])
        return {"name": add(uris, info, "", run)}
    if cmd == "add" and "uri" in opts:
        return {"name": add([opts["uri"], opts.get("backup", "")], opts.get("name", ""), opts.get("location", ""), run)}
    if len(plain) != 1:
        raise Failed("Nothing chosen.")
    if cmd == "cancel":
        if not re.fullmatch(r"[0-9]{1,9}", plain[0]):
            raise Failed("That document isn't there any more.")
        tool(["cancel", plain[0]], run)
        return {}
    if cmd == "retry":  # (one that stopped: its printer goes on by itself, the document doesn't)
        if not re.fullmatch(r"[0-9]{1,9}", plain[0]):
            raise Failed("That document isn't there any more.")
        tool(["lp", "-i", plain[0], "-H", "restart"], run)
        return {}
    p, _ = known(plain[0])
    if cmd == "remove":
        tool(["lpadmin", "-x", p["name"]], run)
    elif cmd == "default":
        make_default(p["name"], run)
    elif cmd == "test":
        page = next((x for x in map(path, TEST_PAGES) if os.path.isfile(x)), "")
        if not page:
            raise Failed("CUPS' test page isn't on this computer (the cups-filters package has it).")
        tool(["lp", "-d", p["name"], "-t", "Test page", page], run)
    elif cmd == "resume":
        tool(["cupsaccept", p["name"]], run)
        tool(["cupsenable", p["name"]], run)
    return {}


def main(argv):
    cmd = argv[0] if argv else ""
    if cmd == "status":
        print(json.dumps(status()))
        return 0
    if cmd == "find":
        print(json.dumps(find()))
        return 0
    if cmd in ("add", "remove", "default", "test", "resume", "cancel", "retry"):
        try:
            print(json.dumps(dict(do(cmd, argv[1:]), ok=True, error="")))
            return 0
        except Failed as e:
            print(json.dumps({"ok": False, "error": str(e)}))
            return 1
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
