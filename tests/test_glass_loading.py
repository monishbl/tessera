"""hypr/tessera/glass.lua's crash mark: a plugin that crashed Hyprland is
skipped at the next start; a logout, a restart or a power loss while it was
loading isn't taken for one (24 Dec). Plain Lua with a stub `hl`, a fake
/proc and crash reports; no compositor."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
local events = {}
hl = {
    on = function(name, fn) events[name] = fn end,
    exec_cmd = function(c) print(c:find("^hyprctl plugin load") and "load" or c:find("notify%-send") and "says so" or c) end,
}
dofile(arg[1])
for i = 2, #arg do events[arg[i]]() end
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class GlassLoading(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = self.d = Path(self.tmp.name)
        for p in ("data/tessera", "proc/self", "proc/sys/kernel/random", "reports"):
            (d / p).mkdir(parents=True)
        (d / "data/tessera/tessera-glass.so").write_text("x" * 100)
        self.mark = d / "data/tessera/tessera-glass.loading"
        self.stub = d / "t.lua"
        self.stub.write_text(STUB)

    def tearDown(self):
        self.tmp.cleanup()

    def session(self, pid, boot, *events):
        (self.d / "proc/self/stat").write_text(f"{pid} (Hyprland) S 1\n")
        (self.d / "proc/sys/kernel/random/boot_id").write_text(boot + "\n")
        env = {"PATH": os.environ["PATH"], "HOME": str(self.d), "XDG_DATA_HOME": str(self.d / "data"),
               "TESSERA_PROC": str(self.d / "proc"), "TESSERA_CRASH_REPORTS": str(self.d / "reports")}
        r = subprocess.run(["lua", str(self.stub), str(ROOT / "hypr/tessera/glass.lua"), *(events or ("hyprland.start",))],
                           env=env, capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.strip()

    def test_a_crash_is_skipped_until_another_build(self):
        self.assertEqual(self.session(10, "a"), "load")
        self.assertEqual(self.mark.read_text(), "trying 100 a 10 1\n")
        # (the same boot, and it never said goodbye)
        self.assertEqual(self.session(11, "a"), "says so")
        self.assertEqual(self.mark.read_text(), "failed 100\n")
        # still, after a logout and a restart of the computer
        self.assertEqual(self.session(12, "a", "hyprland.start", "hyprland.shutdown"), "says so")
        self.assertEqual(self.session(5, "b"), "says so")
        (self.d / "data/tessera/tessera-glass.so").write_text("x" * 101)
        self.assertEqual(self.session(6, "b"), "load")

    def test_a_logout_or_restart_is_no_crash(self):
        self.assertEqual(self.session(10, "a", "hyprland.start", "hyprland.shutdown"), "load")
        self.assertFalse(self.mark.exists())
        self.assertEqual(self.session(11, "a"), "load")

    def test_a_power_loss_is_tried_again_once(self):
        self.assertEqual(self.session(10, "a"), "load")
        self.assertEqual(self.session(10, "b"), "load")
        self.assertEqual(self.mark.read_text(), "trying 100 b 10 2\n")
        # (twice in a row: the plugin may be what takes the computer down)
        self.assertEqual(self.session(10, "c"), "says so")

    def test_a_crash_then_a_restart_is_a_crash(self):
        self.assertEqual(self.session(10, "a"), "load")
        (self.d / "reports/hyprlandCrashReport10.txt").write_text("Hyprland\n")
        self.assertEqual(self.session(20, "b"), "says so")

    def test_another_session_ending_leaves_the_mark(self):
        self.assertEqual(self.session(10, "a"), "load")
        self.session(9, "a", "hyprland.shutdown")
        self.assertTrue(self.mark.exists())

    def test_a_mark_from_before_counts_as_a_crash(self):
        self.mark.write_text("100\n")
        self.assertEqual(self.session(10, "a"), "says so")
        self.mark.write_text("99\n")
        self.assertEqual(self.session(10, "a"), "load")

    def test_a_refused_plugin_is_built_again_once(self):
        d = self.d
        bin_, calls = d / "bin", d / "calls"
        bin_.mkdir()
        (d / "root/shell/assets/scripts").mkdir(parents=True)
        (d / "root/tools").mkdir()
        (d / "root/hypr/plugin/tessera-glass").mkdir(parents=True)
        script = d / "root/shell/assets/scripts/glass-refused.sh"
        shutil.copy(ROOT / "shell/assets/scripts/glass-refused.sh", script)
        (d / "root/tools/build-plugin.sh").write_text(f'echo "$1" >> {calls}\n')
        (d / "graphics").write_text("0.7.0\n")
        for name, body in {"pkg-config": f'case "$2" in hyprgraphics) cat {d}/graphics;; *) echo 0.57.2;; esac', "pacman": "echo hyprland 0.57.2-5"}.items():
            (bin_ / name).write_text("#!/bin/sh\n" + body + "\n")
            (bin_ / name).chmod(0o755)

        def run():
            env = {"PATH": f"{bin_}:/usr/bin:/bin", "HOME": str(d), "XDG_DATA_HOME": str(d / "data")}
            self.assertEqual(subprocess.run(["bash", str(script)], env=env, timeout=30).returncode, 0)
            return calls.read_text().split() if calls.exists() else []
        self.assertEqual(run(), ["--load"])
        self.assertEqual(run(), ["--load"])  # (the same Hyprland: not at every login)
        (d / "graphics").write_text("0.8.0\n")
        self.assertEqual(run(), ["--load", "--load"])
        # a bundle holds its own Hyprland: never built here
        (d / "root/bundle.json").write_text("{}")
        (d / "graphics").write_text("0.9.0\n")
        self.assertEqual(run(), ["--load", "--load"])


@unittest.skipUnless(shutil.which("make"), "requires make")
class BuiltAgain(unittest.TestCase):
    def test_a_library_of_hyprlands_counts(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            src = d / "src"
            shutil.copytree(ROOT / "hypr/plugin/tessera-glass", src, ignore=shutil.ignore_patterns("*.so", ".built-against"))
            (d / "graphics").write_text("0.7.0\n")
            (d / "bin").mkdir()
            for name, body in {"pkg-config": f'case "$*" in *hyprgraphics) cat {d}/graphics;; *--modversion*) echo 0.57.2;; esac',
                               "g++": f'case "$*" in *" -dM "*) exit;; esac; echo built >> {d}/calls; for a; do case $a in *.new) echo so > "$a";; esac; done'}.items():
                (d / "bin" / name).write_text("#!/bin/sh\n" + body + "\n")
                (d / "bin" / name).chmod(0o755)

            def make():
                env = {"PATH": f"{d}/bin:/usr/bin:/bin", "HOME": str(d)}
                r = subprocess.run(["make", "-C", str(src), "-s"], env=env, capture_output=True, text=True, timeout=30)
                self.assertEqual(r.returncode, 0, r.stderr)
                return (d / "calls").read_text().count("built")
            self.assertEqual(make(), 1)
            self.assertEqual(make(), 1)
            (d / "graphics").write_text("0.8.0\n")
            self.assertEqual(make(), 2)
            self.assertEqual(make(), 2)


if __name__ == "__main__":
    unittest.main()
