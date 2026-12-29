"""hypr/tessera/discrete-gpu.lua: the NVIDIA GPU draws only when asked
(displays.discreteGpu), a monitor is on it, and the last try reached the
desktop (GitHub #3). Plain Lua with a stub `hl`, a fake /sys and /dev."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LUA = ROOT / "hypr/tessera/discrete-gpu.lua"

STUB = r'''
ENV = {}
hl = { env = function(k, v) ENV[k] = v end }
TESSERA_HYPR_DIR = arg[1]
TESSERA_USER_DIR = arg[2]
dofile(arg[1] .. "/discrete-gpu.lua")
local keys = {}
for k, v in pairs(ENV) do keys[#keys + 1] = k .. "=" .. v end
table.sort(keys)
print(table.concat(keys, ";"))
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class DiscreteGpu(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = self.d = Path(self.tmp.name)
        self.sys, self.dev, self.user = d / "sys", d / "dev", d / "user"
        self.state = d / "state/tessera/discrete-gpu"
        (self.sys / "class/drm").mkdir(parents=True)
        (self.sys / "module/nvidia_drm/parameters").mkdir(parents=True)
        (self.sys / "module/nvidia_drm/parameters/modeset").write_text("Y\n")
        (self.dev / "dri").mkdir(parents=True)
        self.user.mkdir()
        self.stub = d / "t.lua"
        self.stub.write_text(STUB)

    def tearDown(self):
        self.tmp.cleanup()

    def card(self, n, vendor, outputs=()):
        c = self.sys / "class/drm" / f"card{n}"
        (c / "device").mkdir(parents=True)
        (c / "device/vendor").write_text(vendor + "\n")
        (self.dev / "dri" / f"card{n}").write_text("")
        for name, status in outputs:
            o = self.sys / "class/drm" / f"card{n}-{name}"
            o.mkdir()
            (o / "status").write_text(status + "\n")

    def want(self, on=True):
        (self.user / "config.json").write_text(json.dumps({"displays": {"discreteGpu": on}}))

    def run_lua(self, sig="sig1", **env):
        e = {"PATH": os.environ["PATH"], "HOME": str(self.d), "TESSERA_SYSFS": str(self.sys), "TESSERA_DEV": str(self.dev),
             "TESSERA_GPU_STATE": str(self.state), "HYPRLAND_INSTANCE_SIGNATURE": sig}
        e.update(env)
        r = subprocess.run(["lua", str(self.stub), str(LUA.parent), str(self.user)], capture_output=True, text=True, env=e, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.strip()

    def state_text(self):
        return self.state.read_text().strip() if self.state.exists() else ""

    def hybrid(self, plugged=True):
        self.card(0, "0x10de", [("DP-1", "connected" if plugged else "disconnected"), ("HDMI-A-1", "disconnected")])
        self.card(1, "0x1002", [("eDP-1", "connected")])

    def test_off_by_default_and_when_off(self):
        self.hybrid()
        self.assertEqual(self.run_lua(), "")
        self.want(False)
        self.assertEqual(self.run_lua(), "")
        self.assertEqual(self.state_text(), "")

    def test_nvidia_first_when_a_monitor_is_on_it(self):
        self.hybrid()
        self.want()
        out = self.run_lua()
        self.assertIn(f"AQ_DRM_DEVICES={self.dev}/dri/card0:{self.dev}/dri/card1", out)
        self.assertIn("__GLX_VENDOR_LIBRARY_NAME=nvidia", out)
        self.assertEqual(self.state_text(), "trying sig1")

    def test_nothing_plugged_into_nvidia_the_laptop_screen_as_ever(self):
        self.hybrid(plugged=False)
        self.want()
        self.assertEqual(self.run_lua(), "")

    def test_yours_is_never_touched(self):
        self.hybrid()
        self.want()
        self.assertEqual(self.run_lua(AQ_DRM_DEVICES="/dev/dri/card1"), "")
        self.assertEqual(self.state_text(), "")

    def test_a_try_that_never_reached_the_desktop_is_not_tried_again(self):
        self.hybrid()
        self.want()
        self.run_lua(sig="first")
        # (the next login: the shell never said ok)
        self.assertEqual(self.run_lua(sig="second"), "")
        self.assertEqual(self.state_text(), "failed")
        self.assertEqual(self.run_lua(sig="third"), "")
        # one that worked: tried again at the next login
        self.state.write_text("ok first\n")
        self.assertIn("AQ_DRM_DEVICES", self.run_lua(sig="fourth"))

    def test_a_reload_in_the_same_session_changes_nothing(self):
        self.hybrid()
        self.want()
        self.run_lua(sig="s")
        self.assertEqual(self.run_lua(sig="s"), "")
        self.assertEqual(self.state_text(), "trying s")
        self.state.write_text("ok s\n")
        self.assertEqual(self.run_lua(sig="s"), "")
        self.assertEqual(self.state_text(), "ok s")

    def test_needs_mode_setting_and_two_gpus(self):
        self.hybrid()
        self.want()
        (self.sys / "module/nvidia_drm/parameters/modeset").write_text("N\n")
        self.assertEqual(self.run_lua(), "")
        (self.sys / "module/nvidia_drm/parameters/modeset").write_text("Y\n")
        shutil.rmtree(self.sys / "class/drm/card1")
        self.assertEqual(self.run_lua(), "")  # (NVIDIA alone: gpu.lua's case, nothing to choose)

    @unittest.skipIf(os.geteuid() == 0, "root reads everything")
    def test_a_mode_setting_only_root_may_read(self):
        # (NVIDIA's drivers up to 590 at least: 0400)
        self.hybrid()
        self.want()
        p = self.sys / "module/nvidia_drm/parameters/modeset"
        p.chmod(0)
        self.assertIn("AQ_DRM_DEVICES", self.run_lua())
        # its card without outputs: mode setting is off (or it has none)
        self.state.unlink()
        for o in ("card0-DP-1", "card0-HDMI-A-1"):
            shutil.rmtree(self.sys / "class/drm" / o)
        self.assertEqual(self.run_lua(), "")
        self.assertEqual(self.state_text(), "")

    def test_nouveau_is_not_nvidias_driver(self):
        self.hybrid()
        self.want()
        shutil.rmtree(self.sys / "module/nvidia_drm")
        self.assertEqual(self.run_lua(), "")

    def test_a_usb_display_adapter_is_not_a_second_gpu(self):
        self.want()
        self.card(0, "0x10de", [("DP-1", "connected")])
        self.card(1, "0x1002", [("DVI-I-1", "connected")])
        (self.sys / "class/drm/card1/device/vendor").unlink()  # (DisplayLink's evdi)
        self.assertEqual(self.run_lua(), "")
        # beside two GPUs it stays in the list, so its screens stay on
        self.card(2, "0x8086", [("eDP-1", "connected")])
        self.assertIn(f"AQ_DRM_DEVICES={self.dev}/dri/card0:{self.dev}/dri/card1:{self.dev}/dri/card2", self.run_lua())


# hyprland.lua's part that loads gpu.lua, and what the installer writes in it
GPU = r'''
hl = { env = function(k, v) print(k .. "=" .. v) end, config = function() end }
dir = arg[1]
local t = io.open(arg[2]):read("a")
local a = t:find("local nvidia = io.open", 1, true)
local _, b = t:find("/tessera/gpu.lua\")\nend", a, true)
assert(load(t:sub(a, b)))()
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class GpuFile(unittest.TestCase):
    def test_only_while_nvidias_driver_runs(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "tessera").mkdir()
            (d / "tessera/gpu.lua").write_text('hl.env("LIBVA_DRIVER_NAME", "nvidia")\n')
            (d / "t.lua").write_text(GPU)

            def loaded():
                r = subprocess.run(["lua", str(d / "t.lua"), str(d), str(ROOT / "hypr/hyprland.lua")], capture_output=True, text=True, timeout=20,
                                   env={"PATH": os.environ["PATH"], "TESSERA_SYSFS": str(d / "sys")})
                self.assertEqual(r.returncode, 0, r.stderr)
                return r.stdout.strip()
            self.assertEqual(loaded(), "")  # (nouveau, or the card is gone)
            (d / "sys/module/nvidia").mkdir(parents=True)
            (d / "sys/module/nvidia/version").write_text("580.105.08\n")
            self.assertEqual(loaded(), "LIBVA_DRIVER_NAME=nvidia")


if __name__ == "__main__":
    unittest.main()
