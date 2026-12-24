"""tools/build-plugin.sh --load when Hyprland's own program was replaced
under the session (a system update): the glass that runs stays, and it says
to log out, instead of unloading it and failing (23 Dec)."""
import importlib.util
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


VERSION_H = """#pragma once
#define GIT_COMMIT_HASH    "11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947"
#define AQUAMARINE_VERSION "0.16.0"
#define AQUAMARINE_VERSION_MAJOR 0
#define HYPRLANG_VERSION     "0.6.8"
#define HYPRUTILS_VERSION    "0.14.5"
#define HYPRCURSOR_VERSION   "0.1.14"
#define HYPRGRAPHICS_VERSION "%s"
"""
KEY = "11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947_aq_0.16_hu_0.14_hg_%s_hc_0.1_hlg_0.6"


class AnotherBuildOfTheSameHyprland(unittest.TestCase):
    """22 Dec: the same Hyprland version, built again for hyprgraphics 0.8:
    the plugin was refused, and only its X.Y.Z was ever looked at. No
    compiler and no Hyprland here: both are stand-ins."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = self.d = Path(self.tmp.name)
        for p in ("bin", "run/hypr/sig", "proc/77", "root/tools", "root/hypr/plugin/tessera-glass", "data/tessera"):
            (d / p).mkdir(parents=True)
        (d / "run/hypr/sig/hyprland.lock").write_text("77\nwayland-1\n")
        self.exe("/usr/bin/Hyprland")
        for t in ("build-plugin.sh", "glass-abi.py"):
            (d / "root/tools" / t).write_text((ROOT / "tools" / t).read_text())
        self.headers("0.7.0")
        self.running("0.7")
        self.binary("0.7")
        self.program("make", f'echo built >> {d}/made; echo so > {d}/root/hypr/plugin/tessera-glass/tessera-glass.so')
        self.program("pkg-config", "echo 0.57.2")
        self.program("hyprctl", f'echo "$*" >> {d}/calls; case "$*" in *version*) cat {d}/running;; *) echo ok;; esac')
        self.program("Hyprland", f"cat {d}/binary")
        self.so = d / "data/tessera/tessera-glass.so"

    def tearDown(self):
        self.tmp.cleanup()

    def program(self, name, body):
        (self.d / "bin" / name).write_text("#!/bin/sh\n" + body + "\n")
        (self.d / "bin" / name).chmod(0o755)

    def headers(self, graphics):
        (self.d / "version.h").write_text(VERSION_H % graphics)

    def running(self, graphics):
        (self.d / "running").write_text('{\n  "version": "0.57.2",\n  "abiHash": "%s"\n}\n' % (KEY % graphics))

    def binary(self, graphics):
        (self.d / "binary").write_text('{"version": "0.57.2", "abiHash": "%s"}\n' % (KEY % graphics))

    def exe(self, to):
        link = self.d / "proc/77/exe"
        if link.is_symlink():
            link.unlink()
        os.symlink(to, link)

    def env(self):
        d = self.d
        return {"PATH": f"{d}/bin:/usr/bin:/bin", "HOME": str(d), "XDG_DATA_HOME": str(d / "data"), "XDG_RUNTIME_DIR": str(d / "run"),
                "HYPRLAND_INSTANCE_SIGNATURE": "sig", "TESSERA_PROC": str(d / "proc"), "TESSERA_HYPR_VERSION_H": str(d / "version.h"),
                "TESSERA_HYPRLAND_BIN": str(d / "bin/Hyprland")}

    def build(self, *args):
        for f in ("calls", "made"):
            (self.d / f).unlink(missing_ok=True)
        r = subprocess.run(["bash", str(self.d / "root/tools/build-plugin.sh"), *args], env=self.env(), capture_output=True, text=True, timeout=60)
        read = lambda f: (self.d / f).read_text() if (self.d / f).exists() else ""  # noqa: E731
        return r, "built" in read("made"), read("calls")

    def abi(self, *args):
        return subprocess.run(["python3", "-I", str(ROOT / "tools/glass-abi.py"), *args], env=self.env(), capture_output=True, text=True, timeout=60)

    def update(self, graphics="0.8.0"):
        """The packages change under the session"""
        self.headers(graphics)
        self.binary(graphics.rsplit(".", 1)[0])
        self.exe("/usr/bin/Hyprland (deleted)")

    def test_the_key_is_what_hyprland_compares(self):
        self.assertEqual(self.abi("key").stdout.strip(), KEY % "0.7")

    def test_no_plugin_is_nothing_to_rebuild(self):
        self.assertEqual(self.abi("stale").returncode, 3)
        r, made, _ = self.build("--if-stale")
        self.assertEqual((r.returncode, made), (0, False), r.stdout + r.stderr)

    def test_a_librarys_update_builds_it_again_once(self):
        r, made, _ = self.build()
        self.assertTrue(made, r.stdout + r.stderr)
        self.assertEqual((self.d / "data/tessera/tessera-glass.built-against").read_text().strip(), KEY % "0.7")
        self.assertEqual(self.build("--if-stale")[1], False)
        # (a patch release: Hyprland doesn't compare it)
        self.update("0.7.3")
        self.assertEqual(self.build("--if-stale")[1], False)
        self.update("0.8.0")
        r, made, calls = self.build("--if-stale", "--load")
        self.assertTrue(made)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        # the glass that runs stays; it says when the new one is used, and why
        self.assertNotIn("plugin", calls)
        self.assertIn("log out and back in", r.stdout)
        self.assertEqual(self.build("--if-stale")[1], False)

    def test_never_into_a_running_hyprland_of_another_build(self):
        # (the same version and program; only the library differs)
        self.headers("0.8.0")
        self.binary("0.8")
        r, made, calls = self.build("--load")
        self.assertEqual((r.returncode, made), (0, True), r.stdout + r.stderr)
        self.assertNotIn("plugin", calls)
        self.assertIn("another build", r.stdout)
        self.running("0.8")
        self.assertIn("plugin load", self.build("--load")[2])

    def test_the_updaters_load_looks_at_the_key_too(self):
        self.build()
        self.headers("0.8.0")
        self.running("0.8")
        r, _, calls = self.build("--load-only")
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("plugin", calls)

    def test_one_the_installed_hyprland_wouldnt_take_replaces_nothing(self):
        self.build()
        self.so.write_text("the one that works")
        self.headers("0.8.0")  # (the headers alone: the program is still for 0.7)
        r, made, _ = self.build()
        self.assertTrue(made)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("error: the new build wouldn't load", r.stdout)
        self.assertEqual(self.so.read_text(), "the one that works")

    def test_an_older_build_is_read_itself(self):
        commit, libs = KEY.split("_")[0].encode(), (b"0.16.0", b"0.14.5", b"0.7.0", b"0.1.14", b"0.6.8")
        self.so.write_bytes(b"\0" + commit + b"\0" + b"\0".join(libs) + b"\0")
        self.assertEqual(self.abi("stale").returncode, 1)
        self.headers("0.8.0")
        self.assertEqual(self.abi("stale").returncode, 0)


class AfterASystemUpdate(unittest.TestCase):
    """sysupdate.py's last step, whatever package it was that changed"""

    def setUp(self):
        spec = importlib.util.spec_from_file_location("sysupdate_glass", ROOT / "shell/assets/scripts/sysupdate.py")
        self.m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.m)
        self.tmp = tempfile.TemporaryDirectory()
        d = self.d = Path(self.tmp.name)
        (d / "tools").mkdir()
        self.m.STATUS = str(d / "status.json")
        self.m.log = open(d / "log", "w")
        self.m.authed = True

    def tearDown(self):
        self.m.log.close()
        self.tmp.cleanup()

    def tools(self, stale, build, login=1):
        (self.d / "tools/glass-abi.py").write_text(f"import sys\nif sys.argv[1] == 'login': print('Hyprland was updated since you logged in'); sys.exit({login})\nsys.exit({stale})\n")
        (self.d / "tools/build-plugin.sh").write_text(f'echo "$*" > {self.d}/args\n{build}\n')

    def test_built_again_when_its_stale(self):
        self.tools(0, "echo done", login=0)
        self.m.glass_step(str(self.d))
        self.assertEqual((self.d / "args").read_text(), "--if-stale\n")  # (never loaded from here)
        self.assertEqual(self.m.state["glass"], {"built": True, "error": "", "login": True, "why": "Hyprland was updated since you logged in"})

    def test_a_failure_says_why_and_the_update_is_still_done(self):
        self.tools(0, 'echo "error: main.cpp:1: no"; exit 1')
        self.m.glass_step(str(self.d))
        self.assertEqual((self.m.state["glass"]["built"], self.m.state["glass"]["error"]), (False, "main.cpp:1: no"))

    def test_nothing_when_it_fits_or_nothing_was_installed(self):
        self.tools(1, "")
        self.m.glass_step(str(self.d))
        self.assertNotIn("glass", self.m.state)
        self.tools(0, "")
        self.m.authed = False
        self.m.glass_step(str(self.d))
        self.assertNotIn("glass", self.m.state)

    def test_a_tests_system_never_reaches_the_real_plugin(self):
        self.tools(0, "")
        self.m.SYSTEM = str(self.d)
        self.m.glass_source = lambda: str(self.d)
        self.m.glass_step()
        self.assertFalse((self.d / "args").exists())
        self.m.SYSTEM = "/"
        self.m.glass_step()
        self.assertTrue((self.d / "args").exists())

    def test_a_bundles_plugin_isnt_built_here(self):
        self.tools(0, "")
        (self.d / "shell").mkdir()
        self.assertEqual(self.m.glass_source(str(self.d / "shell"), str(self.d / "none")), str(self.d))
        (self.d / "bundle.json").write_text("{}")
        self.assertEqual(self.m.glass_source(str(self.d / "shell"), str(self.d / "none")), "")


if __name__ == "__main__":
    unittest.main()
