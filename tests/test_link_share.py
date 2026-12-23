"""Sharing through a phone's browser (assets/scripts/link-share.py): the
address it picks, cleaned names, and a real server on the loopback address:
the secret is needed, files download, uploads land safely, strangers stop
it."""
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/link-share.py"
spec = importlib.util.spec_from_file_location("link_share", SCRIPT)
ls = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ls)


def link(name, addr, flags=("UP",)):
    return {"ifname": name, "flags": list(flags), "addr_info": [{"family": "inet", "local": addr}]}


class Pure(unittest.TestCase):
    def test_wifi_first_never_virtual_public_or_loopback(self):
        links = [link("lo", "127.0.0.1"), link("docker0", "172.17.0.1"), link("tailscale0", "100.90.1.2"),
                 link("enp3s0", "192.168.1.20"), link("wlan0", "192.168.0.112"), link("wwan0", "8.8.8.8")]
        self.assertEqual(ls.pick_address(links, wireless=lambda n: n == "wlan0"), ("192.168.0.112", "wlan0"))
        self.assertEqual(ls.pick_address(links[:3] + links[5:], wireless=lambda n: False), (None, None))
        self.assertEqual(ls.pick_address([link("wlan0", "10.0.0.5", flags=())]), (None, None))  # (down)

    def test_names_are_cleaned(self):
        self.assertEqual(ls.clean_name("../../.ssh/authorized_keys"), "authorized_keys")
        self.assertEqual(ls.clean_name("C:\\Users\\x\\photo.jpg"), "photo.jpg")
        self.assertEqual(ls.clean_name(".bashrc"), "bashrc")
        self.assertEqual(ls.clean_name("a\x00b\nc.txt"), "abc.txt")
        self.assertEqual(ls.clean_name("..."), "")
        long = ls.clean_name("x" * 400 + ".jpeg")
        self.assertTrue(long.endswith(".jpeg") and len(long.encode()) <= 200)

    def test_only_web_links_become_a_code_of_their_own(self):
        self.assertEqual(ls.web_link("  https://example.com/a?b=1 "), "https://example.com/a?b=1")
        self.assertEqual(ls.web_link("HTTP://example.com"), "HTTP://example.com")
        for bad in ("", "https://", "file:///etc/passwd", "javascript:alert(1)", "https://a b", "https://a\nb", "x" * 10):
            self.assertIsNone(ls.web_link(bad), bad)

    def test_a_link_that_isnt_web_says_so(self):
        out = subprocess.run([sys.executable, "-I", str(SCRIPT), "url", "ftp://example.com"], capture_output=True,
                             text=True, timeout=20, stdin=subprocess.DEVNULL)
        self.assertEqual(out.returncode, 1)
        self.assertEqual(json.loads(out.stdout.splitlines()[0])["ev"], "error")

    def test_only_the_firewalls_ports_never_a_random_one(self):
        self.assertEqual(ls.ports_to_try(False), ls.PORTS)
        self.assertNotIn(0, ls.ports_to_try(False))
        self.assertEqual(ls.ports_to_try(True), (0,))

    def test_a_code_goes_when_its_time_is_over_or_the_address_is_gone(self):
        # (24 Dec: the time goes on while the computer sleeps; and on another
        # network the code leads nowhere)
        class Stop:
            def __init__(self, clock):
                self.clock = clock

            def wait(self, s):
                self.clock[0] += self.clock[1] or s
                return False
        for nap, addrs, address, want in (
                (0, ["10.0.0.5"], "10.0.0.5", ("expired", ls.LIFETIME)),
                (8 * 3600, ["10.0.0.5"], "10.0.0.5", ("expired", 8 * 3600)),  # (one wait, a night long)
                (0, ["192.168.1.7"], "10.0.0.5", ("moved", 15)),
                (0, [], "10.0.0.5", ("expired", ls.LIFETIME)),  # (`ip` says nothing)
                (0, ["192.168.1.7"], None, ("expired", ls.LIFETIME))):
            clock = [0, nap]
            answer = [{"addr_info": [{"local": a}]} for a in addrs]
            with patch.object(ls, "addresses", lambda answer=answer: answer), \
                    patch.object(ls.time, "clock_gettime", lambda _id, clock=clock: clock[0]):
                self.assertEqual((ls.wait_out(Stop(clock), address), clock[0]), want)

    def test_nothing_is_overwritten(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "photo.jpg").write_bytes(b"old")
            self.assertEqual(ls.unique_path(d, "photo.jpg"), os.path.join(d, "photo (2).jpg"))
            self.assertEqual(ls.unique_path(d, "notes"), os.path.join(d, "notes"))


