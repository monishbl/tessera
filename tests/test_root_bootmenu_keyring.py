"""The root helper's `bootmenu` and `snapshots list` verbs and its `pam-keyring` entry (install.sh,
run as you), with fakes: nothing runs as root, nothing in /etc is read."""
import contextlib
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "shell/assets/scripts/tessera-root.py"
GREETD_PAM = "#%PAM-1.0\n\nauth       include      system-local-login\naccount    include      system-local-login\n" \
             "session    include      system-local-login\n"


def load():
    spec = importlib.util.spec_from_file_location("tessera_root_bootmenu", SOURCE)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class Bootmenu(unittest.TestCase):
    def setUp(self):
        self.r = load()
        self.calls = []

    def run_fake(self, fail=()):
        def run(cmd, **kw):
            self.calls.append(cmd)
            return subprocess.CompletedProcess(cmd, 1 if cmd[1:2] and cmd[1] in fail else 0, "", "")
        return run

    def test_refused_without_grub_btrfs(self):
        with self.assertRaises(self.r.Refused):
            self.r.bootmenu(True, run=self.run_fake(), which=lambda n: None, exists=lambda p: True)
        with self.assertRaises(self.r.Refused):
            self.r.bootmenu(True, run=self.run_fake(), which=lambda n: "/usr/bin/" + n, exists=lambda p: False)
        self.assertEqual(self.calls, [])

    def test_on_enables_and_writes_the_submenu(self):
        did = self.r.bootmenu(True, run=self.run_fake(), which=lambda n: "/usr/bin/" + n, exists=lambda p: True)
        self.assertEqual(did, ["enabled grub-btrfsd"])
        self.assertEqual(self.calls, [["systemctl", "enable", "--now", "grub-btrfsd.service"], [self.r.GRUB_BTRFS_SCRIPT]])

    def test_on_fails_when_the_unit_does_not_start(self):
        with self.assertRaises(self.r.Refused):
            self.r.bootmenu(True, run=self.run_fake(fail={"enable"}), which=lambda n: "/usr/bin/" + n, exists=lambda p: True)
        self.assertNotIn([self.r.GRUB_BTRFS_SCRIPT], self.calls)

    def test_off_disables(self):
        did = self.r.bootmenu(False, run=self.run_fake(), which=lambda n: "/usr/bin/" + n, exists=lambda p: True)
        self.assertEqual(did, ["disabled grub-btrfsd"])
        self.assertEqual(self.calls, [["systemctl", "disable", "--now", "grub-btrfsd.service"]])


# snapper --jsonout -c root list, as a snapper with snap-pac answers (made up)
SNAPPER_JSON = """{
  "root": [
    {"subvolume": "/", "number": 0, "default": false, "active": false, "type": "single", "pre-number": null,
     "date": "", "user": "root", "used-space": null, "cleanup": "", "description": "current", "userdata": null},
    {"subvolume": "/", "number": 41, "default": false, "active": false, "type": "pre", "pre-number": null,
     "date": "2026-12-08 21:04:11", "user": "root", "cleanup": "number", "description": "pacman -Syu",
     "userdata": {"important": "yes"}},
    {"subvolume": "/", "number": 42, "default": false, "active": false, "type": "post", "pre-number": 41,
     "date": "2026-12-08 21:06:40", "user": "root", "cleanup": "number", "description": "linux mesa firefox",
     "userdata": {"important": "yes"}},
    {"subvolume": "/", "number": 43, "default": true, "active": true, "type": "single", "pre-number": null,
     "date": "2026-12-09 09:00:02", "user": "root", "cleanup": "", "description": "Before Tessera update", "userdata": null}
  ]
}"""

TIMESHIFT_TEXT = """Mounted '/dev/vda2' at '/run/timeshift/1/backup'
Device : /dev/vda2
Mode   : BTRFS
Status : OK
2 snapshots, 10.0 GB free

Num     Name                 Tags  Description
------------------------------------------------------------------------------
0    >  2026-12-07_10-30-01  O     {timeshift-autosnap} {created before upgrade}
1    >  2026-12-08_00-00-01  D
"""


