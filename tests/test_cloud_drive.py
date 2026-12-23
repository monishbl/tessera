"""cloud-drive.py: Google Drive and OneDrive folders with rclone, against
stand-ins for rclone, systemd-run and mountpoint (nothing real is signed in
to or mounted; HOME is a temporary folder)."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/cloud-drive.py"

FAKE_RCLONE = r'''#!/usr/bin/env python3
import json, os, sys
st = os.path.join(os.environ["FAKE_DIR"], "remotes.json")
remotes = json.load(open(st)) if os.path.exists(st) else []
open(os.path.join(os.environ["FAKE_DIR"], "calls"), "a").write(" ".join(sys.argv[1:]) + "\n")
a = sys.argv[1:]
if a[0] == "listremotes":
    print("\n".join(r + ":" for r in remotes))
elif a[:2] == ["config", "create"]:
    if os.environ.get("FAKE_SIGNIN") == "fail":
        sys.exit(1)
    remotes.append(a[2]); json.dump(remotes, open(st, "w"))
elif a[:2] == ["config", "paths"]:
    print("Config file: x\nCache dir:          " + os.path.join(os.environ["FAKE_DIR"], "cache") + "\nTemp dir: /tmp")
elif a[:2] == ["config", "delete"]:
    remotes = [r for r in remotes if r != a[2]]; json.dump(remotes, open(st, "w"))
'''
# (systemd-run "mounts" it: a line in the stand-in mount table, its spaces
# written as the kernel writes them)
FAKE_SYSTEMD_RUN = r'''#!/usr/bin/env python3
import os, sys
d = os.environ["FAKE_DIR"]
open(os.path.join(d, "units"), "a").write(" ".join(sys.argv[1:]) + "\n")
a = sys.argv[1:]
path = a[a.index("mount") + 2]
open(os.path.join(d, "mountinfo"), "a").write("36 35 0:41 / " + path.replace(" ", "\\040") + " rw - fuse.rclone x rw\n")
'''
FAKE_FUSERMOUNT = '#!/bin/sh\n: > "$FAKE_DIR/mountinfo"\n'


class Drive(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = Path(self.tmp.name)
        (t / "bin").mkdir()
        (t / "home").mkdir()
        for name, text in (("rclone", FAKE_RCLONE), ("systemd-run", FAKE_SYSTEMD_RUN),
                           ("systemctl", "#!/bin/sh\n"), ("fusermount3", FAKE_FUSERMOUNT)):
            (t / "bin" / name).write_text(text)
            (t / "bin" / name).chmod(0o755)
        self.env = dict(os.environ, HOME=str(t / "home"), FAKE_DIR=str(t), PATH=str(t / "bin") + ":" + os.environ["PATH"],
                        TESSERA_RCLONE=str(t / "bin" / "rclone"), TESSERA_MOUNTINFO=str(t / "mountinfo"))
        (t / "mountinfo").write_text("")
        self.t = t

    def tearDown(self):
        self.tmp.cleanup()

    def run_(self, *args, **env):
        r = subprocess.run([sys.executable, "-I", str(SCRIPT)] + list(args), capture_output=True, text=True,
                           env=dict(self.env, **env), timeout=30)
        return json.loads(r.stdout)

    def test_mount_doesnt_wait_for_the_next_try(self):
        # (24 Dec: a unit between two tries, up to 5 minutes apart, was left to it)
        path = str(self.t / "home/Google Drive").replace(" ", "\\040")
        (self.t / "line").write_text(f"36 35 0:41 / {path} rw - fuse.rclone x rw\n")
        (self.t / "bin/systemctl").write_text(
            '#!/bin/sh\necho "$*" >> "$FAKE_DIR/systemctl"\n'
            'case "$*" in *is-active*) echo activating ;; *restart*) cat "$FAKE_DIR/line" > "$FAKE_DIR/mountinfo" ;; esac\n')
        self.assertTrue(self.run_("mount", "gdrive")["ok"])
        self.assertIn("restart tessera-drive-gdrive", (self.t / "systemctl").read_text())
        self.assertFalse((self.t / "units").exists())  # (no second one)

    def test_connect_mounts_a_unit(self):
        r = self.run_("connect", "gdrive")
        self.assertTrue(r["ok"], r)
        calls = (self.t / "calls").read_text()
        self.assertIn("config create tessera-gdrive drive scope drive config_is_local true", calls)
        units = (self.t / "units").read_text()
        self.assertIn("--unit=tessera-drive-gdrive", units)
        self.assertIn("mount tessera-gdrive: " + str(self.t / "home" / "Google Drive"), units)
        self.assertIn("--vfs-cache-mode full", units)
        self.assertIn("RestartMaxDelaySec=300", units)  # (24 Dec: tried for hours, not 20 s)
        st = self.run_("status")
        self.assertTrue(st["drives"]["gdrive"]["connected"])
        self.assertTrue(st["drives"]["gdrive"]["mounted"])
        self.assertFalse(st["drives"]["onedrive"]["connected"])

    def test_failed_signin_leaves_nothing(self):
        r = self.run_("connect", "onedrive", FAKE_SIGNIN="fail")
        self.assertFalse(r["ok"])
        self.assertIn("Sign-in", r["error"])
        self.assertFalse(self.run_("status")["drives"]["onedrive"]["connected"])

    def test_folder_with_files_is_left_alone(self):
        d = self.t / "home" / "OneDrive"
        d.mkdir()
        (d / "mine.txt").write_text("keep")
        r = self.run_("connect", "onedrive")
        self.assertFalse(r["ok"])
        self.assertIn("already has files", r["error"])
        self.assertTrue((d / "mine.txt").exists())

    def test_disconnect(self):
        self.run_("connect", "gdrive")
        r = self.run_("disconnect", "gdrive")
        self.assertTrue(r["ok"], r)
        self.assertFalse(self.run_("status")["drives"]["gdrive"]["connected"])
        self.assertFalse((self.t / "home" / "Google Drive").exists())  # (the empty mount point)

    def test_disconnect_waits_for_uploads_then_clears_the_cache(self):
        # (audit #21: uploads still waiting were dropped with the remote, and the cache kept the files)
        self.run_("connect", "gdrive")
        meta = self.t / "cache/vfsMeta/tessera-gdrive/Photos"
        meta.mkdir(parents=True)
        (meta / "a.jpg").write_text(json.dumps({"Size": 3, "Dirty": True}))
        (meta / "b.jpg").write_text(json.dumps({"Size": 3, "Dirty": False}))
        files = self.t / "cache/vfs/tessera-gdrive/Photos"
        files.mkdir(parents=True)
        (files / "a.jpg").write_text("abc")
        r = self.run_("disconnect", "gdrive")
        self.assertFalse(r["ok"])
        self.assertIn("1 file you saved in it hasn't finished uploading", r["error"])
        self.assertTrue(self.run_("status")["drives"]["gdrive"]["connected"])
        (meta / "a.jpg").write_text(json.dumps({"Size": 3, "Dirty": False}))  # (uploaded)
        r = self.run_("disconnect", "gdrive")
        self.assertTrue(r["ok"], r)
        self.assertFalse((self.t / "cache/vfs/tessera-gdrive").exists())
        self.assertFalse((self.t / "cache/vfsMeta/tessera-gdrive").exists())
        self.assertIn("config disconnect tessera-gdrive:", (self.t / "calls").read_text())

    def test_mount_table_reads_escaped_spaces(self):
        (self.t / "home" / "Google Drive").mkdir()
        (self.t / "mountinfo").write_text("36 35 0:41 / " + str(self.t / "home") + "/Google\\040Drive rw - fuse.rclone x rw\n")
        self.assertTrue(self.run_("status")["drives"]["gdrive"]["mounted"])
        self.assertTrue(self.run_("mount", "gdrive")["ok"])
        self.assertFalse((self.t / "units").exists())  # (already there: nothing started)


if __name__ == "__main__":
    unittest.main()
