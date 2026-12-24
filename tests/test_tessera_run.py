"""tools/tessera-run: a command as a live activity. The command itself must
run as if typed on its own; tessera-ui here is a stand-in that writes down
what it's told."""
import os
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUN = ROOT / "tools/tessera-run"


class TesseraRun(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        ui = self.d / "data/tessera/bin/tessera-ui"
        ui.parent.mkdir(parents=True)
        ui.write_text(f'#!/bin/sh\nIFS="|"\necho "$*" >> {self.d}/told\n')
        ui.chmod(0o755)
        self.env = {"PATH": "/usr/bin:/bin", "HOME": str(self.d), "XDG_DATA_HOME": str(self.d / "data"), "XDG_RUNTIME_DIR": str(self.d)}

    def tearDown(self):
        self.tmp.cleanup()

    def run_it(self, *args, **kw):
        return subprocess.run([str(RUN), *args], env=self.env, capture_output=True, text=True, timeout=30, **kw)

    def told(self):
        f = self.d / "told"
        return f.read_text().splitlines() if f.exists() else []

    def test_its_the_commands_own_run(self):
        r = self.run_it("sh", "-c", 'read x; echo "out $x"; echo err >&2; exit 7', input="hi\n")
        self.assertEqual((r.returncode, r.stdout, r.stderr), (7, "out hi\n", "err\n"))
        a, b = self.told()
        self.assertTrue(a.startswith("ipc|call|activity|start|run."))
        self.assertIn("|end|", b)
        self.assertIn("failed|subtitle=Ended with code 7", b)

    def test_done(self):
        self.assertEqual(self.run_it("true").returncode, 0)
        self.assertIn("|done|subtitle=Done in 0:00", self.told()[1])

    def test_the_rest_of_the_line_isnt_shown(self):
        self.run_it("echo", "upload", "--password=hunter2", "hunter2")
        self.assertIn("title=echo upload|", self.told()[0])
        self.assertNotIn("hunter2", "\n".join(self.told()))
        self.run_it("echo", "Hunter2")
        self.assertNotIn("Hunter2", "\n".join(self.told()))

    def test_no_shell_running_is_only_the_command(self):
        (self.d / "data/tessera/bin/tessera-ui").write_text("#!/bin/sh\nexit 1\n")
        self.assertEqual(self.run_it("sh", "-c", "exit 3").returncode, 3)
        (self.d / "data/tessera/bin/tessera-ui").unlink()
        self.assertEqual(self.run_it("sh", "-c", "exit 4").returncode, 4)

    def test_a_command_that_isnt_there(self):
        self.assertEqual(self.run_it("no-such-command-here").returncode, 127)
        self.assertEqual(self.told(), [])

    def test_stop_from_the_island_reaches_the_command(self):
        p = subprocess.Popen([str(RUN), "sh", "-c", f'trap "echo stopped > {self.d}/stopped; exit 9" TERM; echo up > {self.d}/up; while :; do sleep 0.05; done'], env=self.env)
        for _ in range(200):
            if (self.d / "up").exists() and self.told():
                break
            time.sleep(0.05)
        p.send_signal(signal.SIGTERM)  # (activity.rs's owner:stop, to the owner)
        self.assertEqual(p.wait(20), 9)
        self.assertTrue((self.d / "stopped").exists())

    def test_the_command_finds_its_activity(self):
        r = self.run_it("sh", "-c", 'echo "$TESSERA_ACTIVITY"')
        self.assertRegex(r.stdout, r"^run\.\d+$")

    def test_installed_and_removed(self):
        self.assertIn('install -m 755 "$ROOT/tools/tessera-run" "$BIN/tessera-run"', (ROOT / "install.sh").read_text())
        self.assertIn('"$HOME/.local/bin/tessera-run"', (ROOT / "uninstall.sh").read_text())
        # (activity.rs puts it on installs from before it, and knows its own by this line)
        self.assertIn("tessera-run: a command as a live activity", RUN.read_text())


if __name__ == "__main__":
    unittest.main()