@unittest.skipUnless(shutil.which("qrencode"), "needs qrencode")
class Server(unittest.TestCase):
    def start(self, *args):
        self.rt = tempfile.TemporaryDirectory()
        env = dict(os.environ, TESSERA_LINKSHARE_HOST="127.0.0.1", XDG_RUNTIME_DIR=self.rt.name)
        self.proc = subprocess.Popen([sys.executable, "-I", str(SCRIPT), *args], env=env, text=True,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        ready = json.loads(self.proc.stdout.readline())
        self.assertEqual(ready["ev"], "ready", ready)
        self.assertEqual(os.stat(ready["qr"]).st_mode & 0o777, 0o600)
        return ready

    def tearDown(self):
        if getattr(self, "proc", None):
            self.proc.stdin.close()
            self.proc.wait(10)
            self.proc.stdout.close()
            self.rt.cleanup()

    def events(self):
        self.proc.stdin.close()
        self.proc.wait(10)
        return [json.loads(line) for line in self.proc.stdout.read().splitlines()]

    def test_send_needs_the_secret_and_downloads(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d, "photo one.jpg")
            f.write_bytes(os.urandom(300_000))
            ready = self.start("send", str(f))
            url = ready["url"]
            page = urllib.request.urlopen(url, timeout=5)
            self.assertIn("default-src 'none'", page.headers["Content-Security-Policy"])
            self.assertEqual(page.headers["Cache-Control"], "no-store")
            self.assertIn("photo one.jpg", page.read().decode())
            got = urllib.request.urlopen(url + "f/0", timeout=5)
            self.assertIn("attachment", got.headers["Content-Disposition"])
            self.assertEqual(got.read(), f.read_bytes())
            part = urllib.request.urlopen(urllib.request.Request(url + "f/0", headers={"Range": "bytes=10-19"}), timeout=5)
            self.assertEqual((part.status, part.read()), (206, f.read_bytes()[10:20]))
            base = url.rsplit("/", 2)[0]
            for wrong in ("/", "/f/0", "/" + "A" * 22 + "/f/0", "/../../etc/passwd"):
                with self.assertRaises(urllib.error.HTTPError) as e:
                    urllib.request.urlopen(base + wrong, timeout=5)
                self.assertEqual(e.exception.code, 404)
            qr = ready["qr"]
            evs = self.events()
            self.assertIn({"ev": "sent", "name": "photo one.jpg"}, evs)
            self.assertFalse(os.path.exists(qr))  # (removed at the end)

    def test_receive_saves_safely(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "photo.jpg").write_bytes(b"mine")
            ready = self.start("receive", d)
            url = ready["url"]
            page = urllib.request.urlopen(url, timeout=5)
            csp = page.headers["Content-Security-Policy"]
            self.assertIn("script-src 'nonce-", csp)
            self.assertIn(csp.split("'nonce-")[1].split("'")[0], page.read().decode())
            data = os.urandom(50_000)
            for name in ("photo.jpg", "../../evil.sh"):
                r = urllib.request.urlopen(urllib.request.Request(
                    url + "upload?name=" + urllib.request.quote(name), data=data, method="POST"), timeout=5)
                self.assertEqual(r.status, 200)
            self.assertEqual(Path(d, "photo.jpg").read_bytes(), b"mine")  # (not overwritten)
            self.assertEqual(Path(d, "photo (2).jpg").read_bytes(), data)
            self.assertEqual(Path(d, "evil.sh").read_bytes(), data)
            self.assertFalse(os.access(Path(d, "evil.sh"), os.X_OK))
            self.assertEqual(sorted(p.name for p in Path(d).iterdir()), ["evil.sh", "photo (2).jpg", "photo.jpg"])
            with self.assertRaises(urllib.error.HTTPError) as e:
                urllib.request.urlopen(urllib.request.Request(url.rsplit("/", 2)[0] + "/x/upload?name=a",
                                                              data=b"x", method="POST"), timeout=5)
            self.assertEqual(e.exception.code, 404)
            got = [e for e in self.events() if e["ev"] == "received"]
            self.assertEqual(len(got), 2)

    def test_too_many_wrong_guesses_stop_it(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d, "a.txt")
            f.write_text("hi")
            ready = self.start("send", str(f))
            base = ready["url"].rsplit("/", 2)[0]
            for i in range(ls.MAX_STRANGERS):
                try:
                    urllib.request.urlopen(f"{base}/guessguessguess{i:04d}/", timeout=5)
                except urllib.error.HTTPError:
                    pass
            self.proc.wait(10)
            evs = [json.loads(line) for line in self.proc.stdout.read().splitlines()]
            self.assertEqual(evs[-1], {"ev": "closed", "why": "closed"})
            self.assertTrue(any(e["ev"] == "error" and "guessing" in e["message"] for e in evs))


    def test_a_browsers_own_requests_are_not_guesses(self):
        share = object.__new__(ls.Share)
        share.token, share.strangers, share.lock = "A" * 22, 0, __import__("threading").Lock()
        for p in ("/favicon.ico", "/apple-touch-icon.png", "/apple-touch-icon-precomposed.png", "/robots.txt", "/"):
            self.assertIsNone(share.check(p))
        self.assertEqual(share.strangers, 0)
        self.assertIsNone(share.check("/" + "B" * 22 + "/"))
        self.assertEqual(share.strangers, 1)
        self.assertEqual(share.check("/" + "A" * 22 + "/f/0"), "f/0")


if __name__ == "__main__":
    unittest.main()
