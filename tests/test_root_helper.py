"""Tessera's root helper (shell/assets/scripts/tessera-root.py) and the update
that goes through it (sysupdate.py), unprivileged: a fake pkexec runs the
helper as you, a fake pacman and a fake yay stand in, and setup installs
into a temporary folder. Nothing real is asked or changed.
"""
import hashlib
import importlib.util
import json
import os
import pwd
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import unittest
import unittest.mock
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "shell/assets/scripts"
SOURCE = SCRIPTS / "tessera-root.py"
SYSUPDATE = SCRIPTS / "sysupdate.py"
SHIM = SCRIPTS / "tessera-sudo"


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


R = load(SOURCE, "tessera_root")

FAKE_PACMAN = r'''#!/usr/bin/env python3
import os, sys
open(os.environ["FAKE_LOG"], "a").write("pacman " + " ".join(sys.argv[1:]) + "\n")
if "-Syu" in sys.argv:
    print(":: Synchronizing package databases...")
    print("(1/1) upgrading vim")
elif "-U" in sys.argv:
    print("(1/1) upgrading apple_cursor")
sys.exit(int(os.environ.get("FAKE_PACMAN_EXIT", "0")))
'''

# pkexec as you: logs its arguments and runs the helper's update() directly
# (the real one refuses without root), with pacman and setup's destination
# pointed at the test's
FAKE_PKEXEC = r'''#!/usr/bin/env python3
import os, sys
open(os.environ["FAKE_LOG"], "a").write("pkexec " + " ".join(sys.argv[1:]) + "\n")
args = sys.argv[1:]
assert args[1:2] == ["-I"] or args[0].endswith("tessera-root"), args
i = args.index("update")
code = """
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location("r", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
m.PACMAN = os.environ["FAKE_PACMAN"]
m.PREFIX = os.environ["TESSERA_SYSTEM_ROOT"]
sys.exit(m.update(sys.argv[2:], os.getuid()))
"""
os.execv(sys.executable, [sys.executable, "-c", code, os.environ["HELPER_SOURCE"]] + args[i + 1:])
'''

# yay: builds "as you" and asks its --sudo for the root parts
FAKE_YAY = r'''#!/usr/bin/env python3
import os, subprocess, sys
open(os.environ["FAKE_LOG"], "a").write("yay " + " ".join(sys.argv[1:]) + "\n")
sudo = sys.argv[sys.argv.index("--sudo") + 1]
print("==> Making package: apple_cursor 2.0.1-1")
ok = subprocess.run([sudo, "pacman", "-U", "--config", "/etc/pacman.conf", "--noconfirm", "--", "/tmp/apple_cursor.pkg.tar.zst"]).returncode == 0
bad = subprocess.run([sudo, "rm", "-rf", "/tmp/nothing"]).returncode
worse = subprocess.run([sudo, "pacman", "-U", "--hookdir", "/tmp/hooks", "x"]).returncode
again = subprocess.run([sudo, "pacman", "-D", "--asdeps", "apple_cursor"]).returncode
sys.exit(0 if ok and bad != 0 and worse != 0 and again == 0 else 9)
'''


class PacmanChecks(unittest.TestCase):
    def test_allowed(self):
        for argv in (["pacman", "-U", "--config", "/etc/pacman.conf", "--noconfirm", "--", "/a.pkg.tar.zst"],
                     ["/usr/bin/pacman", "-S", "--needed", "--asdeps", "--noconfirm", "foo", "bar"],
                     ["pacman", "-D", "--asexplicit", "foo"], ["pacman", "-Rns", "--noconfirm", "foo"],
                     ["pacman", "-U", "--dbpath=/var/lib/pacman/", "--root", "/", "x"],
                     ["pacman", "-U", "--ignore", "--root", "x"],  # (--root here is --ignore's value)
                     ["pacman", "-U", "--", "--root"]):
            self.assertEqual(R.check_pacman(argv), argv[1:], argv)

    def test_refused(self):
        for argv in (["rm", "-rf", "/"], ["/tmp/pacman", "-U", "x"], ["sh", "-c", "pacman -U x"], [], "pacman -U x",
                     ["pacman", "-U", "--config", "/tmp/evil.conf", "x"], ["pacman", "-U", "--config=/tmp/c", "x"],
                     ["pacman", "-U", "--root", "/mnt", "x"], ["pacman", "-Ur", "/mnt", "x"], ["pacman", "-Sb", "/tmp", "x"],
                     ["pacman", "-U", "--dbpath", "/tmp/db", "x"], ["pacman", "-U", "--hookdir", "/tmp", "x"],
                     ["pacman", "-U", "--gpgdir=/tmp", "x"], ["pacman", "-U", "--cachedir", "/tmp", "x"],
                     ["pacman", "-Syu", "--logfile", "/etc/passwd"], ["pacman", "-U", "--sysroot", "/mnt", "x"],
                     ["pacman", "-U", "--logf=/etc/passwd", "x"], ["pacman", "-U", "--hook", "/tmp", "x"],  # abbreviations
                     ["pacman", "-U", "--config"],  # no value
                     ["pacman", "-Qi", "x"], ["pacman", "-Fy"], ["pacman", "x"], ["pacman", "-S", "-U", "x"],
                     ["pacman", "-U", "a\0b"]):
            with self.assertRaises(R.Refused, msg=argv):
                R.check_pacman(argv)


class Arguments(unittest.TestCase):
    def test_update_arguments(self):
        p = R.parse_update(["--snapshot", "snapper", "--system", "--ignore", "hyprland,aquamarine", "--install", "a,b",
                            "--remove", "c", "--setup", "/home/a/.config/quickshell/tessera", "--broker"])
        self.assertEqual((p["snapshot"], p["system"], p["ignore"], p["install"], p["remove"], p["broker"]),
                         ("snapper", True, ["hyprland", "aquamarine"], ["a", "b"], ["c"], True))
        for bad in (["--install", "-x"], ["--install", "a;b"], ["--snapshot", "btrfs"], ["--root", "/"],
                    ["--install"], ["--setup", "relative"], ["--setup", "/a\nb"], ["x"]):
            with self.assertRaises(R.Refused, msg=bad):
                R.parse_update(bad)

    def test_fixes_are_a_fixed_list(self):
        self.assertEqual(R.fix_command("avahi"), ["systemctl", "enable", "--now", "avahi-daemon"])
        self.assertNotIn("firewall", R.FIXES)  # (fix firewall: sharing-ports open, in main)
        # (iwd beside NetworkManager's own Wi-Fi: turned off, never when NetworkManager uses it)
        w = R.FIXES["wifidaemons"][2]
        self.assertIn("systemctl disable --now iwd", w)
        self.assertLess(w.index("wifi\\.backend"), w.index("disable --now iwd"))
        fprintd = R.fix_command("fprintd")[2]
        self.assertIn("TimeoutStartSec=5min", fprintd)
        self.assertIn("/etc/systemd/system/fprintd.service.d/tessera-timeout.conf", fprintd)
        self.assertTrue(fprintd.rstrip().endswith("systemctl start fprintd"))
        for bad in ("rm -rf /", "", "../avahi", "pairing"):
            with self.assertRaises(R.Refused):
                R.fix_command(bad)

    def test_needs_root(self):
        # Unprivileged it does nothing, whatever it's asked
        p = subprocess.run([sys.executable, "-I", str(SOURCE), "fix", "avahi"], capture_output=True, text=True)
        self.assertEqual(p.returncode, R.REFUSED_EXIT)
        self.assertIn("runs as root", p.stderr)


