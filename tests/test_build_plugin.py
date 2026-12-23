"""tools/build-plugin.sh --load when Hyprland's own program was replaced
under the session (a system update): the glass that runs stays, and it says
to log out, instead of unloading it and failing (23 Dec)."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class ReplacedHyprland(unittest.TestCase):
    def load(self, exe, arg="--load", built_for=None):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            bin_, calls = d / "bin", d / "calls"
            bin_.mkdir()
            (d / "run/hypr/sig").mkdir(parents=True)
            (d / "run/hypr/sig/hyprland.lock").write_text("77\nwayland-1\n")
            (d / "proc/77").mkdir(parents=True)
            os.symlink(exe, d / "proc/77/exe")
            (d / "root/tools").mkdir(parents=True)
            (d / "root/hypr/plugin/tessera-glass").mkdir(parents=True)
            (d / "root/hypr/plugin/tessera-glass/tessera-glass.so").write_text("so")
            (d / "root/tools/build-plugin.sh").write_text((ROOT / "tools/build-plugin.sh").read_text())
            for name, body in {"make": "exit 0", "pkg-config": "echo 0.57.2",
                               "hyprctl": f'echo "$*" >> {calls}; case "$*" in *version*) echo \'{{"version": "0.57.2"}}\';; *) echo ok;; esac'}.items():
                (bin_ / name).write_text("#!/bin/sh\n" + body + "\n")
                (bin_ / name).chmod(0o755)
            if built_for:
                (d / "dest").mkdir()
                (d / "dest/tessera-glass.so").write_text("there")
                (d / "dest/tessera-glass.built-for").write_text(built_for + "\n")
            env = {"PATH": f"{bin_}:/usr/bin:/bin", "HOME": str(d), "XDG_RUNTIME_DIR": str(d / "run"), "HYPRLAND_INSTANCE_SIGNATURE": "sig",
                   "TESSERA_PROC": str(d / "proc"), "TESSERA_PLUGIN_INNER": "1", "TESSERA_PLUGIN_DEST": str(d / "dest")}
            r = subprocess.run(["bash", str(d / "root/tools/build-plugin.sh"), arg], env=env, capture_output=True, text=True, timeout=30)
            return r, calls.read_text() if calls.exists() else ""

    def test_the_running_glass_stays(self):
        r, calls = self.load("/usr/bin/Hyprland (deleted)")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("log out and back in", r.stdout)
        self.assertNotIn("plugin", calls)

    def test_otherwise_it_loads(self):
        r, calls = self.load("/usr/bin/Hyprland")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("plugin load", calls)

    # --load-only (24 Dec): the updater's, which puts its own build in place;
    # it unloaded the glass that ran without asking any of this
    def test_the_updaters_load_keeps_the_running_glass_too(self):
        r, calls = self.load("/usr/bin/Hyprland (deleted)", "--load-only", "0.57.2")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("plugin", calls)
        self.assertNotIn("Loaded", r.stdout)

    def test_the_updaters_load_builds_nothing(self):
        r, calls = self.load("/usr/bin/Hyprland", "--load-only", "0.57.2")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("plugin load", calls)
        self.assertIn("Loaded", r.stdout)
        self.assertNotIn("Buil", r.stdout)

    def test_the_updaters_load_is_for_this_hyprland_only(self):
        r, calls = self.load("/usr/bin/Hyprland", "--load-only", "0.58.0")
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("plugin", calls)


if __name__ == "__main__":
    unittest.main()
