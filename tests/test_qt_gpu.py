"""shell/assets/scripts/qt-gpu.sh: Qt Quick on Vulkan when NVIDIA draws
(GitHub #3: on NVIDIA's GLES path the QML shell and the login screen drew
black), nothing changed elsewhere. A fake /sys and Vulkan driver folder."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "shell/assets/scripts/qt-gpu.sh"


class QtGpu(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.sys = self.d / "sys"
        self.icd = self.d / "icd"
        self.icd.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def card(self, n, driver, draws=None):
        drv = self.sys / "bus/pci/drivers" / driver
        drv.mkdir(parents=True, exist_ok=True)
        dev = self.sys / "devices" / f"gpu{n}"
        dev.mkdir(parents=True, exist_ok=True)
        if not (dev / "driver").exists():
            (dev / "driver").symlink_to(drv)
        if draws is not None:  # (what the kernel lists: a render node, or none)
            (dev / f"drm/card{n}").mkdir(parents=True)
            if draws:
                (dev / f"drm/renderD{128 + n}").mkdir()
        cls = self.sys / "class/drm"
        cls.mkdir(parents=True, exist_ok=True)
        (cls / f"card{n}").mkdir(exist_ok=True)
        (cls / f"card{n}" / "device").symlink_to(dev)
        # (a connector: never counted as a GPU)
        (cls / f"card{n}-eDP-1").mkdir(exist_ok=True)

    def env(self, **extra):
        e = {"PATH": os.environ["PATH"], "TESSERA_SYSFS": str(self.sys), "TESSERA_VULKAN_ICD_DIR": str(self.icd)}
        e.update(extra)
        r = subprocess.run(["bash", "-c", f'source "{SCRIPT}"; qt_gpu_env; printf %s "${{QSG_RHI_BACKEND:-}}"'],
                           capture_output=True, text=True, env=e, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def test_vulkan_only_when_nvidia_draws(self):
        (self.icd / "nvidia_icd.json").write_text("{}")
        self.card(0, "nvidia")
        self.card(1, "amdgpu")
        # hybrid, Hyprland on the iGPU (the default): nothing changes
        self.assertEqual(self.env(), "")
        # Hyprland's first device is NVIDIA's
        self.assertEqual(self.env(AQ_DRM_DEVICES=f"{self.sys}/class/drm/card0:{self.sys}/class/drm/card1"), "vulkan")
        self.assertEqual(self.env(AQ_DRM_DEVICES=f"{self.sys}/class/drm/card1:{self.sys}/class/drm/card0"), "")
        # NVIDIA's libraries asked for by name
        self.assertEqual(self.env(__GLX_VENDOR_LIBRARY_NAME="nvidia"), "vulkan")
        self.assertEqual(self.env(__EGL_VENDOR_LIBRARY_FILENAMES="/usr/share/glvnd/egl_vendor.d/10_nvidia.json"), "vulkan")
        # yours wins
        self.assertEqual(self.env(QSG_RHI_BACKEND="opengl", __GLX_VENDOR_LIBRARY_NAME="nvidia"), "opengl")

    def test_nvidia_alone_draws(self):
        (self.icd / "nvidia_icd.json").write_text("{}")
        self.card(0, "nvidia")
        self.assertEqual(self.env(), "vulkan")

    def test_nvidia_beside_something_that_only_shows_a_picture(self):
        # a DisplayLink dock, the firmware's framebuffer, a server's display chip
        (self.icd / "nvidia_icd.json").write_text("{}")
        self.card(0, "simple-framebuffer", draws=False)
        self.card(1, "nvidia", draws=True)
        self.card(2, "evdi", draws=False)
        self.card(3, "ast", draws=False)
        self.assertEqual(self.env(), "vulkan")
        self.card(4, "i915", draws=True)
        self.assertEqual(self.env(), "")

    def test_without_nvidias_vulkan_nothing_changes(self):
        self.card(0, "nvidia")
        self.assertEqual(self.env(), "")

    def test_intel_or_amd_alone_never(self):
        (self.icd / "nvidia_icd.json").write_text("{}")
        self.card(0, "i915")
        self.assertEqual(self.env(), "")


if __name__ == "__main__":
    unittest.main()