class Wallpaper(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        (self.d / "share").mkdir()
        self.dest = self.d / "share/wallpaper.jpg"

    def tearDown(self):
        self.tmp.cleanup()

    def test_copies_an_image(self):
        src = self.d / "a.png"
        src.write_bytes(b"\x89PNG\r\n\x1a\n" + b"x" * 100)
        R.wallpaper(str(src), os.getuid(), dest=str(self.dest))
        self.assertEqual(self.dest.read_bytes(), src.read_bytes())
        self.assertEqual(stat.S_IMODE(self.dest.stat().st_mode), 0o644)

    def test_refuses_what_isnt_one(self):
        text = self.d / "a.jpg"
        text.write_text("#!/bin/sh\necho hi\n")
        os.mkfifo(self.d / "fifo")
        for bad in (str(text), "relative.jpg", str(self.d), str(self.d / "fifo"), str(self.d / "missing.jpg")):
            with self.assertRaises((R.Refused, OSError), msg=bad):
                R.wallpaper(bad, os.getuid(), dest=str(self.dest))
        self.assertFalse(self.dest.exists())
        # nor when there's no login screen to give it to
        img = self.d / "b.jpg"
        img.write_bytes(b"\xff\xd8\xff\xe0" + b"x" * 10)
        with self.assertRaises(R.Refused):
            R.wallpaper(str(img), os.getuid(), dest=str(self.d / "nowhere/wallpaper.jpg"))

    def test_too_big(self):
        img = self.d / "big.jpg"
        img.write_bytes(b"\xff\xd8\xff" + b"x" * 64)
        old = R.MAX_IMAGE
        R.MAX_IMAGE = 32
        try:
            with self.assertRaisesRegex(R.Refused, "too big"):
                R.wallpaper(str(img), os.getuid(), dest=str(self.dest))
        finally:
            R.MAX_IMAGE = old


class LoginLook(unittest.TestCase):
    GOOD = {"style": "look", "look": "material", "mode": "dark", "seed": "#6750A4", "materialStyle": "vibrant",
            "clockFace": "dynamic", "clockWeight": 640, "clockWidth": 112, "clockRound": True}

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        (self.d / "share").mkdir()
        self.dest = self.d / "share/greeter.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_writes_it_checked_and_sorted(self):
        R.login_look(json.dumps(self.GOOD), dest=str(self.dest))
        text = self.dest.read_text()
        self.assertEqual(json.loads(text), self.GOOD)
        self.assertEqual(text, json.dumps(self.GOOD, sort_keys=True, separators=(",", ":")))
        self.assertEqual(stat.S_IMODE(self.dest.stat().st_mode), 0o644)

    def test_refuses_anything_else(self):
        bad = [
            "not json", "[]", json.dumps({**self.GOOD, "extra": 1}),
            json.dumps({k: v for k, v in self.GOOD.items() if k != "seed"}),
            json.dumps({**self.GOOD, "style": "$(reboot)"}), json.dumps({**self.GOOD, "look": "aqua"}),
            json.dumps({**self.GOOD, "seed": "red"}), json.dumps({**self.GOOD, "seed": "#12345"}),
            json.dumps({**self.GOOD, "clockWeight": 2000}), json.dumps({**self.GOOD, "clockWeight": 640.5}),
            json.dumps({**self.GOOD, "clockWidth": True}), json.dumps({**self.GOOD, "clockRound": 1}),
            json.dumps({**self.GOOD, "clockFace": "digital"}), json.dumps({**self.GOOD, "clock24": "yes"}), "x" * 5000,
        ]
        for b in bad:
            with self.assertRaises(R.Refused, msg=b[:60]):
                R.login_look(b, dest=str(self.dest))
        self.assertFalse(self.dest.exists())

    def test_the_keyboard_button_is_optional_and_checked(self):
        # (#763: the on-screen keyboard's button beside the login field)
        for v in ("always", "touch", "off"):
            R.login_look(json.dumps({**self.GOOD, "oskButton": v}), dest=str(self.dest))
            self.assertEqual(json.loads(self.dest.read_text())["oskButton"], v)
        for bad in ("yes", True, 1, "", "$(reboot)"):
            with self.assertRaises(R.Refused, msg=repr(bad)):
                R.check_login_look(json.dumps({**self.GOOD, "oskButton": bad}))

    def test_24_hour_time_is_optional(self):
        R.login_look(json.dumps({**self.GOOD, "clock24": True}), dest=str(self.dest))
        self.assertTrue(json.loads(self.dest.read_text())["clock24"])
        R.login_look(json.dumps(self.GOOD), dest=str(self.dest))  # (a shell from before it)
        self.assertNotIn("clock24", json.loads(self.dest.read_text()))

    def test_not_without_the_login_screen(self):
        with self.assertRaises(R.Refused):
            R.login_look(json.dumps(self.GOOD), dest=str(self.d / "nowhere/greeter.json"))
        (self.d / "link").symlink_to(self.d / "share")
        with self.assertRaises(R.Refused):
            R.login_look(json.dumps(self.GOOD), dest=str(self.d / "link/greeter.json"))


class WriteTree(unittest.TestCase):
    def test_whole_files_synced_and_swapped_in(self):
        # (audit #801: each file fsynced before the swap; whole even when big)
        with tempfile.TemporaryDirectory() as d:
            dest = os.path.join(d, "shell")
            os.makedirs(dest)
            Path(dest, "old.txt").write_text("old")
            synced = []
            real = os.fsync
            def fsync(fd):
                synced.append(fd)
                return real(fd)
            big = os.urandom(3 << 20)
            from unittest import mock
            with mock.patch.object(R.os, "fsync", fsync):
                R.write_tree({"a/b.qml": (b"x", 0o644), "run.sh": (big, 0o755)}, dest)
            self.assertEqual(Path(dest, "a/b.qml").read_bytes(), b"x")
            self.assertEqual(Path(dest, "run.sh").read_bytes(), big)
            self.assertEqual(os.stat(os.path.join(dest, "run.sh")).st_mode & 0o777, 0o755)
            self.assertFalse(Path(dest, "old.txt").exists())
            self.assertFalse(Path(dest + ".new").exists() or Path(dest + ".old").exists())
            self.assertGreaterEqual(len(synced), 2 + 3)  # (two files, three folders, and the parent)


class LoginCopy(unittest.TestCase):
    """setup refreshes the login screen's copy of Tessera (./install.sh
    --greeter's /usr/share/tessera) from the checkout, only where there is one."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.repo = self.d / "repo"
        for name in ("shell", "material"):
            (self.repo / name / "modules").mkdir(parents=True)
            (self.repo / name / "shell.qml").write_text(f"// {name}\n")
            (self.repo / name / "modules/A.qml").write_text("Item {}\n")
        (self.repo / "shell/assets/scripts").mkdir(parents=True)
        script = self.repo / "shell/assets/scripts/greeter-start.sh"
        script.write_text("#!/bin/sh\n")
        script.chmod(0o755)
        (self.repo / "shell/__pycache__").mkdir()
        (self.repo / "shell/__pycache__/x.pyc").write_bytes(b"x")
        (self.repo / "shell/link.qml").symlink_to("/etc/shadow")
        (self.repo / "hypr").mkdir()
        (self.repo / "hypr/greeter.lua").write_text("-- greeter\n")
        self.share = self.d / "root/usr/share/tessera"

    def tearDown(self):
        self.tmp.cleanup()

    def refresh(self, src=None):
        return R.refresh_login(str(src or self.repo / "shell"), os.getuid(), prefix=str(self.d / "root"))

    def test_nothing_without_the_login_screen(self):
        self.assertEqual(self.refresh(), [])
        self.assertFalse(self.share.exists())

    def test_copies_the_shell_and_material(self):
        (self.share / "shell").mkdir(parents=True)
        (self.share / "shell/old.qml").write_text("gone\n")
        (self.share / "greeter.lua").write_text("-- old\n\n-- virtual machine (kvm): software cursor\nhl.config({})\n")
        written = self.refresh()
        self.assertEqual(sorted(written), sorted(str(self.share / x) for x in ("shell", "material", "greeter.lua")))
        self.assertEqual((self.share / "material/shell.qml").read_text(), "// material\n")
        self.assertFalse((self.share / "shell/old.qml").exists())
        self.assertFalse((self.share / "shell/__pycache__").exists())
        self.assertFalse((self.share / "shell/link.qml").exists())  # (links aren't followed)
        self.assertEqual(stat.S_IMODE((self.share / "shell/assets/scripts/greeter-start.sh").stat().st_mode), 0o755)
        self.assertEqual(stat.S_IMODE((self.share / "shell/shell.qml").stat().st_mode), 0o644)
        lua = (self.share / "greeter.lua").read_text()
        self.assertTrue(lua.startswith("-- greeter\n"))
        self.assertIn("-- virtual machine (kvm)", lua)  # (install.sh's addition stays)
        self.assertFalse((self.share / "shell.new").exists() or (self.share / "shell.old").exists())
        self.assertEqual(self.refresh(), [])  # nothing changed

    def test_the_rust_login_screen_follows_the_installed_one(self):
        # (the switch put a tessera-ui there; an update refreshes it from
        # yours, as it does the QML copy; it stayed the switch day's before.
        # Yours is accepted as built here: its record has its sha256)
        home = self.d / "home"
        bindir = home / ".local/share/tessera/bin"
        bindir.mkdir(parents=True)
        bindir.chmod(0o755)
        mine = bindir / "tessera-ui"
        record = bindir / "tessera-ui.json"

        def put(data):
            mine.write_bytes(data)
            mine.chmod(0o755)
            record.write_text(json.dumps({"source": "built", "sha256": hashlib.sha256(data).hexdigest()}))
            record.chmod(0o644)
        put(b"\x7fELF new")
        (self.share / "shell").mkdir(parents=True)
        (self.share / "bin").mkdir()
        (self.share / "bin/tessera-ui").write_bytes(b"\x7fELF old")
        real = R.caller_home
        R.caller_home = lambda uid: str(home)
        ui = self.share / "bin/tessera-ui"
        new_sha = hashlib.sha256(b"\x7fELF new").hexdigest()
        try:
            # no record of root's yet (an install from before it): a build of
            # yours isn't taken on its own record's word (audit #802); the
            # QML login screen, its bin/ kept for one that's accepted later
            self.assertIn(str(ui), self.refresh())
            self.assertFalse(ui.exists())
            self.assertTrue((self.share / "bin").is_dir())
            # approved once (login-ui-trust, or the update that built it)
            R.write_login_trust(str(self.d / "root"), built=[new_sha])
            self.assertIn(str(ui), self.refresh())
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            self.assertEqual(stat.S_IMODE(ui.stat().st_mode), 0o755)
            self.assertNotIn(str(ui), self.refresh())  # (unchanged)
            trust = json.loads((self.d / "root" / R.LOGIN_UI_TRUST.lstrip("/")).read_text())
            self.assertEqual(trust["built"], [new_sha])
            self.assertEqual(trust["installed"], {"sha256": new_sha, "how": "built"})
            # one another account could have written: refused, and the login
            # screen keeps the one root last put there (bin/ stays)
            put(b"\x7fELF planted")
            mine.chmod(0o777)
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            self.assertTrue((self.share / "bin").is_dir())
            put(b"\x7fELF new")
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")  # (accepted again: root's record lists it)
            bindir.chmod(0o777)
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            bindir.chmod(0o755)
            record.chmod(0o666)
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            # not a program: refused
            put(b"#!/bin/sh\n")
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            # a build of yours root's record doesn't list (its own record
            # matches it, as a planted one's would): refused, the last one kept
            put(b"\x7fELF rebuilt")
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            # a link: refused
            mine.unlink()
            (self.d / "elsewhere").write_bytes(b"\x7fELF new")
            mine.symlink_to(self.d / "elsewhere")
            self.refresh()
            self.assertEqual(ui.read_bytes(), b"\x7fELF new")
            # the copy there isn't the one root's record names: removed, the
            # QML login screen instead
            ui.write_bytes(b"\x7fELF other")
            self.refresh()
            self.assertFalse(ui.exists())
        finally:
            R.caller_home = real
            bindir.chmod(0o755)
        # (no Rust login screen there, nor its folder: none is added by a refresh)
        shutil.rmtree(self.share / "bin")
        self.assertNotIn(str(ui), self.refresh())
        self.assertFalse(ui.exists())

    def test_from_an_updates_staged_tree(self):
        (self.share / "shell").mkdir(parents=True)
        staged = self.d / "incoming"
        shutil.copytree(self.repo, staged / "tree", symlinks=True)
        self.assertIn(str(self.share / "shell"), self.refresh(staged))
        # (a staged folder of only the helper's files: nothing to copy from)
        self.assertEqual(R.refresh_login(str(self.d / "empty"), os.getuid(), prefix=str(self.d / "root")), [])


class LoginTreeStaged(unittest.TestCase):
    """An update stages the incoming version's whole tree when the login
    screen has its own copy (sysupdate.stage_login_tree)."""

    def test_staged_only_with_a_login_copy(self):
        su = load(SYSUPDATE, "sysupdate_stage")
        with tempfile.TemporaryDirectory() as t:
            repo = Path(t) / "repo"
            for p in ("shell/shell.qml", "material/shell.qml", "hypr/greeter.lua", "README.md"):
                (repo / p).parent.mkdir(parents=True, exist_ok=True)
                (repo / p).write_text(p + "\n")
            git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
            subprocess.run(["git", "init", "-q", str(repo)], check=True)
            subprocess.run(git + ["add", "-A"], check=True)
            subprocess.run(git + ["commit", "-qm", "x"], check=True)
            out = Path(t) / "incoming"
            out.mkdir()
            su.stage_login_tree(str(repo), "HEAD", str(out), copy=str(Path(t) / "missing"))
            self.assertFalse((out / "tree").exists())
            su.stage_login_tree(str(repo), "HEAD", str(out), copy=t)
            self.assertEqual((out / "tree/material/shell.qml").read_text(), "material/shell.qml\n")
            self.assertTrue((out / "tree/hypr/greeter.lua").exists())
            self.assertFalse((out / "tree/README.md").exists())
            self.assertEqual(R.login_tree(str(out)), str(out / "tree"))


class Setup(unittest.TestCase):
    def test_ananicy_rule_only_where_ananicy_is(self):
        with tempfile.TemporaryDirectory() as t:
            R.setup(str(ROOT / "shell"), os.getuid(), prefix=t)
            self.assertFalse((Path(t) / "etc/ananicy.d/tessera.rules").exists())
        with tempfile.TemporaryDirectory() as t:
            (Path(t) / "etc/ananicy.d").mkdir(parents=True)
            written = R.setup(str(ROOT / "shell"), os.getuid(), prefix=t)
            rule = Path(t) / "etc/ananicy.d/tessera.rules"
            self.assertIn(str(rule), written)
            self.assertIn('"tessera-shell"', rule.read_text())

    def test_installs_what_changed(self):
        with tempfile.TemporaryDirectory() as t:
            written = R.setup(str(ROOT / "shell"), os.getuid(), prefix=t)
            self.assertEqual(len(written), len(R.FILES) + len(R.BOOTSPLASH_IDS) + 1)  # (and a folder per boot animation, and root's record of trusted login screens, audit #95)
            self.assertIn(os.path.join(t, R.LOGIN_UI_TRUST.lstrip("/")), written)
            helper = Path(t) / "usr/lib/tessera/tessera-root"
            self.assertEqual(helper.read_bytes(), SOURCE.read_bytes())
            self.assertEqual(stat.S_IMODE(helper.stat().st_mode), 0o755)
            self.assertTrue((Path(t) / "etc/polkit-1/rules.d/49-tessera.rules").exists())
            self.assertTrue((Path(t) / "usr/share/polkit-1/actions/org.tessera.root.policy").exists())
            self.assertTrue((Path(t) / "usr/lib/tessera/qs-wifi-helper.py").exists())
            self.assertEqual(R.setup(str(ROOT / "shell"), os.getuid(), prefix=t), [])  # nothing changed
            helper.chmod(0o777)  # (a wrong mode counts as a change)
            self.assertEqual(R.setup(str(ROOT / "shell"), os.getuid(), prefix=t), [str(helper)])
            self.assertEqual(stat.S_IMODE(helper.stat().st_mode), 0o755)

    def test_policy_actions_match_the_subcommands(self):
        policy = (ROOT / "shell/assets/polkit/org.tessera.root.policy").read_text()
        for sub in ("wallpaper", "login-look", "fix", "wifi-helper", "update", "bootsplash", "login-ui-trust"):
            self.assertIn(f'<action id="org.tessera.root.{sub}">', policy)
            self.assertIn(f'org.freedesktop.policykit.exec.argv1">{sub}<', policy)
        # every action names its first argument (pkexec takes the first action
        # whose program matches, so one without argv1 could shadow the others)
        self.assertEqual(policy.count("key=\"org.freedesktop.policykit.exec.argv1\""), policy.count("<action "))
        self.assertNotIn("<allow_active>yes", policy)


class Broker(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        self.log = d / "calls"
        self.pacman = d / "pacman"
        self.pacman.write_text(FAKE_PACMAN)
        self.pacman.chmod(0o755)
        os.environ["FAKE_LOG"] = str(self.log)

    def tearDown(self):
        os.environ.pop("FAKE_LOG", None)
        self.tmp.cleanup()

    def ask(self, requests):
        ours, theirs = socket.socketpair()
        t = threading.Thread(target=R.serve, args=(theirs, None, str(self.pacman)))
        t.start()
        answers = []
        f = ours.makefile("rb")
        for req in requests:
            ours.sendall((json.dumps(req) + "\n").encode())
            text = ""
            for line in f:
                msg = json.loads(line)
                text += msg.get("out", "")
                if "exit" in msg:
                    answers.append((msg["exit"], text))
                    break
        ours.shutdown(socket.SHUT_RDWR)
        f.close()
        ours.close()
        t.join(5)
        self.assertFalse(t.is_alive())  # (it ends when the update closes its end)
        return answers

    def test_runs_pacman_and_nothing_else(self):
        answers = self.ask([
            {"argv": ["pacman", "-U", "--noconfirm", "--", "/tmp/x.pkg.tar.zst"], "cwd": "/"},
            {"argv": ["rm", "-rf", "/tmp/nothing"], "cwd": "/"},
            {"argv": ["pacman", "-U", "--root", "/mnt", "x"], "cwd": "/"},
            {"argv": "pacman -U x"},
            {"argv": ["pacman", "-D", "--asdeps", "x"], "cwd": "/no/such/folder"},
        ])
        self.assertEqual([a[0] for a in answers], [0, 1, 1, 1, 0])
        self.assertIn("(1/1) upgrading apple_cursor", answers[0][1])
        self.assertIn("refused", answers[1][1])
        calls = self.log.read_text().splitlines()
        self.assertEqual(calls, ["pacman -U --noconfirm -- /tmp/x.pkg.tar.zst", "pacman -D --asdeps x"])

    def test_exit_code_comes_back(self):
        os.environ["FAKE_PACMAN_EXIT"] = "3"
        try:
            self.assertEqual(self.ask([{"argv": ["pacman", "-S", "x"], "cwd": "/"}])[0][0], 3)
        finally:
            os.environ.pop("FAKE_PACMAN_EXIT")


class Plan(unittest.TestCase):
    """sysupdate.py's plan: what it leaves out because the system has it covered."""

    def plan(self, args, installed=(), active=()):
        # pacman -Q and systemctl is-active answer from the lists given
        with tempfile.TemporaryDirectory() as d:
            for name, have in (("pacman", installed), ("systemctl", active)):
                (Path(d) / name).write_text("#!/bin/sh\nfor a; do last=$a; done\ncase \" %s \" in *\" $last \"*) exit 0 ;; esac\nexit 1\n" % " ".join(have))
                (Path(d) / name).chmod(0o755)
            old = os.environ["PATH"]
            os.environ["PATH"] = f"{d}:/usr/bin:/bin"
            try:
                return load(SYSUPDATE, "sysupdate_plan").plan_of(args)
            finally:
                os.environ["PATH"] = old

    def test_no_second_snapshot_next_to_snap_pac(self):
        self.assertEqual(self.plan(["--snapshot", "snapper", "--system"])["steps"][0], "snapshot")
        p = self.plan(["--snapshot", "snapper", "--system"], installed=["snap-pac"])
        self.assertEqual(p["snapshot"], "")
        self.assertNotIn("snapshot", p["steps"])
        self.assertEqual(self.plan(["--snapshot", "timeshift"], installed=["timeshift-autosnap"])["snapshot"], "")
        self.assertEqual(self.plan(["--snapshot", "timeshift"], installed=["snap-pac"])["snapshot"], "timeshift")

    def test_no_power_profiles_daemon_next_to_another_power_manager(self):
        args = ["--install", "power-profiles-daemon,jq"]
        self.assertEqual(self.plan(args)["install"], ["power-profiles-daemon", "jq"])
        self.assertEqual(self.plan(args, installed=["tlp"])["install"], ["jq"])
        self.assertEqual(self.plan(args, active=["auto-cpufreq"])["install"], ["jq"])
        self.assertEqual(self.plan(args, installed=["tuned"])["install"], ["jq"])


class AurInstall(Plan):
    """--aur-install: packages Settings offers (a fingerprint reader's driver)."""

    def test_the_aur_step_installs_them(self):
        p = self.plan(["--aur-install", "libfprint-tod,libfprint-2-tod1-broadcom,fprintd"])
        self.assertEqual([s for s in p["steps"] if s != "setup"], ["aur"])  # (setup: when the installed helper is older)
        su = load(SYSUPDATE, "sysupdate_cmd")
        cmd = su.aur_command("yay", p)
        self.assertEqual(cmd[:4], ["yay", "-S", "--needed", "--noconfirm"])
        self.assertEqual(cmd[cmd.index("--") + 1:], ["libfprint-tod", "libfprint-2-tod1-broadcom", "fprintd"])
        self.assertNotIn("-Sua", cmd)

    def test_names_are_checked(self):
        with self.assertRaises(SystemExit):
            self.plan(["--aur-install", "--root=/tmp"])


class AurHelperChoice(unittest.TestCase):
    """sysupdate.py aur_setup: whatever Arch-based system this is."""

    def setUp(self):
        self.su = load(SYSUPDATE, "sysupdate_choice")
        self.which = self.su.shutil.which  # (the shared shutil module: put back after)

    def choose(self, have=(), repo=(), installed=()):
        su = self.su
        su.shutil.which = lambda n: "/usr/bin/" + n if n in have else None
        su.repo_has = lambda n: n in repo
        su.installed = lambda n: n in installed
        return su.aur_setup()

    def tearDown(self):
        self.su.shutil.which = self.which

    def test_yay_or_paru_there(self):
        self.assertEqual(self.choose(have=("paru",)), ("paru", [], False))

    def test_manjaro_pamac(self):
        self.assertEqual(self.choose(have=("pamac",), repo=("yay",)), ("pamac", [], False))

    def test_from_the_repositories(self):
        # (CachyOS, EndeavourOS, Garuda: yay or paru in their own repositories)
        self.assertEqual(self.choose(repo=("paru",)), ("paru", ["paru"], False))

    def test_plain_arch_builds_yay(self):
        self.assertEqual(self.choose(installed=("git",)), ("yay", ["base-devel"], True))

    def test_pamac_commands(self):
        self.assertEqual(self.su.aur_command("pamac", {"aur_install": ["howdy-next"]}), ["pamac", "build", "--no-confirm", "howdy-next"])
        self.assertEqual(self.su.aur_command("pamac", {"aur_install": [], "ignore": []})[:3], ["pamac", "upgrade", "--aur"])
        # (what you hold back stays held back with pamac too)
        self.assertEqual(self.su.aur_command("pamac", {"aur_install": [], "ignore": ["hyprland", "mesa"]})[-2:], ["--ignore", "hyprland,mesa"])


# What an older Tessera wrote in a login screen's PAM file (removed 27 Nov,
# audit #795): the finger before 22 Nov, then behind its "password once per
# boot" gate. Every setup takes them out (fingerprint_login_retire).
LEGACY_LOGIN_LINE = "-auth      sufficient   pam_fprintd.so max-tries=5 timeout=15   # Tessera fingerprint"


def legacy_login_finger(r, text):
    gate = "/usr/lib/tessera/fingerprint-login"
    return r.pam_with_fingerprint(text, LEGACY_LOGIN_LINE, [r.GATE_CONTROL + gate + " check   " + r.FP_MARK],
                                  ["-session   optional     pam_exec.so quiet " + gate + " mark   " + r.FP_MARK])


class FingerprintPam(unittest.TestCase):
    """tessera-root.py fingerprint: one marked line, first among the rules."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        d = Path(self.dir.name)
        self.etc, self.vendor = d / "etc", d / "vendor"
        self.etc.mkdir()
        self.vendor.mkdir()
        self.module = d / "pam_fprintd.so"
        self.module.write_text("")
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_fp")
        self.r.write_root = lambda dest, data, mode: Path(dest).write_bytes(data)
        # (made-up PAM files: the real PAM check: tests/test_pam_safety.py)
        self.r.login_screen_starts = lambda *a, **k: True
        self.r.pam_problem = lambda *a, **k: ""
        self.r.fingerprint_reader = lambda prefix="/": True  # (hardware: HardwareGates' tests)

    def tearDown(self):
        self.dir.cleanup()

    def run_fp(self, on, where):
        return self.r.fingerprint(on, where, etc=str(self.etc), vendor=str(self.vendor), module=(str(self.module),))

    def test_sudo_on_and_off(self):
        original = "#%PAM-1.0\nauth\t\tinclude\t\tsystem-auth\naccount\t\tinclude\t\tsystem-auth\n"
        (self.etc / "sudo").write_text(original)
        self.run_fp(True, "sudo")
        lines = (self.etc / "sudo").read_text().splitlines()
        self.assertEqual(lines[0], "#%PAM-1.0")
        self.assertIn("pam_fprintd.so", lines[1])
        self.assertIn("sufficient", lines[1])
        self.run_fp(True, "sudo")  # (twice: still one line)
        self.assertEqual((self.etc / "sudo").read_text().count("pam_fprintd"), 1)
        self.run_fp(False, "sudo")
        self.assertEqual((self.etc / "sudo").read_text(), original)

    def test_off_isnt_refused_for_the_systems_own_problem(self):
        # (audit #797: a problem the file has just the same with our line in
        # it is the system's, not ours; a new one still refuses)
        original = "#%PAM-1.0\nauth\t\tinclude\t\tsystem-auth\n"
        (self.etc / "sudo").write_text(original)
        self.run_fp(True, "sudo")
        self.r.pam_problem = lambda *a, **k: "sudo: the system's own"
        (self.etc / "polkit-1").write_text(original)
        with self.assertRaises(self.r.Refused):
            self.run_fp(True, "polkit")  # (on: still refused)
        self.run_fp(False, "sudo")
        self.assertEqual((self.etc / "sudo").read_text(), original)
        self.r.pam_problem = lambda *a, **k: ""
        self.run_fp(True, "sudo")
        self.r.pam_problem = lambda etc, name, text, **k: "" if "pam_fprintd" in text else "sudo: only without it"
        with self.assertRaises(self.r.Refused):
            self.run_fp(False, "sudo")
        self.assertIn("pam_fprintd", (self.etc / "sudo").read_text())

    def test_a_vendor_file_is_copied_to_etc(self):
        (self.vendor / "polkit-1").write_text("#%PAM-1.0\n\nauth include system-auth\n")
        self.assertEqual(self.run_fp(True, "polkit"), [str(self.etc / "polkit-1")])
        self.assertIn("pam_fprintd", (self.etc / "polkit-1").read_text())
        self.assertNotIn("pam_fprintd", (self.vendor / "polkit-1").read_text())
        # (off again: the copy goes, and the package's own file is used)
        self.assertEqual(self.run_fp(False, "polkit"), [str(self.etc / "polkit-1")])
        self.assertFalse((self.etc / "polkit-1").exists())

    def test_the_login_screen_never_takes_a_finger(self):
        # (audit #795: no "password once per boot" mode; the login screen
        # always takes the password, so nothing is written for it)
        original = "#%PAM-1.0\n\nauth include system-local-login\nsession include system-local-login\n"
        (self.etc / "greetd").write_text(original)
        (self.etc / "ly").write_text(original)
        with self.assertRaisesRegex(self.r.Refused, "always takes your password"):
            self.run_fp(True, "login")
        self.assertEqual((self.etc / "greetd").read_text(), original)
        self.assertEqual((self.etc / "ly").read_text(), original)
        self.assertNotIn("login", self.r.FP_LINES)
        with self.assertRaises(self.r.Refused):
            self.r.fingerprint_file(True, "login", "greetd", str(self.etc), str(self.vendor))
        # (sudo and polkit: a finger or the password, at every prompt: one
        # sufficient line, nothing remembered between prompts)
        for where in ("sudo", "polkit"):
            self.assertIn("sufficient   pam_fprintd.so", self.r.FP_LINES[where])
            self.assertNotIn("pam_exec", self.r.FP_LINES[where])

    def test_off_login_takes_out_what_an_older_tessera_wrote(self):
        original = "#%PAM-1.0\n\nauth include system-local-login\nsession include system-local-login\n"
        (self.etc / "greetd").write_text(legacy_login_finger(self.r, original))
        (self.etc / "sddm").write_text(original)
        self.assertEqual(self.run_fp(False, "login"), [str(self.etc / "greetd")])
        self.assertEqual((self.etc / "greetd").read_text(), original)
        self.assertEqual((self.etc / "sddm").read_text(), original)

    def test_setup_retires_the_login_finger_and_its_gate(self):
        # (every form an older Tessera wrote: before 22 Nov's gate, the old
        # gate's control, and the gated finger of 22-27 Nov)
        root = Path(self.dir.name) / "root"
        etc = root / "etc/pam.d"
        etc.mkdir(parents=True)
        base = "#%PAM-1.0\n\nauth include system-local-login\nsession include system-local-login\n"
        sudo = "#%PAM-1.0\nauth include system-auth\n"
        (etc / "greetd").write_text(legacy_login_finger(self.r, base))
        (etc / "ly").write_text(legacy_login_finger(self.r, base).replace(self.r.GATE_CONTROL, self.r.OLD_GATE_CONTROL))
        (etc / "sddm").write_text("#%PAM-1.0\n\n" + LEGACY_LOGIN_LINE + "\nauth include system-login\n")
        (etc / "sudo").write_text(self.r.pam_with_fingerprint(sudo, self.r.FP_LINES["sudo"]))
        gate = root / self.r.FP_GATE.lstrip("/")
        gate.parent.mkdir(parents=True)
        gate.write_bytes(b"#!/bin/sh\nexit 1\n")
        r = self.r

        def write(dest, data, mode):
            Path(dest).parent.mkdir(parents=True, exist_ok=True)
            Path(dest).write_bytes(data)
        r.write_root = write
        done = r.fingerprint_refresh(str(root))
        self.assertEqual(sorted(done), sorted(["/etc/pam.d/greetd", "/etc/pam.d/ly", "/etc/pam.d/sddm", r.FP_GATE]))
        self.assertEqual((etc / "greetd").read_text(), base)
        self.assertEqual((etc / "ly").read_text(), base)
        self.assertEqual((etc / "sddm").read_text(), "#%PAM-1.0\n\nauth include system-login\n")
        self.assertFalse(gate.exists())
        # (sudo's finger stays: a finger or the password, every time)
        self.assertEqual((etc / "sudo").read_text(), self.r.pam_with_fingerprint(sudo, self.r.FP_LINES["sudo"]))
        self.assertEqual(r.fingerprint_refresh(str(root)), [])  # (once)

    def test_a_refused_login_file_keeps_its_lines_and_setup_goes_on(self):
        root = Path(self.dir.name) / "root"
        etc = root / "etc/pam.d"
        etc.mkdir(parents=True)
        base = "#%PAM-1.0\n\nauth include system-local-login\n"
        (etc / "greetd").write_text(legacy_login_finger(self.r, base))
        (etc / "ly").write_text(legacy_login_finger(self.r, base))
        r = self.r
        r.write_root = lambda dest, data, mode: Path(dest).write_bytes(data)
        # (a problem only without our lines: the removal is refused there)
        r.pam_problem = lambda etc, name, text, **k: "greetd: a problem" if name == "greetd" and "pam_fprintd" not in text else ""
        done = r.fingerprint_refresh(str(root))
        self.assertIn("/etc/pam.d/ly", done)
        self.assertNotIn("/etc/pam.d/greetd", done)
        self.assertEqual((etc / "greetd").read_text(), legacy_login_finger(self.r, base))
        self.assertEqual((etc / "ly").read_text(), base)

    def test_rescue_undo_puts_back_no_login_finger(self):
        src = (SCRIPTS / "tessera-root.py").read_text()
        at = src.index("def rescue_undo(")
        body = src[at:src.index("\ndef ", at + 10)]
        self.assertIn('if name in FP_FILES["login"]:\n            text = pam_without_fingerprint(text)', body)

    def test_refused_without_fprintd_or_for_anything_else(self):
        (self.etc / "sudo").write_text("#%PAM-1.0\nauth include system-auth\n")
        self.module.unlink()
        with self.assertRaises(self.r.Refused):
            self.run_fp(True, "sudo")
        self.run_fp(False, "sudo")  # (taking it out still works)
        with self.assertRaises(self.r.Refused):
            self.run_fp(True, "shadow")


class PasskeysRetired(unittest.TestCase):
    """Passkeys were removed (2026-11-23 audit #11: a program running as the
    user could approve its own sudo). setup takes out what an older Tessera
    wrote: the marked PAM lines, the key list, the gate and the udev rule."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.prefix = Path(self.dir.name)
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_pk")

        def write(dest, data, mode):
            Path(dest).parent.mkdir(parents=True, exist_ok=True)
            Path(dest).write_bytes(data)
            os.chmod(dest, mode)
        self.r.write_root = write
        # (the real PAM check: tests/test_pam_safety.py)
        self.r.login_screen_starts = lambda *a, **k: True
        self.r.pam_problem = lambda *a, **k: ""

    def tearDown(self):
        self.dir.cleanup()

    def at(self, path):
        return self.prefix / path.lstrip("/")

    def test_an_update_takes_everything_out(self):
        pam = self.at("/etc/pam.d")
        pam.mkdir(parents=True)
        gate = self.r.GATE_CONTROL + self.r.PK_GATE + "   " + self.r.PK_MARK + "\n"
        key = "-auth      sufficient   pam_u2f.so authfile=/etc/tessera/passkeys-u2f cue   " + self.r.PK_MARK + "\n"
        (pam / "sudo").write_text("#%PAM-1.0\n" + gate + key + "auth include system-auth\n")
        (pam / "greetd").write_text("#%PAM-1.0\n" + gate + key + "auth include login\n")
        (pam / "ly").write_text("#%PAM-1.0\nauth include login\n")
        for f in (self.r.PK_KEYS, self.r.PK_GATE, self.r.PK_RULE):
            self.at(f).parent.mkdir(parents=True, exist_ok=True)
            self.at(f).write_text("x\n")
        calls = []
        done = self.r.passkeys_retire(str(self.prefix), run=lambda cmd, **k: calls.append(cmd))
        self.assertEqual(sorted(done), sorted(["/etc/pam.d/sudo", "/etc/pam.d/greetd", self.r.PK_KEYS, self.r.PK_GATE, self.r.PK_RULE]))
        self.assertEqual((pam / "sudo").read_text(), "#%PAM-1.0\nauth include system-auth\n")
        self.assertEqual((pam / "greetd").read_text(), "#%PAM-1.0\nauth include login\n")
        self.assertEqual((pam / "ly").read_text(), "#%PAM-1.0\nauth include login\n")
        for f in (self.r.PK_KEYS, self.r.PK_GATE, self.r.PK_RULE):
            self.assertFalse(self.at(f).exists())
        self.assertEqual(calls, [])  # (udev reloads only for the real system)
        # (a second update changes nothing)
        self.assertEqual(self.r.passkeys_retire(str(self.prefix)), [])

    def test_a_file_pam_refuses_stays(self):
        pam = self.at("/etc/pam.d")
        pam.mkdir(parents=True)
        text = "#%PAM-1.0\n-auth sufficient pam_u2f.so   " + self.r.PK_MARK + "\nauth include system-auth\n"
        (pam / "sudo").write_text(text)
        self.r.pam_problem = lambda *a, **k: "a stand-in refusal"
        self.assertEqual(self.r.passkeys_retire(str(self.prefix)), [])
        self.assertEqual((pam / "sudo").read_text(), text)

    def test_no_commands_or_actions_left(self):
        policy = (ROOT / "shell/assets/polkit/org.tessera.root.policy").read_text()
        self.assertNotIn("passkeys", policy)
        src = (SCRIPTS / "tessera-root.py").read_text()
        self.assertNotIn('cmd == "passkeys', src)
        self.assertNotIn("pam_u2f.so", src)
        self.assertFalse((ROOT / "native/tessera-passkeys").exists())


class WifiDaemons(unittest.TestCase):
    """fix wifidaemons: iwd off, and the Wi-Fi card given back the interface
    iwd takes away as it stops (9 Dec: it left the laptop without Wi-Fi)"""

    def run_script(self, nmconf="", nm_active=True, cards=(("phy0", False),)):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            bin_, sys_, log = d / "bin", d / "sys", d / "log"
            bin_.mkdir()
            for name, body in {"systemctl": 'echo "systemctl $*" >> "$LOG"; case "$*" in *is-active*) exit %d;; esac' % (0 if nm_active else 3),
                               "NetworkManager": 'printf "%b" "$NMCONF"',
                               "iw": 'echo "iw $*" >> "$LOG"'}.items():
                (bin_ / name).write_text("#!/bin/sh\n" + body + "\n")
                (bin_ / name).chmod(0o755)
            for phy, has_net in cards:
                (sys_ / "class/ieee80211" / phy / "device").mkdir(parents=True)
                if has_net:
                    (sys_ / "class/ieee80211" / phy / "device/net/wlan0").mkdir(parents=True)
                    (sys_ / "class/net/wlan0").mkdir(parents=True, exist_ok=True)
            env = {"PATH": f"{bin_}:/usr/bin:/bin", "LOG": str(log), "NMCONF": nmconf, "TESSERA_SYSFS": str(sys_), "TESSERA_WIFI_SETTLE": "0"}
            r = subprocess.run(R.FIXES["wifidaemons"], env=env, capture_output=True, text=True, timeout=20)
            return r.returncode, log.read_text() if log.exists() else ""

    def test_iwd_off_and_the_card_gets_its_interface_back(self):
        code, log = self.run_script()
        self.assertEqual(code, 0)
        self.assertIn("systemctl disable --now iwd", log)
        self.assertIn("iw phy phy0 interface add wlan0 type managed", log)
        # (a card that still has one: left alone; the next name is free)
        code, log = self.run_script(cards=(("phy0", True), ("phy1", False)))
        self.assertNotIn("phy phy0", log)
        self.assertIn("iw phy phy1 interface add wlan1 type managed", log)

    def test_never_when_networkmanager_uses_iwd_or_isnt_running(self):
        for kw in ({"nmconf": "[device]\\nwifi.backend=iwd\\n"}, {"nm_active": False}):
            code, log = self.run_script(**kw)
            self.assertNotEqual(code, 0, kw)
            self.assertNotIn("disable", log, kw)
            self.assertNotIn("iw phy", log, kw)


class Monitors(unittest.TestCase):
    """tessera-root.py monitors: i2c-dev now and at every start (GitHub #3)"""

    def test_loads_i2c_dev_now_and_at_start(self):
        with tempfile.TemporaryDirectory() as d:
            r = load(SCRIPTS / "tessera-root.py", "tessera_root_mon")

            def write(dest, data, mode):
                Path(dest).parent.mkdir(parents=True, exist_ok=True)
                Path(dest).write_bytes(data)
            r.write_root = write
            calls = []
            run = lambda cmd, **kw: (calls.append(cmd), subprocess.CompletedProcess(cmd, 0, "", ""))[1]
            changed = r.monitors(etc=str(Path(d) / "etc"), run=run)
            conf = Path(d) / "etc/modules-load.d/tessera-i2c-dev.conf"
            self.assertEqual(conf.read_text(), "i2c-dev\n")
            self.assertEqual(changed, [str(conf)])
            self.assertIn(["modprobe", "i2c-dev"], calls)
            # (again: nothing written, the module asked for again)
            self.assertEqual(r.monitors(etc=str(Path(d) / "etc"), run=run), [])
            fail = lambda cmd, **kw: subprocess.CompletedProcess(cmd, 1 if cmd[0] == "modprobe" else 0, "", "")
            with self.assertRaises(r.Refused):
                r.monitors(etc=str(Path(d) / "etc"), run=fail)


class PhoneCam(unittest.TestCase):
    """tessera-root.py phonecam: the v4l2loopback drop-ins, and loading it;
    its camera known by its name, beside another app's (never changed)."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        d = Path(self.dir.name)
        self.etc, self.dev, self.sys, self.lib = d / "etc", d / "dev", d / "sys", d / "lib"
        for x in (self.etc, self.dev, self.sys, self.lib):
            x.mkdir()
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_cam")

        def write(dest, data, mode):
            Path(dest).parent.mkdir(parents=True, exist_ok=True)
            Path(dest).write_bytes(data)
        self.r.write_root = write
        self.calls = []

    def tearDown(self):
        self.dir.cleanup()

    def device(self, n, name):
        (self.dev / f"video{n}").write_text("")
        (self.sys / f"video{n}").mkdir(exist_ok=True)
        (self.sys / f"video{n}/name").write_text(name + "\n")

    def other_app(self, text, name="mira-v4l2loopback.conf"):
        p = self.etc / "modprobe.d" / name
        p.parent.mkdir(exist_ok=True)
        p.write_text(text)
        return p

    def fake(self, modinfo=0, load=0, appears=True):
        def run(cmd, **kw):
            self.calls.append(cmd)
            rc = modinfo if cmd[0] == "modinfo" else load if cmd == ["modprobe", "v4l2loopback"] else 0
            if cmd == ["modprobe", "v4l2loopback"] and rc == 0 and appears:
                # (the module made the devices our file names)
                opts = self.r.v4l2_options((self.etc / "modprobe.d/tessera-phonecam.conf").read_text())
                for n, name in zip(opts["video_nr"].split(","), opts["card_label"].split(",")):
                    self.device(n, name)
            return subprocess.CompletedProcess(cmd, rc, "", "")
        return run

    def cam(self, on, **kw):
        return self.r.phonecam(on, etc=str(self.etc), run=self.fake(**kw), dev_dir=str(self.dev), sys_dir=str(self.sys), lib_dirs=(str(self.lib),))

    def conf(self):
        return (self.etc / "modprobe.d/tessera-phonecam.conf").read_text()

    def test_on(self):
        changed = self.cam(True)
        self.assertEqual(len(changed), 2)
        self.assertEqual(self.conf(), 'options v4l2loopback devices=1 video_nr=42 card_label="Phone camera" exclusive_caps=1\n')
        self.assertEqual((self.etc / "modules-load.d/tessera-phonecam.conf").read_text(), "v4l2loopback\n")
        self.assertIn(["modprobe", "v4l2loopback"], self.calls)
        self.assertEqual(self.r.phonecam_device(str(self.sys)), 42)

    def test_already_there(self):
        self.device(42, "Phone camera")
        self.cam(True)
        self.assertNotIn(["modprobe", "-r", "v4l2loopback"], self.calls)  # (a camera in use isn't pulled away)

    def test_another_apps_camera_at_42(self):
        # (another app's file and its camera, loaded: ours goes beside it, at 43)
        theirs = 'options v4l2loopback exclusive_caps=1 video_nr=42 card_label="Mira Phone Camera"\n'
        p = self.other_app(theirs)
        self.device(42, "Mira Phone Camera")
        self.cam(True)
        self.assertEqual(p.read_text(), theirs)  # (never changed)
        self.assertEqual(self.conf(), 'options v4l2loopback devices=2 video_nr=42,43 card_label="Mira Phone Camera,Phone camera" exclusive_caps=1,1\n')
        self.assertEqual(self.r.phonecam_device(str(self.sys)), 43)
        self.assertEqual(self.r.v4l_name(42, str(self.sys)), "Mira Phone Camera")

    def test_a_name_like_ours_isnt_ours(self):
        self.device(42, "Mira Phone Camera")
        self.assertIsNone(self.r.phonecam_device(str(self.sys)))
        self.assertEqual(self.r.phonecam_number(set(), str(self.dev), str(self.sys)), 43)
        self.device(43, "OBS Virtual Camera")
        self.assertEqual(self.r.phonecam_number({44}, str(self.dev), str(self.sys)), 45)

    def test_their_file_read_after_ours_is_refused(self):
        p = self.other_app("options v4l2loopback video_nr=42\n", "zz-cams.conf")
        with self.assertRaises(self.r.Refused):
            self.cam(True)
        self.assertFalse((self.etc / "modprobe.d/tessera-phonecam.conf").exists())
        self.assertEqual(p.read_text(), "options v4l2loopback video_nr=42\n")

    def test_their_devices_kept_as_their_file_makes_them(self):
        (self.lib / "cams.conf").write_text("# two\noptions v4l2loopback devices=2 video_nr=10,11 max_buffers=4\noptions snd-foo x=1\n")
        self.cam(True)
        self.assertEqual(self.conf(), 'options v4l2loopback devices=3 video_nr=10,11,42 card_label="Dummy video device (0x0000),Dummy video device (0x0001),Phone camera" exclusive_caps=0,0,1 max_buffers=4\n')

    def test_options_read(self):
        self.assertEqual(self.r.v4l2_options('options v4l2loopback video_nr=3,4 card_label="a b","c" # x\noptions other y=1'), {"video_nr": "3,4", "card_label": "a b,c"})

    def test_no_module(self):
        with self.assertRaises(self.r.Refused):
            self.cam(True, modinfo=1)
        self.assertFalse((self.etc / "modprobe.d").exists())

    def test_busy(self):
        with self.assertRaises(self.r.Refused):
            self.cam(True, load=1)

    def test_loaded_by_another_app(self):
        # (modprobe -r refused, modprobe a no-op: no camera named ours)
        with self.assertRaises(self.r.Refused):
            self.cam(True, appears=False)

    def test_off(self):
        self.cam(True)
        changed = self.cam(False)
        self.assertEqual(len(changed), 2)
        self.assertFalse((self.etc / "modprobe.d/tessera-phonecam.conf").exists())
        self.assertIn(["modprobe", "-r", "v4l2loopback"], self.calls)

    def test_off_keeps_another_apps_camera(self):
        self.other_app('options v4l2loopback video_nr=42 card_label="Mira Phone Camera"\n')
        self.device(42, "Mira Phone Camera")
        self.cam(True)
        self.calls.clear()
        self.cam(False)
        self.assertNotIn(["modprobe", "-r", "v4l2loopback"], self.calls)
        self.assertTrue((self.etc / "modprobe.d/mira-v4l2loopback.conf").exists())


class FaceUnlock(unittest.TestCase):
    """tessera-root.py face: Howdy's camera in its config, and faces only for
    the person who asked."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        d = Path(self.dir.name)
        self.config = d / "config.ini"
        self.models = d / "models"
        self.models.mkdir()
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_face")
        self.r.write_root = lambda dest, data, mode: Path(dest).write_bytes(data)
        self.calls = []
        self.uid = os.getuid()
        self.me = __import__("pwd").getpwuid(self.uid).pw_name

    def tearDown(self):
        self.dir.cleanup()

    def face(self, args, exists=lambda p: True, which=lambda n: "/usr/bin/howdy"):
        def run(cmd, **kw):
            self.calls.append(cmd)
            return subprocess.CompletedProcess(cmd, 0, "", "")
        return self.r.face(args, self.uid, run=run, config=str(self.config), exists=exists, which=which, models=str(self.models))

    def test_setup_sets_the_camera(self):
        self.config.write_text("[core]\nno_confirmation = false\n\n[video]\ndevice_path = none\ndark_threshold = 60\n")
        cam = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:6:1.2-video-index0"
        self.face(["setup", cam])
        text = self.config.read_text()
        self.assertIn("device_path = " + cam, text)
        self.assertEqual(text.count("device_path"), 1)
        self.assertIn("dark_threshold = 60", text)
        self.assertIn(["/usr/bin/howdy", "download-models"], self.calls)

    def test_setup_without_a_video_section(self):
        self.config.write_text("[core]\nx = 1\n")
        (self.models / "a.onnx").write_text("")
        self.face(["setup", "/dev/video2"])
        self.assertTrue(self.config.read_text().endswith("[video]\ndevice_path = /dev/video2\n"))
        self.assertEqual(self.calls, [])  # (models already there)

    def test_not_a_camera(self):
        for bad in ("/etc/shadow", "/dev/video2; rm -rf /", "/dev/v4l/by-path/../../etc/passwd"):
            with self.assertRaises(self.r.Refused):
                self.face(["setup", bad])
        with self.assertRaises(self.r.Refused):
            self.face(["setup", "/dev/video9"], exists=lambda p: False)

    def test_faces_are_the_callers(self):
        self.face(["add"])
        self.face(["clear"])
        self.assertEqual(self.calls[0][:5], ["/usr/bin/howdy", "-U", self.me, "--plain", "-y"])
        self.assertEqual(self.calls[1], ["/usr/bin/howdy", "-U", self.me, "-y", "clear"])
        with self.assertRaises(self.r.Refused):
            self.face(["add", "someone-else"])

    def test_no_howdy(self):
        with self.assertRaises(self.r.Refused):
            self.face(["add"], which=lambda n: None)

    # ── face for administrator prompts (opt-in, infrared cameras only) ──
    POLKIT = "#%PAM-1.0\n\nauth       include      system-auth\naccount    include      system-auth\npassword   include      system-auth\nsession    include      system-auth\n"
    # (this laptop's: a finger first, set up by hand, then the password)
    POLKIT_FP = ("#%PAM-1.0\n\nauth       sufficient   pam_fprintd.so max-tries=2 timeout=10\nauth       include      system-auth\n"
                 "account    include      system-auth\npassword   include      system-auth\nsession    include      system-auth\n")

    def test_polkit_gets_the_ir_face_first_and_keeps_the_rest(self):
        t = self.r.polkit_with_face(self.POLKIT_FP)
        lines = t.splitlines()
        self.assertEqual(lines[0], "#%PAM-1.0")
        self.assertIn("sufficient", lines[2])
        self.assertIn("pam_howdy.so", lines[2])
        # the finger and the password exactly as they were, after the face
        self.assertEqual(lines[3], "auth       sufficient   pam_fprintd.so max-tries=2 timeout=10")
        self.assertEqual(lines[4], "auth       include      system-auth")
        self.assertEqual([l for l in lines if self.r.FACE_MARK not in l], self.POLKIT_FP.splitlines())
        # never the blink, never the regular camera's PAM file
        self.assertNotIn("pam_exec", t)
        self.assertNotIn("face_live", t)
        self.assertNotIn("tessera-face-rgb", t)
        # again: still one face line (ours from before taken out)
        self.assertEqual(self.r.polkit_with_face(t).count(self.r.FACE_MARK), 1)

    def test_the_dropin_is_a_view_not_an_edit(self):
        d = self.r.face_dropin("/var/lib/tessera/face/polkit-1", "/etc/pam.d/polkit-1")
        self.assertIn("BindReadOnlyPaths=/var/lib/tessera/face/polkit-1:/etc/pam.d/polkit-1", d)
        self.assertIn("DeviceAllow=char-video4linux rw", d)

    def test_infrared_is_told_by_name_or_greyscale(self):
        sysd = Path(self.dir.name) / "v4l"
        for dev, name in (("video0", "Integrated Camera"), ("video2", "Integrated IR Camera"), ("video4", "Integrated Camera")):
            (sysd / dev).mkdir(parents=True)
            (sysd / dev / "name").write_text(name + "\n")
        y8 = int.from_bytes(b"GREY", "little")
        grey = lambda d: [y8] if d.endswith("video4") else [0x56595559]
        self.assertFalse(self.r.is_infrared("/dev/video0", str(sysd), grey))
        self.assertTrue(self.r.is_infrared("/dev/video2", str(sysd), grey))
        self.assertTrue(self.r.is_infrared("/dev/video4", str(sysd), grey))  # (only greyscale)
        self.assertFalse(self.r.is_infrared("/dev/video0", str(sysd), lambda d: []))

    def admin_tree(self, unit=True, polkit=None):
        p = Path(self.dir.name) / "sys"
        (p / "etc/pam.d").mkdir(parents=True)
        (p / "etc/pam.d/polkit-1").write_text(polkit or self.POLKIT_FP)
        if unit:
            (p / "usr/lib/systemd/system").mkdir(parents=True)
            (p / "usr/lib/systemd/system/polkit-agent-helper@.service").write_text("[Service]\n")
        (p / "etc/systemd/system/polkit-agent-helper@.service.d").mkdir(parents=True)
        (p / "var/lib/tessera/face").mkdir(parents=True)  # (the stub write_root makes no folders)
        self.config.write_text(f"[video]\ndevice_path = {self.IR}\n")
        return p

    IR = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:5:1.2-video-index0"

    def admin_on(self, prefix, kind="ir", device=IR, infrared=lambda d, ir=IR: d == ir):
        return self.r.face_admin_on(self.uid, device, kind, exists=lambda p: True, which=lambda n: "/usr/bin/howdy",
                                    prefix=str(prefix), run=lambda *a, **k: None, config=str(self.config), infrared=infrared)

    def test_admin_on_and_off_with_infrared(self):
        p = self.admin_tree()
        self.admin_on(p)
        self.assertEqual((p / "etc/pam.d/polkit-1").read_text(), self.POLKIT_FP)  # (polkit's own file: untouched)
        copy = (p / "var/lib/tessera/face/polkit-1").read_text()
        self.assertIn("pam_howdy", copy)
        self.assertIn("pam_fprintd.so max-tries=2 timeout=10", copy)
        self.assertNotIn("pam_exec", copy)
        dropin = p / "etc/systemd/system/polkit-agent-helper@.service.d/50-tessera-face.conf"
        self.assertTrue(dropin.exists())
        self.r.face_admin_off(self.uid, prefix=str(p), run=lambda *a, **k: None)
        self.assertFalse(dropin.exists())
        self.assertFalse((p / "var/lib/tessera/face/polkit-1").exists())

    def test_face_admins_copy_follows_polkits_pam_file(self):
        p = self.admin_tree()
        noop = lambda *a, **k: None
        # (face admin off: nothing to follow)
        self.assertEqual(self.refresh(p), [])
        self.assertFalse((p / "var/lib/tessera/face/polkit-1").exists())
        self.admin_on(p)
        copy = p / "var/lib/tessera/face/polkit-1"
        dropin = p / "etc/systemd/system/polkit-agent-helper@.service.d/50-tessera-face.conf"
        self.assertIn("pam_fprintd", copy.read_text())
        # fingerprint off for administrator prompts: the copy loses it too
        without = "".join(l + "\n" for l in self.POLKIT_FP.splitlines() if "pam_fprintd" not in l)
        (p / "etc/pam.d/polkit-1").write_text(without)
        self.assertEqual(self.refresh(p), [str(copy)])
        self.assertNotIn("pam_fprintd", copy.read_text())
        self.assertIn("pam_howdy", copy.read_text())
        self.assertEqual(self.refresh(p), [])  # (nothing changed)
        # /etc's copy gone (the package's file again): the drop-in follows it
        (p / "etc/pam.d/polkit-1").unlink()
        (p / "usr/lib/pam.d").mkdir(parents=True)
        (p / "usr/lib/pam.d/polkit-1").write_text(self.POLKIT_FP)
        self.refresh(p)
        self.assertIn(":/usr/lib/pam.d/polkit-1", dropin.read_text())
        self.assertIn("pam_fprintd", copy.read_text())
        # no PAM file for polkit at all: face admin is undone
        (p / "usr/lib/pam.d/polkit-1").unlink()
        self.refresh(p)
        self.assertFalse(dropin.exists() or copy.exists())

    def test_a_regular_camera_never_approves_administrators(self):
        p = self.admin_tree()
        dropin = p / "etc/systemd/system/polkit-agent-helper@.service.d/50-tessera-face.conf"
        # asked for a regular camera
        with self.assertRaises(self.r.Refused) as e:
            self.admin_on(p, kind="rgb")
        self.assertIn("regular camera", str(e.exception))
        # asked as "ir", but Howdy's camera is a regular one
        self.config.write_text("[video]\ndevice_path = /dev/video0\n")
        with self.assertRaises(self.r.Refused):
            self.admin_on(p, device="/dev/video0")
        # asked for the infrared one while Howdy watches the regular one
        with self.assertRaises(self.r.Refused):
            self.admin_on(p, device=self.IR)
        self.assertFalse(dropin.exists())
        # (and through the command line too)
        with self.assertRaises(self.r.Refused):
            self.face(["admin", "on", "/dev/video0", "rgb"])

    def test_no_helper_service_no_admin(self):
        q = Path(self.dir.name) / "q"
        (q / "etc/pam.d").mkdir(parents=True)
        (q / "etc/pam.d/polkit-1").write_text(self.POLKIT)
        self.config.write_text(f"[video]\ndevice_path = {self.IR}\n")
        with self.assertRaises(self.r.Refused):
            self.admin_on(q)  # (a setuid-only polkit: no service to give a camera)

    def test_admin_needs_a_camera_name_that_stays_the_same(self):
        # (audit #799: /dev/videoN can be the colour camera after a reboot)
        p = self.admin_tree()
        self.config.write_text("[video]\ndevice_path = /dev/video2\n")
        with self.assertRaises(self.r.Refused) as e:
            self.admin_on(p, device="/dev/video2", infrared=lambda d: True)
        self.assertIn("by-path", str(e.exception))
        # on, then Howdy's camera turns out not infrared (or renamed): undone
        self.config.write_text(f"[video]\ndevice_path = {self.IR}\n")
        self.admin_on(p)
        dropin = p / "etc/systemd/system/polkit-agent-helper@.service.d/50-tessera-face.conf"
        self.assertTrue(dropin.exists())
        self.refresh(p)
        self.assertTrue(dropin.exists())
        self.r.face_admin_refresh(prefix=str(p), run=lambda *a, **k: None, config=str(self.config),
                                  infrared=lambda d: False, exists=lambda d: True)
        self.assertFalse(dropin.exists())
        self.admin_on(p)
        self.config.write_text("[video]\ndevice_path = /dev/video0\n")
        self.refresh(p)
        self.assertFalse(dropin.exists())

    def refresh(self, p):
        return self.r.face_admin_refresh(prefix=str(p), run=lambda *a, **k: None, config=str(self.config),
                                         infrared=lambda d: True, exists=lambda d: True)


class SysUpdate(unittest.TestCase):
    """The whole real (not --fake) run: one pkexec, the AUR's pacman through it."""

    def setUp(self):
        if os.path.exists("/var/lib/pacman/db.lck"):
            self.skipTest("a real pacman is running")
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        self.bin = d / "bin"
        self.bin.mkdir()
        for name, text in (("pacman", FAKE_PACMAN), ("pkexec", FAKE_PKEXEC), ("yay", FAKE_YAY)):
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        self.sysroot = d / "root"
        self.sysroot.mkdir()
        self.run_dir = d / "run"
        self.run_dir.mkdir(mode=0o700)
        self.log = d / "calls"
        self.env = dict(os.environ, PATH=f"{self.bin}:/usr/bin:/bin", XDG_RUNTIME_DIR=str(self.run_dir),
                        TESSERA_SYSTEM_ROOT=str(self.sysroot), FAKE_LOG=str(self.log), FAKE_PACMAN=str(self.bin / "pacman"),
                        HELPER_SOURCE=str(SOURCE), XDG_STATE_HOME=str(d / "state"))
        for k in ("TESSERA_FAKE_SYSUPDATE", "TESSERA_SANDBOX"):
            self.env.pop(k, None)

    def tearDown(self):
        self.tmp.cleanup()

    def sysupdate(self, *args):
        return subprocess.run([sys.executable, "-I", str(SYSUPDATE), *args], env=self.env, capture_output=True, text=True, timeout=60)

    def status(self):
        return json.loads((self.run_dir / "tessera-sysupdate/status.json").read_text())

    def test_one_password_for_the_system_and_the_aur(self):
        self.assertEqual(self.sysupdate("helper-status").returncode, 1)  # not installed yet
        p = self.sysupdate("run", "--system", "--aur")
        self.assertEqual(p.returncode, 0, p.stderr)
        st = self.status()
        self.assertEqual(st["state"], "done", (st, (self.run_dir / "tessera-sysupdate/log").read_text()))
        self.assertEqual(st["steps"], ["setup", "system", "aur"])
        self.assertIn("vim", st["upgraded"])
        self.assertIn("apple_cursor", st["upgraded"])  # (yay's pacman -U, through the root part)
        calls = self.log.read_text().splitlines()
        # one pkexec: this folder's helper (not installed yet), which installs itself
        pk = [c for c in calls if c.startswith("pkexec ")]
        self.assertEqual(len(pk), 1, calls)
        self.assertRegex(pk[0], re.escape(f"{SOURCE} update --system --setup {ROOT / 'shell'}") + r"( --trust-built [0-9a-f]{64})? --broker")
        # yay asks tessera-sudo, never pkexec
        yay = [c for c in calls if c.startswith("yay ")][0]
        self.assertIn(f"--sudo {SHIM}", yay)
        self.assertNotIn("pkexec", yay)
        # pacman only, and only as allowed
        # (pacman -Q before and after: what changed, for going back)
        pacman = [c for c in calls if c.startswith("pacman ") and c != "pacman -Q"]
        self.assertEqual(pacman, ["pacman -Syu --noconfirm",
                                  "pacman -U --config /etc/pacman.conf --noconfirm -- /tmp/apple_cursor.pkg.tar.zst",
                                  "pacman -D --asdeps apple_cursor"])
        self.assertFalse((self.run_dir / "tessera-sysupdate/sudo.sock").exists())
        # (Settings → Health: the update's end, in the shell's record format)
        rec = [json.loads(l) for l in (Path(self.env["XDG_STATE_HOME"]) / "tessera/health.jsonl").read_text().splitlines()]
        self.assertEqual([(r["ev"], r["what"], r["ok"]) for r in rec], [("update", "system", True)])
        # setup installed the helper: the next update runs the installed copy
        self.assertEqual(self.sysupdate("helper-status").returncode, 0)
        self.assertTrue(os.access(self.sysroot / "usr/lib/tessera/tessera-root", os.X_OK))
        self.log.unlink()
        p = self.sysupdate("run", "--system")
        self.assertEqual(self.status()["state"], "done")
        pk = [c for c in self.log.read_text().splitlines() if c.startswith("pkexec ")]
        self.assertEqual(pk, [f"pkexec {self.sysroot}/usr/lib/tessera/tessera-root update --system"])

    def test_the_shim_refuses_outside_an_update(self):
        env = {k: v for k, v in self.env.items() if not k.startswith("TESSERA_SUDO")}
        p = subprocess.run([str(SHIM), "pacman", "-U", "x"], env=env, capture_output=True, text=True)
        self.assertEqual(p.returncode, 1)
        self.assertIn("only works during a Tessera update", p.stderr)
        self.assertEqual(subprocess.run([str(SHIM), "-v"], env=env).returncode, 0)


class WifiHelperStart(unittest.TestCase):
    """Quick Share's Wi-Fi helper: the installed root helper's copy without a
    password prompt (and without the island saying one is coming), else
    this folder's under pkexec, as before."""

    def start(self, root_helper):
        sys.path.insert(0, str(SCRIPTS / "quickshare"))
        from nearby import wifi
        with tempfile.TemporaryDirectory() as t:
            log = Path(t) / "calls"
            pk = Path(t) / "pkexec"
            pk.write_text("#!/bin/sh\necho \"$@\" >> " + str(log) + "\necho '{\"ok\": true, \"ready\": true}'\ncat >/dev/null\n")
            pk.chmod(0o755)
            old = os.environ["PATH"]
            os.environ["PATH"] = f"{t}:{old}"
            asked = []
            try:
                h = wifi.WifiHelper(on_auth=lambda: asked.append(1), root_helper=root_helper)

                async def go():
                    await h._start()
                    await h.close()
                import asyncio
                asyncio.run(go())
            finally:
                os.environ["PATH"] = old
            return log.read_text().strip(), asked

    def test_installed_helper_still_asks_at_the_start(self):
        # (it makes and joins Wi-Fi networks: not one of the silent jobs)
        with tempfile.TemporaryDirectory() as t:
            fake = Path(t) / "tessera-root"
            fake.write_text("#!/bin/sh\n")
            fake.chmod(0o755)
            cmd, asked = self.start(str(fake))
        self.assertEqual(cmd, f"{fake} wifi-helper")
        self.assertEqual(asked, [1])

    def test_before_setup_its_the_password_as_before(self):
        cmd, asked = self.start("/nonexistent/tessera-root")
        self.assertTrue(cmd.endswith("-I " + str(SCRIPTS / "quickshare/qs-wifi-helper.py")), cmd)
        self.assertEqual(asked, [1])


if __name__ == "__main__":
    unittest.main()


class QuickShareTrust(unittest.TestCase):
    """tessera-root.py quickshare-trust: a polkit rule letting Quick Share's
    Wi-Fi helper start without the password, for the one person who asked."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_trust")
        self.r.write_root = lambda dest, data, mode: (os.makedirs(os.path.dirname(dest), exist_ok=True), Path(dest).write_bytes(data))
        self.user = __import__("pwd").getpwuid(os.getuid()).pw_name

    def tearDown(self):
        self.dir.cleanup()

    def test_on_and_off(self):
        changed = self.r.quickshare_trust(True, os.getuid(), prefix=self.dir.name)
        rule = Path(self.dir.name, "etc/polkit-1/rules.d/49-tessera-quickshare.rules")
        mark = Path(self.dir.name, "etc/tessera/quickshare-trusted")
        self.assertEqual(sorted(changed), sorted([str(rule), str(mark)]))
        self.assertIn(f'subject.user === "{self.user}"', rule.read_text())
        self.assertEqual(mark.read_text().strip(), self.user)
        self.r.quickshare_trust(False, os.getuid(), prefix=self.dir.name)
        self.assertFalse(rule.exists() or mark.exists())

    def test_not_for_root_or_odd_names(self):
        with self.assertRaises(self.r.Refused):
            self.r.quickshare_trust(True, 0, prefix=self.dir.name)
        with self.assertRaises(self.r.Refused):
            self.r.quickshare_trust_rule('x"; return polkit.Result.YES; //')

    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_the_rule_allows_only_the_wifi_helper_for_that_user(self):
        harness = r"""
var rules = [];
var polkit = { Result: { YES: "yes", NOT_HANDLED: "nh" }, addRule: function (f) { rules.push(f); } };
%s
function ask(id, prog, cmd, user, active, local) {
    var action = { id: id, lookup: function (k) { return k === "program" ? prog : cmd; } };
    var subject = { user: user, active: active, local: local };
    return rules[0](action, subject);
}
var H = "/usr/lib/tessera/tessera-root";
console.log(JSON.stringify([
    ask("org.tessera.root.wifi-helper", H, H + " wifi-helper", "alice", true, true),
    ask("org.tessera.root.wifi-helper", H, H + " wifi-helper", "bob", true, true),
    ask("org.tessera.root.wifi-helper", H, H + " wifi-helper", "alice", false, true),
    ask("org.tessera.root.wifi-helper", H, H + " wifi-helper", "alice", true, false),
    ask("org.tessera.root.update", H, H + " update", "alice", true, true),
    ask("org.tessera.root.wifi-helper", "/bin/sh", H + " wifi-helper", "alice", true, true),
    ask("org.tessera.root.wifi-helper", H, H + " wifi-helper extra", "alice", true, true)
]));
""" % self.r.quickshare_trust_rule("alice")
        out = subprocess.run(["node", "-e", harness], capture_output=True, text=True, timeout=30)
        self.assertEqual(json.loads(out.stdout), ["yes", "nh", "nh", "nh", "nh", "nh", "nh"], out.stderr)


class BootSplash(unittest.TestCase):
    """tessera-root.py bootsplash: the boot animation, in a folder standing in
    for the system, with stand-ins for plymouth-set-default-theme and
    mkinitcpio. Nothing real is asked or changed."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        self.r = load(SCRIPTS / "tessera-root.py", "tessera_root_splash")
        self.r.write_root = lambda dest, data, mode: (os.makedirs(os.path.dirname(dest), exist_ok=True), Path(dest).write_bytes(data))
        put = self.put
        put("usr/share/plymouth/themes/cachyos-bootanimation/cachyos-bootanimation.plymouth", "[Plymouth Theme]\n")
        put("usr/share/plymouth/themes/spinner/spinner.plymouth", "[Plymouth Theme]\n")
        put("usr/share/plymouth/themes/text/text.plymouth", "[Plymouth Theme]\n")
        put("usr/share/plymouth/plymouthd.defaults", "[Daemon]\nTheme=bgrt\nShowDelay=0\n")
        put("etc/plymouth/plymouthd.conf", "[Daemon]\nTheme=cachyos-bootanimation\n")
        put("etc/mkinitcpio.conf", "MODULES=()\nHOOKS=(base systemd autodetect microcode kms modconf block keyboard sd-vconsole plymouth filesystems)\n")
        put("etc/mkinitcpio.d/linux.preset", 'PRESETS=(\'default\')\ndefault_image="/boot/initramfs-linux.img"\n#fallback_image="/boot/initramfs-linux-fallback.img"\n')
        put("boot/initramfs-linux.img", "built with cachyos-bootanimation")
        put("boot/initramfs-linux-lts.img", "built with cachyos-bootanimation (lts)")
        # setup's copy of the themes (root's, in /usr/lib/tessera/plymouth)
        self.r.install_themes(str(ROOT / "shell"), os.getuid(), str(self.root))
        self.calls = []
        self.fail = False

    def tearDown(self):
        self.dir.cleanup()

    def put(self, rel, text):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def theme(self):
        return self.r.current_theme(str(self.root))

    def run_(self, cmd, **kw):
        self.calls.append(cmd)
        if cmd[0] == "plymouth-set-default-theme":
            self.put("etc/plymouth/plymouthd.conf", f"[Daemon]\nTheme={cmd[1]}\n")
            return subprocess.CompletedProcess(cmd, 0, "", "")
        if cmd == ["mkinitcpio", "-P"]:
            for img in ("boot/initramfs-linux.img", "boot/initramfs-linux-lts.img"):
                self.put(img, "half a boot image" if self.fail else "built with " + self.theme())
            if self.fail:
                return subprocess.CompletedProcess(cmd, 1, "==> Building image\n==> ERROR: module not found: 'nvidia'\n", "")
            return subprocess.CompletedProcess(cmd, 0, "==> Image generation successful\n", "")
        raise AssertionError(cmd)

    def splash(self, choice, tools=("plymouth-set-default-theme", "mkinitcpio")):
        return self.r.bootsplash(choice, prefix=str(self.root), run=self.run_,
                                 which=lambda n: "/usr/bin/" + n if n in tools else None)

    def record(self):
        p = self.root / "etc/tessera/bootsplash.json"
        return json.loads(p.read_text()) if p.exists() else None

    def test_a_design_is_installed_set_and_built(self):
        self.splash("breathe")
        theme = self.root / "usr/share/plymouth/themes/tessera-breathe"
        src = ROOT / "shell/assets/plymouth/tessera-breathe"
        self.assertEqual(sorted(p.name for p in theme.iterdir()), sorted(p.name for p in src.iterdir()))
        self.assertEqual((theme / "tessera-breathe.script").read_bytes(), (src / "tessera-breathe.script").read_bytes())
        self.assertEqual(self.theme(), "tessera-breathe")
        self.assertEqual(self.calls, [["plymouth-set-default-theme", "tessera-breathe"], ["mkinitcpio", "-P"]])
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with tessera-breathe")
        self.assertEqual(self.record(), {"original": "cachyos-bootanimation", "applied": "tessera-breathe"})
        self.assertFalse((self.root / "var/lib/tessera/initramfs-backup").exists())

    def test_system_puts_back_the_original(self):
        self.splash("breathe")
        self.splash("orbit")  # (another design: the original is still the system's)
        self.assertFalse((self.root / "usr/share/plymouth/themes/tessera-breathe").exists())
        self.assertEqual(self.record(), {"original": "cachyos-bootanimation", "applied": "tessera-orbit"})
        self.splash("system")
        self.assertEqual(self.theme(), "cachyos-bootanimation")
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with cachyos-bootanimation")
        self.assertIsNone(self.record())
        self.assertFalse((self.root / "usr/share/plymouth/themes/tessera-orbit").exists())

    def test_none_is_plymouths_text_theme(self):
        self.splash("none")
        self.assertEqual(self.theme(), "text")
        self.assertEqual(self.record(), {"original": "cachyos-bootanimation", "applied": "text"})
        self.splash("system")
        self.assertEqual(self.theme(), "cachyos-bootanimation")

    def test_already_set_rebuilds_nothing(self):
        self.splash("frost")
        self.calls.clear()
        self.assertEqual(self.splash("frost"), ["already tessera-frost"])
        self.assertEqual(self.splash("system") and self.splash("system"), ["already cachyos-bootanimation"])

    def test_a_theme_set_elsewhere_becomes_the_systems(self):
        self.splash("bloom")
        self.put("etc/plymouth/plymouthd.conf", "[Daemon]\nTheme=spinner\n")  # (plymouth-set-default-theme by hand)
        self.splash("orbit")
        self.assertEqual(self.record()["original"], "spinner")
        self.splash("system")
        self.assertEqual(self.theme(), "spinner")

    def test_a_failed_rebuild_changes_nothing(self):
        conf = (self.root / "etc/plymouth/plymouthd.conf").read_bytes()
        self.fail = True
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("nothing changed", str(e.exception))
        self.assertIn("ERROR: module not found: 'nvidia'", str(e.exception))
        self.assertEqual((self.root / "etc/plymouth/plymouthd.conf").read_bytes(), conf)
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with cachyos-bootanimation")
        self.assertEqual((self.root / "boot/initramfs-linux-lts.img").read_text(), "built with cachyos-bootanimation (lts)")
        self.assertFalse((self.root / "usr/share/plymouth/themes/tessera-orbit").exists())
        self.assertIsNone(self.record())
        self.assertFalse((self.root / "var/lib/tessera/initramfs-backup").exists())

    # (24 Dec: nothing kept a package change and the rebuild apart)
    def lock(self):
        p = self.root / "var/lib/pacman/db.lck"
        p.parent.mkdir(parents=True, exist_ok=True)
        return p

    def test_pacmans_lock_is_held_while_it_rebuilds(self):
        lock, seen = self.lock(), []
        real = self.run_

        def run(cmd, **kw):
            seen.append(lock.read_text().startswith(self.r.LOCK_MARK))
            return real(cmd, **kw)
        self.run_ = run
        self.splash("orbit")
        self.assertEqual(seen, [True, True])
        self.assertFalse(lock.exists())
        self.fail = True
        with self.assertRaises(self.r.Refused):
            self.splash("bloom")
        self.assertFalse(lock.exists())

    def test_refused_while_a_package_change_runs(self):
        self.lock().write_text("")  # (pacman's own is empty)
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("nothing changed", str(e.exception))
        self.assertEqual(self.calls, [])
        self.assertTrue(self.lock().exists(), "pacman's lock was removed")
        # its own, from a run that was killed or before a restart, is no one's
        self.lock().write_text(self.r.LOCK_MARK + f"{os.getpid()} another-boot\n")
        self.splash("orbit")
        self.assertFalse(self.lock().exists())

    def test_an_older_image_never_goes_over_a_newer_kernels(self):
        self.put("boot/vmlinuz-linux", "kernel 1")
        self.fail = True
        real = self.run_

        def run(cmd, **kw):
            if cmd[0] == "mkinitcpio":
                self.put("boot/vmlinuz-linux", "kernel 2, newer")
            return real(cmd, **kw)
        self.run_ = run
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("DON'T RESTART", str(e.exception))
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "half a boot image")
        self.assertEqual(len(list((self.root / "var/lib/tessera/initramfs-backup").iterdir())), 2)

    def test_the_same_kernel_under_a_new_inode_is_the_same(self):
        # (24 Dec: FAT makes inode numbers up at each lookup, so an unchanged
        # kernel looked like another one and the broken images stayed)
        self.put("boot/vmlinuz-linux", "kernel 1")
        self.fail = True
        real = self.run_

        def run(cmd, **kw):
            if cmd[0] == "mkinitcpio":
                self.put("boot/vmlinuz.new", "kernel 1")
                os.utime(self.root / "boot/vmlinuz.new", (1, 1))
                os.replace(self.root / "boot/vmlinuz.new", self.root / "boot/vmlinuz-linux")
            return real(cmd, **kw)
        self.run_ = run
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("nothing changed", str(e.exception))
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with cachyos-bootanimation")

    def test_another_kernel_of_the_same_size_and_time_is_another(self):
        self.put("boot/vmlinuz-linux", "kernel 1")
        os.utime(self.root / "boot/vmlinuz-linux", (1, 1))
        before = self.r.kernels(str(self.root))
        with open(self.root / "boot/vmlinuz-linux", "r+") as f:
            f.write("kernel 2")
        os.utime(self.root / "boot/vmlinuz-linux", (1, 1))
        self.assertNotEqual(self.r.kernels(str(self.root)), before)

    def test_an_empty_image_isnt_a_rebuilt_one(self):
        real = self.run_

        def run(cmd, **kw):
            r = real(cmd, **kw)
            if cmd[0] == "mkinitcpio":
                self.put("boot/initramfs-linux.img", "")
            return r
        self.run_ = run
        with self.assertRaises(self.r.Refused):
            self.splash("orbit")
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with cachyos-bootanimation")

    def test_copies_left_by_a_killed_run_stay_until_a_rebuild_works(self):
        self.put("var/lib/tessera/initramfs-backup/0-initramfs-linux.img", "the good one")
        earlier = self.root / "var/lib/tessera/initramfs-backup.earlier/0-initramfs-linux.img"
        self.fail = True
        for _ in range(2):
            with self.assertRaises(self.r.Refused):
                self.splash("orbit")
            self.assertEqual(earlier.read_text(), "the good one")
        self.fail = False
        self.splash("orbit")
        self.assertFalse(earlier.parent.exists())

    def test_write_root_writes_it_all(self):
        # (os.write may take only part)
        r = load(SCRIPTS / "tessera-root.py", "tessera_root_short")
        real = os.write
        with unittest.mock.patch.object(r.os, "write", lambda fd, d: real(fd, bytes(d[:3]))):
            r.write_root(str(self.root / "x/file"), b"0123456789", 0o644)
        self.assertEqual((self.root / "x/file").read_bytes(), b"0123456789")

    def test_a_full_boot_still_gets_its_images_back(self):
        # (audit #13: copy_file's temporary copy beside the image hit ENOSPC,
        # and the rest of the undo never ran)
        self.fail = True
        real = self.r.copy_file

        def no_room(src, dest):
            if "/boot/" in dest:
                raise OSError(28, "No space left on device")
            return real(src, dest)
        self.r.copy_file = no_room
        with self.assertRaises(self.r.Refused):
            self.splash("orbit")
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with cachyos-bootanimation")
        self.assertEqual((self.root / "boot/initramfs-linux-lts.img").read_text(), "built with cachyos-bootanimation (lts)")
        self.assertFalse((self.root / "usr/share/plymouth/themes/tessera-orbit").exists())

    def test_an_image_that_cant_come_back_is_said_and_its_copy_kept(self):
        self.fail = True
        self.r.restore_file = lambda src, dest: (_ for _ in ()).throw(OSError(28, "No space left on device"))
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("DON'T RESTART", str(e.exception))
        self.assertIn("initramfs-linux-lts.img", str(e.exception))
        self.assertEqual(len(list((self.root / "var/lib/tessera/initramfs-backup").iterdir())), 2)
        # (the rest of the undo still ran)
        self.assertFalse((self.root / "usr/share/plymouth/themes/tessera-orbit").exists())

    def test_a_failed_rebuild_keeps_the_design_before(self):
        self.splash("breathe")
        self.fail = True
        with self.assertRaises(self.r.Refused):
            self.splash("bloom")
        self.assertEqual(self.theme(), "tessera-breathe")
        self.assertEqual((self.root / "boot/initramfs-linux.img").read_text(), "built with tessera-breathe")
        self.assertTrue((self.root / "usr/share/plymouth/themes/tessera-breathe/tessera-breathe.plymouth").exists())
        self.assertEqual(self.record()["applied"], "tessera-breathe")

    def test_only_its_names(self):
        for bad in ("", "tessera-breathe", "../breathe", "BREATHE", "breathe;reboot", "spinner", "text"):
            with self.assertRaises(self.r.Refused, msg=bad):
                self.splash(bad)
        self.assertEqual(self.calls, [])

    def test_without_plymouth_or_mkinitcpio_it_says_why(self):
        for tools, said in ((("mkinitcpio",), "Install the plymouth package"),
                            (("plymouth-set-default-theme", "dracut"), "dracut"),
                            (("plymouth-set-default-theme", "booster"), "booster")):
            with self.assertRaises(self.r.Refused) as e:
                self.splash("orbit", tools)
            self.assertIn(said, str(e.exception))
        self.put("etc/mkinitcpio.conf", "HOOKS=(base udev autodetect block filesystems)\n")
        with self.assertRaises(self.r.Refused) as e:
            self.splash("orbit")
        self.assertIn("Add plymouth to HOOKS", str(e.exception))
        self.put("etc/mkinitcpio.conf.d/plymouth.conf", "HOOKS+=(plymouth)\n")  # (a drop-in adding it counts)
        self.splash("orbit")
        self.assertEqual(self.calls[-1], ["mkinitcpio", "-P"])

    def test_themes_come_only_from_setups_copy(self):
        shutil.rmtree(self.root / "usr/lib/tessera/plymouth/tessera-frost")
        # (a theme folder of that name elsewhere is never used)
        self.put("usr/share/plymouth/themes/tessera-frost/tessera-frost.plymouth", "[Plymouth Theme]\n")
        with self.assertRaises(self.r.Refused) as e:
            self.splash("frost")
        self.assertIn("Update Tessera", str(e.exception))
        lib = self.root / "usr/lib/tessera/plymouth/tessera-orbit"
        (lib / "run.sh").write_text("#!/bin/sh\n")
        with self.assertRaises(self.r.Refused):
            self.splash("orbit")
        self.assertEqual(self.calls, [])

    def test_setup_copies_only_theme_files(self):
        with tempfile.TemporaryDirectory() as t:
            src = Path(t) / "shell"
            shutil.copytree(ROOT / "shell/assets/plymouth/tessera-orbit", src / "assets/plymouth/tessera-orbit")
            out = Path(t) / "root"
            self.assertEqual(self.r.install_themes(str(src), os.getuid(), str(out)), [str(out / "usr/lib/tessera/plymouth/tessera-orbit")])
            self.assertEqual(self.r.install_themes(str(src), os.getuid(), str(out)), [])  # nothing changed
            (src / "assets/plymouth/tessera-orbit/notes.txt").write_text("x")
            with self.assertRaises(self.r.Refused):
                self.r.install_themes(str(src), os.getuid(), str(out))

    def test_every_design_is_shipped(self):
        made = sorted(p.name[len("tessera-"):] for p in (ROOT / "shell/assets/plymouth").glob("tessera-*"))
        self.assertEqual(made, sorted(self.r.BOOTSPLASH_IDS))
        for id in made:
            folder = ROOT / "shell/assets/plymouth" / ("tessera-" + id)
            text = (folder / f"tessera-{id}.plymouth").read_text()
            self.assertIn(f"ScriptFile=/usr/share/plymouth/themes/tessera-{id}/tessera-{id}.script", text)
            self.assertIn("ModuleName=script", text)
            self.assertTrue(all(self.r.THEME_FILE.match(p.name) for p in folder.iterdir()))
            # every image the script names is there, in both sizes
            script = (folder / f"tessera-{id}.script").read_text()
            for name in set(__import__("re").findall(r'scaled\("([a-z0-9]+)"\)', script)) | set(__import__("re").findall(r'names\[\d+\] = "([a-z0-9]+)"', script)):
                for size in ("@1x", "@2x"):
                    self.assertTrue((folder / f"{name}{size}.png").exists(), f"{id}: {name}{size}.png")
            self.assertEqual(script.count("{"), script.count("}"), id)
            self.assertEqual(script.count("("), script.count(")"), id)