class SnapshotsList(unittest.TestCase):
    """Read only: snapper's or timeshift's fixed list command, nothing else"""

    def setUp(self):
        self.r = load()
        self.calls = []

    def fake(self, answers):
        def run(cmd, **kw):
            self.calls.append(cmd)
            code, out, err = answers.pop(0)
            return subprocess.CompletedProcess(cmd, code, out, err)
        return run

    def test_snapper_entries_skip_the_live_system_and_pair_post_with_pre(self):
        got = self.r.snapper_snapshots(SNAPPER_JSON)
        self.assertEqual([s["number"] for s in got], [41, 42, 43])
        self.assertEqual(got[1]["type"], "post")
        self.assertEqual(got[1]["pre"], 41)
        self.assertIsNone(got[0]["pre"])
        self.assertEqual(got[0]["userdata"], {"important": "yes"})
        self.assertEqual(got[2]["userdata"], {})
        self.assertEqual(got[2]["description"], "Before Tessera update")

    def test_an_older_snappers_userdata_text(self):
        got = self.r.snapper_snapshots('{"root": [{"number": 5, "pre-number": 4, "date": "2026-01-01 10:00:00", '
                                        '"description": "x", "userdata": "important=yes, a=b"}]}')
        self.assertEqual(got[0]["type"], "post")
        self.assertEqual(got[0]["userdata"], {"important": "yes", "a": "b"})

    def test_timeshift_rows(self):
        got = self.r.timeshift_snapshots(TIMESHIFT_TEXT)
        self.assertEqual(len(got), 2)
        self.assertEqual(got[0]["date"], "2026-12-07 10:30:01")
        self.assertEqual(got[0]["tags"], "O")
        self.assertEqual(got[0]["description"], "{timeshift-autosnap} {created before upgrade}")
        self.assertEqual((got[1]["tags"], got[1]["description"]), ("D", ""))

    def test_snapper_first_then_the_list_without_the_newer_option(self):
        run = self.fake([(64, "", "Unknown option '--disable-used-space'"), (0, SNAPPER_JSON, "")])
        out = self.r.snapshots_list(run=run, exists=lambda p: True, which=lambda n: "/usr/bin/" + n)
        self.assertEqual(out["tool"], "snapper")
        self.assertEqual(len(out["snapshots"]), 3)
        self.assertEqual(self.calls, [self.r.SNAPPER_LIST, self.r.SNAPPER_LIST[:-1]])
        # (only list: never create, delete, rollback or undochange)
        for c in self.calls:
            self.assertEqual(c[:5], ["snapper", "--jsonout", "-c", "root", "list"])

    def test_timeshift_without_snapper_and_nothing_without_either(self):
        run = self.fake([(0, TIMESHIFT_TEXT, "")])
        out = self.r.snapshots_list(run=run, exists=lambda p: False, which=lambda n: "/usr/bin/timeshift" if n == "timeshift" else None)
        self.assertEqual(out["tool"], "timeshift")
        self.assertEqual(self.calls, [["timeshift", "--list", "--scripted"]])
        with self.assertRaises(self.r.Refused):
            self.r.snapshots_list(run=self.fake([]), exists=lambda p: False, which=lambda n: None)

    def test_a_failed_list_says_so(self):
        with self.assertRaises(self.r.Refused):
            self.r.snapshots_list(run=self.fake([(1, "", "boom")]), exists=lambda p: True, which=lambda n: "/usr/bin/" + n)

    def test_only_list_is_taken(self):
        import os as _os
        if _os.geteuid() == 0:
            self.skipTest("as root it would run")
        # (not root: refused before anything, as every verb)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(self.r.main(["snapshots", "rollback"]), self.r.REFUSED_EXIT)


class PamKeyringEntry(unittest.TestCase):
    def setUp(self):
        self.r = load()
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.d))
        (self.d / "system-local-login").write_text("auth required pam_unix.so\naccount required pam_unix.so\nsession required pam_unix.so\n")
        self.r.PAM_VENDOR = str(self.d / "vendor")

    def main(self, args, euid=1000):
        self.r.os.geteuid = lambda: euid
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = self.r.main(args)
        return code, out.getvalue(), err.getvalue()

    def test_prints_the_file_with_the_lines(self):
        f = self.d / "greetd"
        f.write_text(GREETD_PAM)
        code, out, _ = self.main(["pam-keyring", str(f)])
        self.assertEqual(code, 0)
        self.assertEqual(out, self.r.pam_with_keyring(GREETD_PAM))
        self.assertIn("pam_gnome_keyring.so", out)
        self.assertEqual(f.read_text(), GREETD_PAM)  # (printed, never written)

    def test_nothing_to_add_or_no_file(self):
        f = self.d / "greetd"
        f.write_text(self.r.pam_with_keyring(GREETD_PAM))
        self.assertEqual(self.main(["pam-keyring", str(f)])[:2], (1, ""))
        self.assertEqual(self.main(["pam-keyring", str(self.d / "missing")])[:2], (1, ""))

    def test_refused_when_the_password_path_would_break(self):
        f = self.d / "greetd"
        f.write_text(GREETD_PAM)
        self.r.password_path_problem = lambda *a, **k: "greetd: one of Tessera's lines would count as a failed password"
        code, out, err = self.main(["pam-keyring", str(f)])
        self.assertEqual((code, out), (1, ""))
        self.assertIn("failed password", err)

    def test_never_as_root(self):
        f = self.d / "greetd"
        f.write_text(GREETD_PAM)
        code, out, _ = self.main(["pam-keyring", str(f)], euid=0)
        self.assertNotEqual(code, 0)
        self.assertEqual(out, "")


if __name__ == "__main__":
    unittest.main()
