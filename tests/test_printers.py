#!/usr/bin/env python3
"""Printers (shell/assets/scripts/printers.py): what CUPS says over its own
protocol (a pretend CUPS on a socket here), printers found with Avahi's and
sysfs' records, and CUPS' tools as they'd be run; and the root helper's and
the features list's part. Nothing real is asked, printed or changed.

The answers' shapes were taken from CUPS 2.4.21 and ippeveprinter, run apart
from this computer (a network namespace of their own).
"""
import http.server
import importlib.util
import json
import os
import socketserver
import struct
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "shell/assets/scripts"


def load(name):
    spec = importlib.util.spec_from_file_location("tessera_t_" + name.replace("-", "_"), SCRIPTS / (name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


P = load("printers")
F = load("features")
R = load("tessera-root")
INT, BOOL, ENUM, TEXT, NAME, KEYWORD, URI = 0x21, 0x22, 0x23, 0x41, 0x42, 0x44, 0x45


def answer(groups, status=0):
    """An IPP answer: groups of (tag, [(tag, name, [values])])"""
    out = struct.pack(">BBHI", 2, 0, status, 1) + b"\x01"
    for tag, name, values in [(0x47, "attributes-charset", ["utf-8"]), (0x48, "attributes-natural-language", ["en"])]:
        out += attr(tag, name, values)
    for g, attrs in groups:
        out += bytes([g]) + b"".join(attr(*a) for a in attrs)
    return out + b"\x03"


def attr(tag, name, values):
    out = b""
    for i, v in enumerate(values):
        n = name.encode() if i == 0 else b""
        v = struct.pack(">i", v) if tag in (INT, ENUM) else (b"\1" if v else b"\0") if tag == BOOL else v if isinstance(v, bytes) else v.encode()
        out += struct.pack(">BH", tag, len(n)) + n + struct.pack(">H", len(v)) + v
    return out


def a_printer(name="Office", info="Office printer", state=3, reasons=("none",), uri="ipps://office.local:631/ipp/print"):
    return (4, [(NAME, "printer-name", [name]), (TEXT, "printer-info", [info]), (ENUM, "printer-state", [state]),
                (KEYWORD, "printer-state-reasons", list(reasons)), (BOOL, "printer-is-accepting-jobs", [True]), (URI, "device-uri", [uri]),
                # (a collection, skipped whole: its members' names are values)
                (0x34, "media-col-default", [b""]), (0x4A, "", [b"media-size"]), (INT, "", [21000]), (0x37, "", [b""])])


def a_job(id, state, user, name="report.pdf", at=0, printer="Office"):
    return (2, [(INT, "job-id", [id]), (NAME, "job-name", [name]), (ENUM, "job-state", [state]), (NAME, "job-originating-user-name", [user]),
                (URI, "job-printer-uri", [f"ipp://localhost/printers/{printer}"]), (INT, "job-k-octets", [12])] + ([(INT, "time-at-completed", [at])] if at else []))


class Cups:
    """A pretend CUPS on a socket: {operation: answer, or a function of the request}"""

    def __init__(self, says):
        self.dir = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.dir.name, "cups.sock")
        self.asked = []
        outer = self

        class H(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                op = struct.unpack(">H", body[2:4])[0]
                outer.asked.append((op, body))
                a = says.get(op, answer([], 0x0406))
                a = a(body) if callable(a) else a
                self.send_response(200)
                self.send_header("Content-Length", str(len(a)))
                self.end_headers()
                self.wfile.write(a)

            def address_string(self):
                return "local"

            def log_message(self, *_):
                pass

        class S(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
            daemon_threads = True

        self.server = S(self.path, H)
        threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True).start()
        self.env = mock.patch.dict(os.environ, {"CUPS_SERVER": self.path, "HOME": self.dir.name})

    def __enter__(self):
        self.env.start()
        return self

    def __exit__(self, *_):
        self.env.stop()
        self.server.shutdown()
        self.server.server_close()
        self.dir.cleanup()


def cups(printers=(), waiting=(), completed=(), default="Office"):
    return Cups({P.CUPS_PRINTERS: answer(list(printers)) if printers else answer([], 0x0406),
                 P.CUPS_DEFAULT: answer([(4, [(NAME, "printer-name", [default])])]) if default else answer([], 0x0406),
                 P.GET_JOBS: lambda body: answer(list(completed if b"which-jobs" in body and b"\x00\x09completed" in body else waiting))})


class Ran:
    """subprocess.run, noting what it was asked"""

    def __init__(self, fail=None, out=""):
        self.calls, self.fail, self.out, self.kw = [], fail or {}, out, []

    def __call__(self, cmd, **kw):
        self.calls.append(cmd)
        self.kw.append(kw)
        for k, err in self.fail.items():
            if any(k in c for c in cmd):
                return subprocess.CompletedProcess(cmd, 1, "", err)
        return subprocess.CompletedProcess(cmd, 0, self.out, "")


class WhatCupsSays(unittest.TestCase):
    def setUp(self):
        self.me = P.getpass.getuser()

    def test_printers_jobs_and_failures(self):
        now = int(time.time())
        with cups([a_printer("Lab", "Lab", uri="usb://Brand/X"), a_printer(state=5, reasons=["media-empty-error", "paused"])],
                  waiting=[a_job(7, 5, self.me), a_job(8, 3, "someone", "withheld"), a_job(9, 6, self.me)],
                  completed=[a_job(5, 9, self.me, at=now), a_job(4, 8, self.me, at=now - 60), a_job(3, 8, self.me, at=now - 86400), a_job(2, 7, self.me, at=now)]):
            st = P.status()
        self.assertTrue(st["on"])
        office, lab = st["printers"]  # (the default first)
        self.assertEqual((office["name"], office["default"], office["state"], office["trouble"], office["stops"], office["jobs"]), ("Office", True, "stopped", "Out of paper", True, 3))
        self.assertEqual((lab["default"], lab["trouble"], lab["jobs"]), (False, "", 0))
        self.assertEqual([(j["id"], j["state"], j["mine"], j["name"]) for j in st["jobs"]], [(7, "printing", True, "report.pdf"), (8, "waiting", False, "Document"), (9, "stopped", True, "report.pdf")])
        # (cancelled, done and yesterday's aren't news)
        self.assertEqual([j["id"] for j in st["failed"]], [4])

    def test_a_printer_thats_away(self):
        # (as CUPS 2.4.21 says it: printing, no reason, only this message)
        def away(took, said="The printer may not exist or is unavailable at this time.", why="none"):
            g, a = a_job(7, 5, self.me)
            a += [(TEXT, "job-printer-state-message", [said]), (KEYWORD, "job-printer-state-reasons", [why]), (INT, "job-printer-up-time", [1000]), (INT, "time-at-processing", [1000 - took])]
            with cups([a_printer(state=4)], waiting=[(g, a)]):
                p = P.status()["printers"][0]
            return p["trouble"], p["stops"]
        self.assertEqual(away(40), (P.NO_ANSWER, True))
        self.assertEqual(away(5), ("", False))
        self.assertEqual(away(400, "Printing.", "cups-waiting-for-job-completed"), ("", False))
        self.assertEqual(away(40, "Verbindung wird hergestellt", "connecting-to-device"), (P.NO_ANSWER, True))

    def test_nothing_set_up_and_nothing_added(self):
        with mock.patch.dict(os.environ, {"CUPS_SERVER": "/nonexistent/cups.sock"}):
            st = P.status()
        self.assertEqual((st["on"], st["printers"], st["error"]), (False, [], ""))
        with cups(default=""):
            st = P.status()
        self.assertEqual((st["on"], st["printers"], st["error"]), (True, [], ""))

    def test_an_answer_that_isnt_one(self):
        for bad in (b"", b"hello", answer([a_printer()])[:-20], b"\x02\x00\x00\x00\x00\x00\x00\x01\x21\x00\x01a\x00\x04\x00\x00\x00\x01"):
            with Cups({P.CUPS_PRINTERS: bad}):
                self.assertIn(P.status()["error"], ("The print service isn't answering.",))

    def test_your_own_default_comes_first(self):
        with cups([a_printer(), a_printer("Lab", "Lab")]) as c:
            f = Path(c.dir.name) / ".cups/lpoptions"
            f.parent.mkdir()
            f.write_text("Dest Office/draft sides=one-sided\nDefault Lab\n")
            self.assertEqual([p["name"] for p in P.status()["printers"] if p["default"]], ["Lab"])

    def test_trouble_in_words(self):
        self.assertEqual(P.trouble(["none"]), ("", False))
        self.assertEqual(P.trouble(["toner-low-warning"]), ("Toner is low", False))
        self.assertEqual(P.trouble(["toner-low-warning", "media-jam-error"]), ("Paper jam", True))
        self.assertEqual(P.trouble(["media-empty-warning"]), ("Out of paper", False))
        self.assertTrue(P.trouble(["offline-report"])[1])
        # (CUPS' own, while it works)
        self.assertEqual(P.trouble(["connecting-to-device", "cups-waiting-for-job-completed"]), ("", False))

    def test_where_cups_is(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(P, "ROOT", d), mock.patch.dict(os.environ, {"HOME": d}):
            os.environ.pop("CUPS_SERVER", None)
            self.assertEqual(P.server(), d + "/run/cups/cups.sock")
            (Path(d) / "etc/cups").mkdir(parents=True)
            (Path(d) / "etc/cups/client.conf").write_text("# ServerName no\nServerName print.example.com:8631/version=1.1\n")
            self.assertEqual(P.server(), ("print.example.com", 8631))


AVAHI = r'''+;wlan0;IPv4;Office\032Printer;_ipp._tcp;local
=;wlan0;IPv4;Office\032Printer;_ipp._tcp;local;office.local;192.0.2.7;631;"rp=ipp/print" "ty=Brand Laser 5" "note=Hall; 2nd floor" "pdl=application/octet-stream,application/pdf,image/urf" "UUID=1"
=;wlan0;IPv6;Office\032Printer;_ipp._tcp;local;office.local;2001:db8::7;631;"rp=ipp/print" "pdl=image/urf"
=;lo;IPv4;USB\032Inkjet;_ipp._tcp;local;localhost;127.0.0.1;60000;"rp=ipp/print" "ty=USB Inkjet" "pdl=image/pwg-raster"
=;wlan0;IPv4;\036\040reboot\041\059\032x;_ipp._tcp;local;evil.local;192.0.2.9;631;"rp=ipp/print?a=b;c \"d\"" "pdl=image/urf"
=;wlan0;IPv4;Bad\032Host;_ipp._tcp;local;-oProxy=x y;192.0.2.9;631;"rp=x" "pdl=image/urf"
=;wlan0;IPv4;Bad\032Port;_ipp._tcp;local;p.local;192.0.2.9;99999;"pdl=image/urf"
'''
AVAHI_S = r'''=;wlan0;IPv4;Office\032Printer;_ipps._tcp;local;office.local;192.0.2.7;631;"rp=ipp/print" "pdl=image/urf"
'''
AVAHI_OLD = r'''=;wlan0;IPv4;Office\032Printer;_pdl-datastream._tcp;local;office.local;192.0.2.7;9100;"ty=Brand Laser 5"
=;wlan0;IPv4;HP\032LaserJet\0321020;_pdl-datastream._tcp;local;old.local;192.0.2.8;9100;"ty=HP LaserJet 1020"
'''


def browse(cmd, **kw):
    text = {"_ipp._tcp": AVAHI, "_ipps._tcp": AVAHI_S, "_pdl-datastream._tcp": AVAHI_OLD}.get(cmd[-1], "")
    return subprocess.CompletedProcess(cmd, 0, text, "")


def usb(root, name, vendor, ifs, product="Thing", maker="", serial=""):
    d = Path(root) / "sys/bus/usb/devices" / name
    d.mkdir(parents=True)
    for k, v in (("idVendor", vendor), ("product", product), ("manufacturer", maker), ("serial", serial)):
        (d / k).write_text(v + "\n")
    for n, i in enumerate(ifs):
        e = d / f"{name}:1.{n}"
        e.mkdir()
        for k, v in zip(("bInterfaceClass", "bInterfaceSubClass", "bInterfaceProtocol"), i):
            (e / k).write_text(v + "\n")


class Finding(unittest.TestCase):
    def found(self, root="/nonexistent", have=()):
        with mock.patch.object(P, "ROOT", root), cups(have, default="Office" if have else ""):
            return {p["name"]: p for p in P.find(browse)["found"]}

    def test_on_the_network(self):
        got = self.found()
        o = got["Office Printer"]
        # (once, though it answers four ways; encrypted first)
        self.assertEqual((o["kind"], o["uri"], o["backup"], o["location"]), ("ready", "ipps://office.local:631/ipp/print", "ipp://office.local:631/ipp/print", "Hall; 2nd floor"))
        self.assertEqual((got["USB Inkjet"]["where"], got["USB Inkjet"]["uri"]), ("usb", "ipp://localhost:60000/ipp/print"))
        self.assertEqual((got["HP LaserJet 1020"]["kind"], got["HP LaserJet 1020"]["driver"]), ("driver", "hplip"))
        self.assertNotIn("Bad Port", got)
        self.assertEqual((got["Bad Host"]["kind"], got["Bad Host"]["uri"]), ("driver", ""))
        # (a name is only text; its address is quoted, or refused)
        self.assertEqual(got["$(reboot); x"]["uri"], "ipp://evil.local:631/ipp/print?a=b%3Bc%20%22d%22")
        for p in got.values():
            self.assertTrue(not p["uri"] or P.uri_ok(p["uri"]), p["uri"])

    def test_one_thats_added_already_isnt_offered(self):
        self.assertNotIn("Office Printer", self.found(have=[a_printer()]))
        self.assertNotIn("Office Printer", self.found(have=[a_printer(uri="dnssd://Office%20Printer._ipps._tcp.local/?uuid=1")]))

    def test_on_usb(self):
        with tempfile.TemporaryDirectory() as d:
            usb(d, "1-1", "04b8", [("07", "01", "02"), ("07", "01", "04")], "ET-2800 Series", "EPSON")
            usb(d, "1-2", "04a9", [("07", "01", "02")], "Canon LBP", "Canon Inc.", "S1")
            usb(d, "1-3", "046d", [("03", "01", "02")], "Mouse")
            usb(d, "1-4", "03f0", [("ff", "09", "01"), ("07", "01", "02")], "HP LaserJet M426", "HP")
            with mock.patch.object(P, "ROOT", d), mock.patch.object(P, "on_network", lambda e: []), cups(default=""):
                got = {p["name"]: p for p in P.find(browse)["found"]}
            self.assertEqual({n: p["kind"] for n, p in got.items()}, {"EPSON ET-2800 Series": "setup", "Canon LBP": "driver", "HP LaserJet M426": "setup"})
            self.assertEqual(got["Canon LBP"]["driver"], "cnijfilter2 (AUR)")
            # (ipp-usb running: they answer on this computer, not listed twice; the old one's queue is known by its serial)
            got = self.found(d, [a_printer(uri="usb://Canon/LBP?serial=S1")])
            self.assertIn("USB Inkjet", got)
            for gone in ("EPSON ET-2800 Series", "HP LaserJet M426", "Canon LBP"):
                self.assertNotIn(gone, got)

    def test_no_avahi_no_usb(self):
        def missing(*a, **k):
            raise FileNotFoundError("avahi-browse")
        with mock.patch.object(P, "ROOT", "/nonexistent"), mock.patch.dict(os.environ, {"CUPS_SERVER": "/nonexistent/s"}):
            self.assertEqual(P.find(missing)["found"], [])


class Changing(unittest.TestCase):
    def setUp(self):
        p = mock.patch.object(P, "is_admin", lambda: True)
        p.start()
        self.addCleanup(p.stop)

    def test_adding_is_driverless_unshared_and_a_list_of_arguments(self):
        run = Ran()
        with cups([a_printer("Lab_2", "Lab 2")], default="Lab_2"):
            out = P.do("add", ["--uri=ipps://office.local:631/ipp/print", "--backup=", "--name=-x $(id) Lab; 2", "--location=Hall"], run)
        cmd = run.calls[0]
        self.assertEqual(out["name"], "x_id_Lab_2")
        self.assertEqual(cmd, ["lpadmin", "-p", "x_id_Lab_2", "-E", "-v", "ipps://office.local:631/ipp/print", "-D", "-x $(id) Lab; 2", "-L", "Hall",
                               "-m", "everywhere", "-o", "printer-is-shared=false"])
        self.assertEqual(len(run.calls), 1)  # (there's a default: it stays)
        self.assertEqual(run.kw[0]["stdin"], subprocess.DEVNULL)
        self.assertTrue(run.kw[0]["start_new_session"])  # (no terminal: a password can't be waited for)
        self.assertNotIn("shell", run.kw[0])

    def test_the_first_one_is_the_default(self):
        run = Ran()
        with cups(default=""):
            P.do("add", ["--uri=ipp://p.local:631/ipp/print", "--name=P"], run)
        self.assertEqual(run.calls[1], ["lpadmin", "-d", "P"])

    def test_the_plain_address_when_the_encrypted_one_fails(self):
        run = Ran({"ipps://": "lpadmin: Unable to connect"})
        with cups([a_printer()]):
            P.do("add", ["--uri=ipps://p.local:631/ipp/print", "--backup=ipp://p.local:631/ipp/print", "--name=P"], run)
        self.assertEqual([c[5] for c in run.calls], ["ipps://p.local:631/ipp/print", "ipp://p.local:631/ipp/print"])

    def test_addresses_that_arent(self):
        for bad in ("file:///dev/sda", "usb://x/y", "ipp://user@h:631/x", "ipp://-o/x", "ipp://h:631/x y", "ipp://h/ipp/print", "ipp://h:631/$(id)", ""):
            run = Ran()
            with cups(), self.assertRaises(P.Failed, msg=bad):
                P.do("add", ["--uri=" + bad, "--name=P"], run)
            self.assertEqual(run.calls, [])

    def test_by_address(self):
        def none(*a, **k):
            raise P.Unreachable("no")
        with mock.patch.object(P, "ask", none):
            self.assertEqual(P.by_address("192.0.2.7")[0], ["ipps://192.0.2.7:631/ipp/print", "ipp://192.0.2.7:631/ipp/print"])
            self.assertEqual(P.by_address("2001:db8::7")[0][1], "ipp://[2001:db8::7]:631/ipp/print")
            self.assertEqual(P.by_address("ipp://p.local:8631/printers/x")[0], ["ipp://p.local:8631/printers/x"])
            for uris in (P.by_address(x)[0] for x in ("192.0.2.7", "2001:db8::7", "p.local:80")):
                self.assertTrue(all(P.uri_ok(u) for u in uris), uris)
            for bad in ("", "http://p.local/", "a b", "-x", "p.local;id", "p:99999", "$(id)"):
                with self.assertRaises(P.Failed, msg=bad):
                    P.by_address(bad)
        with mock.patch.object(P, "ask", lambda *a, **k: (0, [(4, {"printer-info": ["Den"], "document-format-supported": ["application/postscript"]})])):
            with self.assertRaisesRegex(P.Failed, "maker's driver"):
                P.by_address("192.0.2.7")

    def test_only_printers_cups_has(self):
        run = Ran()
        with cups([a_printer()]):
            for cmd in ("remove", "default", "test", "resume"):
                with self.assertRaises(P.Failed):
                    P.do(cmd, ["Nope"], run)
            for bad in ("1;id", "-a", "all", ""):
                with self.assertRaises(P.Failed):
                    P.do("cancel", [bad], run)
            self.assertEqual(run.calls, [])
            P.do("remove", ["Office"], run)
            P.do("resume", ["Office"], run)
            P.do("cancel", ["12"], run)
            P.do("retry", ["12"], run)
        self.assertEqual(run.calls, [["lpadmin", "-x", "Office"], ["cupsaccept", "Office"], ["cupsenable", "Office"], ["cancel", "12"], ["lp", "-i", "12", "-H", "restart"]])

    def test_a_test_page(self):
        with tempfile.TemporaryDirectory() as d, cups([a_printer()]):
            with mock.patch.object(P, "ROOT", d):
                with self.assertRaisesRegex(P.Failed, "test page"):
                    P.do("test", ["Office"], Ran())
                f = Path(d) / "usr/share/cups/data/testprint"
                f.parent.mkdir(parents=True)
                f.write_text("x")
                run = Ran()
                P.do("test", ["Office"], run)
        self.assertEqual(run.calls, [["lp", "-d", "Office", "-t", "Test page", str(f)]])

    def test_who_may(self):
        run = Ran({"lpadmin": "lpadmin: Forbidden"})
        with cups([a_printer()]):
            with self.assertRaisesRegex(P.Failed, "administrator"):
                P.do("remove", ["Office"], run)
            with mock.patch.object(P, "is_admin", lambda: False):
                run = Ran()
                with self.assertRaisesRegex(P.Failed, "administrator"):
                    P.do("add", ["--uri=ipp://p.local:631/ipp/print", "--name=P"], run)
                # (someone else's computer: their own default, no administrator)
                P.do("default", ["Office"], run)
        self.assertEqual(run.calls, [["lpoptions", "-d", "Office"]])

    def test_cups_missing(self):
        def missing(*a, **k):
            raise FileNotFoundError("lpadmin")
        with self.assertRaisesRegex(P.Failed, "isn't installed"):
            P.tool(["lpadmin"], missing)


HOSTS = "passwd: files systemd\nhosts: mymachines resolve [!UNAVAIL=return] files myhostname dns\nnetworks: files\n"


class SettingUp(unittest.TestCase):
    def test_the_hosts_line(self):
        new = R.hosts_with_mdns(HOSTS)
        self.assertEqual(new, HOSTS.replace("mymachines resolve", "mymachines mdns_minimal [NOTFOUND=return] resolve"))
        self.assertTrue(P.hosts_mdns(new) and F.hosts_mdns(new))
        self.assertFalse(P.hosts_mdns(HOSTS) or F.hosts_mdns(HOSTS + "# mdns\n"))
        # (done already, any way it's written; no such line; two of them; nothing to go before)
        for same in (new, "hosts: files mdns4_minimal [NOTFOUND=return] dns\n", "passwd: files\n", HOSTS + "hosts: dns\n", "hosts: files\n"):
            self.assertIsNone(R.hosts_with_mdns(same))
        self.assertEqual(R.hosts_with_mdns("hosts:\tfiles dns # dns\n"), "hosts:\tfiles mdns_minimal [NOTFOUND=return] dns # dns\n")

    def test_uninstall_takes_only_its_own_words_out(self):
        line = next(l for l in (ROOT / "uninstall.sh").read_text().splitlines() if "mdns_minimal" in l and "sed -i" in l)
        expr = line.split("'")[1]
        out = subprocess.run(["sed", expr], input=R.hosts_with_mdns(HOSTS) + "# mdns_minimal [NOTFOUND=return] x\n", capture_output=True, text=True).stdout
        self.assertEqual(out, HOSTS + "# mdns_minimal [NOTFOUND=return] x\n")

    def root(self, d, enabled=(), masked=(), active=False, client=None):
        for f in ("etc/cups", "usr/lib"):
            (Path(d) / f).mkdir(parents=True)
        (Path(d) / "etc/nsswitch.conf").write_text(HOSTS)
        (Path(d) / "usr/lib/libnss_mdns_minimal.so.2").write_text("")
        (Path(d) / "etc/cups/cupsd.conf").write_text("Listen *:631\n")
        if client:
            (Path(d) / "etc/cups/client.conf").write_text(client)
        calls = []

        def run(cmd, **kw):
            calls.append(cmd)
            out = ""
            if cmd[:2] == ["systemctl", "is-enabled"]:
                out = "enabled" if cmd[2] in enabled else "masked" if cmd[2] in masked else "disabled"
            if cmd[:2] == ["systemctl", "is-active"]:
                out = "active" if active else "inactive"
            return subprocess.CompletedProcess(cmd, 0, out + "\n", "")

        return calls, run

    def test_cups_on_only_where_it_wasnt_set_up(self):
        with tempfile.TemporaryDirectory() as d:
            calls, run = self.root(d)
            changed = R.printers(prefix=d, run=run)
            self.assertIn(["systemctl", "start", "cups.socket", "cups.path"], calls)
            self.assertIn(d + "/etc/nsswitch.conf", changed)
            self.assertEqual((Path(d) / "etc/nsswitch.conf.pre-tessera").read_text(), HOSTS)
            self.assertEqual((Path(d) / "etc/cups/cupsd.conf").read_text(), "Listen *:631\n")
            self.assertFalse(any("cups-browsed" in " ".join(c) or "firewall" in " ".join(c) or "ufw" in c for c in calls))
            self.assertEqual(R.printers(prefix=d, run=run), ["cups.socket"])  # (the line once)
        for kw in ({"enabled": ("cups.service",)}, {"enabled": ("cups.socket",)}, {"client": "ServerName print.example.com\n"}):
            with tempfile.TemporaryDirectory() as d:
                calls, run = self.root(d, **kw)
                R.printers(prefix=d, run=run)
                self.assertFalse([c for c in calls if c[1] in ("enable", "start") and "cups.socket" in c], kw)
        with tempfile.TemporaryDirectory() as d:
            _, run = self.root(d, masked=("cups.service",))
            with self.assertRaisesRegex(R.Refused, "masked"):
                R.printers(prefix=d, run=run)
        with tempfile.TemporaryDirectory() as d:
            calls, run = self.root(d, active=True)
            R.printers(prefix=d, run=run)
            self.assertNotIn(["systemctl", "start", "cups.socket", "cups.path"], calls)

    def test_in_the_features(self):
        base = {"installed": [], "features": {}}
        get = lambda **kw: {i["id"]: i for i in F.plan(dict(base, **kw))}["printers"]
        self.assertEqual(get()["packages"], ["cups", "nss-mdns", "ipp-usb"])
        self.assertTrue(get()["root"] and get()["offer"])
        # (CUPS of your own: never offered, though its page can add the rest)
        self.assertFalse(get(cups_on=True, installed=["cups"])["offer"])
        # (nor ipp-usb, which would take its USB printers from their drivers)
        self.assertEqual(get(cups_on=True, installed=["cups"])["packages"], ["nss-mdns"])
        self.assertTrue(get(cups_on=True, mdns_names=True, installed=["cups", "nss-mdns"])["setUp"])
        # (as the page's Set up asks: features.py plan printers)
        out = F.plan_for(F.plan(dict(base, cups_on=True, installed=["cups"])), ["printers"])
        self.assertEqual((out["ids"], out["install"], out["root"], out["rootArgs"]), (["printers"], ["nss-mdns"], ["printers"], ["printers"]))
        self.assertIn("printers", R.FEATURE_IDS)
        self.assertIn("printers", load("sysupdate").ROOT_FEATURES)

    def test_cups_of_your_own_is_seen(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(F, "ROOT", d):
            self.assertFalse(F.cups_on())
            w = Path(d) / "etc/systemd/system/sockets.target.wants"
            w.mkdir(parents=True)
            (w / "cups.socket").symlink_to("/usr/lib/systemd/system/cups.socket")
            self.assertTrue(F.cups_on())

    def test_never_cups_browsed(self):
        for f in ("printers.py", "features.py", "tessera-root.py", "sysupdate.py"):
            self.assertNotIn("cups-browsed", (SCRIPTS / f).read_text())


if __name__ == "__main__":
    unittest.main()