class UndoFromYourCache(unittest.TestCase):
    """update --downgrade: a file from your own folders only for a foreign
    (AUR) package (audit #74)"""

    def test_only_foreign_packages_from_your_folders(self):
        home = pwd.getpwuid(os.getuid()).pw_dir
        run = lambda cmd, **k: subprocess.CompletedProcess(cmd, 0, "mytool\n", "")
        R.user_cache_packages_foreign([home + "/.cache/yay/mytool/mytool-1-1-x86_64.pkg.tar.zst",
                                       "/var/cache/pacman/pkg/mesa-1-1-x86_64.pkg.tar.zst"], os.getuid(), run=run)
        with self.assertRaises(R.Refused):
            R.user_cache_packages_foreign([home + "/.cache/yay/x/mesa-1-1-x86_64.pkg.tar.zst"], os.getuid(), run=run)


class NoPartialUpgrades(unittest.TestCase):
    """An update that installs Tessera's packages without a system update:
    one that's already installed (too old for the new version) is never
    upgraded on its own (Arch has no partial upgrades): pacman -Syu first,
    in the same run. Brand-new packages install from the current database."""

    def run_script(self, installed, to_install, system="0", held="", hold=None, conflict=None):
        """HOLD: the hold file's text (None: none). CONFLICT: pacman -Syu
        breaks a dependency "held" (while that file holds anything) or "always" """
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        log = d / "calls"
        hold_file = d / "tessera-hold.conf"
        if hold is not None:
            hold_file.write_text(hold)
        run_dir = d / "run"
        run_dir.mkdir()
        fake = d / "pacman"
        fake.write_text("#!/bin/sh\necho \"$*\" >> %s\nif [ \"$1\" = -Q ]; then shift; [ \"$1\" = -- ] && shift\n"
                        "  for p in \"$@\"; do case \" %s \" in *\" $p \"*) ;; *) exit 1 ;; esac; done; fi\n"
                        "if [ \"$1\" = -Syu ] && { [ %s = always ] || { [ %s = held ] && grep -q '^IgnorePkg' %s 2>/dev/null; }; }; then\n"
                        "  echo 'error: failed to prepare transaction (could not satisfy dependencies)'\n"
                        "  echo ':: installing libdisplay-info (0.3.0-1) breaks dependency libdisplay-info.so=2-64 required by aquamarine'\n"
                        "  exit 1\nfi\nexit 0\n"
                        % (log, " ".join(installed), conflict or "no", conflict or "no", hold_file))
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{d}:{os.environ['PATH']}")
        p = subprocess.run(["sh", "-c", R.UPDATE_SCRIPT, "sh", "", held, ",".join(to_install), "", system, str(hold_file), str(run_dir)],
                           env=env, capture_output=True, text=True, timeout=20)
        calls = [l for l in log.read_text().splitlines() if not l.startswith("-Q")] if log.exists() else []
        self.out, self.dropped = p.stdout, (run_dir / "dropped").exists()
        self.hold_after = hold_file.read_text() if hold_file.exists() else None
        return p.returncode, calls

    def test_a_hold_that_breaks_a_dependency_is_lifted_for_that_update(self):
        # (audit #17: a library the held Hyprland needs changed soname)
        hold = R.hold_text(["aquamarine", "hyprland"])
        rc, calls = self.run_script(["hyprland"], [], system="1", hold=hold, conflict="held")
        self.assertEqual(rc, 0)
        self.assertEqual(calls, ["-Syu --noconfirm", "-Syu --noconfirm"])
        self.assertTrue(self.dropped)
        self.assertIn("past the versions this Tessera was tested with", self.out)
        self.assertEqual(self.hold_after, hold)  # (the hold is back after it)

    def test_without_a_conflict_or_a_hold_nothing_is_lifted(self):
        hold = R.hold_text(["hyprland"])
        rc, calls = self.run_script(["hyprland"], [], system="1", hold=hold)
        self.assertEqual((rc, calls, self.dropped), (0, ["-Syu --noconfirm"], False))
        # (no hold: a conflict isn't Tessera's to lift; the update fails as before)
        rc, calls = self.run_script(["hyprland"], [], system="1", hold=None, conflict="always")
        self.assertEqual((rc, calls, self.dropped), (21, ["-Syu --noconfirm"], False))
        # (lifting doesn't help: it still fails, and the hold is back)
        rc, calls = self.run_script(["hyprland"], [], system="1", hold=hold, conflict="always")
        self.assertEqual((rc, len(calls), self.dropped, self.hold_after), (21, 2, True, hold))

    def test_new_packages_install_without_a_system_update(self):
        rc, calls = self.run_script(["hyprland"], ["cliphist"])
        self.assertEqual(rc, 0)
        self.assertEqual(calls, ["-S --needed --noconfirm -- cliphist"])

    def test_an_upgrade_brings_the_whole_system_first(self):
        rc, calls = self.run_script(["hyprland", "quickshell"], ["cliphist", "quickshell"])
        self.assertEqual(rc, 0)
        self.assertEqual(calls, ["-Syu --noconfirm", "-S --needed --noconfirm -- cliphist quickshell"])

    def test_held_packages_stay_held_then(self):
        rc, calls = self.run_script(["quickshell"], ["quickshell"], held="hyprland")
        self.assertEqual(calls[0], "-Syu --noconfirm --ignore hyprland")

    def test_a_system_update_asked_for_runs_once(self):
        rc, calls = self.run_script(["quickshell"], ["quickshell"], system="1")
        self.assertEqual([c for c in calls if c.startswith("-Syu")], ["-Syu --noconfirm"])
