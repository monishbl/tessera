#!/usr/bin/env python3
"""keep-shell.sh, run every 5 s for the whole session: with the shell up it
starts no program at all; a shell gone, or a pid that is something else now,
is noticed as before."""
import os
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent / "shell/assets/scripts"


class KeepShell(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.dir = self.tmp / "hypr/testsig"
        self.dir.mkdir(parents=True)
        here = self.tmp / "scripts"
        here.mkdir()
        shutil.copy(SCRIPTS / "keep-shell.sh", here)
        self.log = self.tmp / "log"
        self.log.write_text("")
        for n in ("launch-shell.sh", "shell-restarted.sh"):
            (here / n).write_text(f'#!/bin/bash\necho "{n}" >>"{self.log}"\n')
            (here / n).chmod(0o755)
        # every program it may start, noted; pgrep finds only what we say
        bin_ = self.tmp / "bin"
        bin_.mkdir()
        for n in ("pgrep", "flock", "dirname", "tr", "grep", "sleep"):
            real = shutil.which(n)
            body = f'[[ "$*" == "-x tessera-ui" ]] && cat "{self.tmp}/pids" 2>/dev/null; exit 0' if n == "pgrep" else ":" if n == "sleep" else f'exec {real} "$@"'
            (bin_ / n).write_text(f'#!/bin/bash\necho "{n}" >>"{self.log}"\n{body}\n')
            (bin_ / n).chmod(0o755)
        self.env = {"PATH": f"{bin_}:/usr/bin:/bin", "XDG_RUNTIME_DIR": str(self.tmp), "HYPRLAND_INSTANCE_SIGNATURE": "testsig", "HOME": str(self.tmp)}
        self.script = here / "keep-shell.sh"

    def shell(self, *args, sig="testsig"):
        exe = self.tmp / "tessera-ui"
        if not exe.exists():
            shutil.copy(shutil.which("bash"), exe)
        p = subprocess.Popen([str(exe), "-c", "read -r x", *args], env={"HYPRLAND_INSTANCE_SIGNATURE": sig}, stdin=subprocess.PIPE)
        self.addCleanup(lambda: (p.stdin.close(), p.wait()))
        time.sleep(0.2)
        return p

    def check(self):
        self.log.write_text("")
        subprocess.run(["bash", str(self.script), "-c", "tessera"], env=self.env, timeout=20, check=True)
        time.sleep(0.2)
        return self.log.read_text().split()

    def test_a_shell_that_is_up_costs_no_program(self):
        p = self.shell("x", "--standalone")
        (self.tmp / "pids").write_text(f"{p.pid}\n")
        self.assertIn("pgrep", self.check())
        self.assertEqual((self.dir / "tessera-shell.pid").read_text().strip(), str(p.pid))
        self.assertEqual(self.check(), [])

    def test_gone_it_is_started_at_the_second_look(self):
        p = self.shell("x", "--standalone")
        (self.dir / "tessera-shell.pid").write_text(f"{p.pid}\n")
        self.assertEqual(self.check(), [])
        p.kill()
        p.wait()
        self.assertNotIn("launch-shell.sh", self.check())
        self.assertIn("launch-shell.sh", self.check())

    def test_a_pid_that_is_another_program_or_session_is_not_it(self):
        for p in (self.shell("x"), self.shell("x", "--standalone", sig="other")):
            (self.dir / "tessera-shell.missing").unlink(missing_ok=True)
            (self.dir / "tessera-shell.pid").write_text(f"{p.pid}\n")
            self.assertIn("pgrep", self.check())
            self.assertTrue((self.dir / "tessera-shell.missing").exists())
        (self.dir / "tessera-shell.pid").write_text("not a pid\n")
        self.assertIn("pgrep", self.check())


if __name__ == "__main__":
    unittest.main()
