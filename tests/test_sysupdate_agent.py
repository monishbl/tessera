"""sysupdate.py: a pkexec refused at once with no password asked (no polkit
agent yet, an update started just after login) is tried once more, not
reported as "Not allowed" (30 Nov, server1)"""
import importlib.util
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]


def load():
    spec = importlib.util.spec_from_file_location("sysupdate_agent", ROOT / "shell/assets/scripts/sysupdate.py")
    m = importlib.util.module_from_spec(spec)
    sys.modules["sysupdate_agent"] = m
    spec.loader.exec_module(m)
    return m


S = load()


class BootAnimationLock(unittest.TestCase):
    """pacman's lock as tessera-root.py no_package_change writes it"""

    def said(self, text):
        with tempfile.TemporaryDirectory() as d:
            lock = pathlib.Path(d, "db.lck")
            lock.write_text(text)
            told = []
            with mock.patch.object(S, "DBLOCK", str(lock)), \
                    mock.patch.object(S, "finish", lambda *a, **k: told.append(a)), \
                    mock.patch.object(S.subprocess, "run", return_value=mock.Mock(returncode=1)):
                S.real_run({"steps": []})
            return " ".join(told[0])

    def test_one_from_before_a_restart_is_left_over(self):
        # (24 Dec: only its process number was looked at, and another program
        # had it after the restart: "wait until it's done", for ever)
        boot = pathlib.Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        self.assertIn("is being set", self.said(f"tessera boot animation {os.getpid()} {boot}\n"))
        for gone in (f"{os.getpid()} another-boot", f"999999999 {boot}"):
            said = self.said(f"tessera boot animation {gone}\n")
            self.assertIn("cut off", said)
            self.assertIn("boot animation", said)
            self.assertIn("sudo rm", said)
        self.assertNotIn("boot animation", self.said(""))  # (pacman's own)


class NoAgentYet(unittest.TestCase):
    def test_an_instant_refusal_before_any_password_is_no_agent(self):
        self.assertTrue(S.refused_without_asking(127, False, 0.4))

    def test_a_refusal_after_the_dialog_is_a_real_one(self):
        self.assertFalse(S.refused_without_asking(127, False, 9.0), "the dialog was there and it was refused")
        self.assertFalse(S.refused_without_asking(127, True, 0.4), "authenticated already")
        self.assertFalse(S.refused_without_asking(126, False, 0.4), "126: dismissed, the user's own cancel")
        self.assertFalse(S.refused_without_asking(0, False, 0.4))

    def test_the_retry_is_in_the_root_run(self):
        src = (ROOT / "shell/assets/scripts/sysupdate.py").read_text()
        self.assertIn("refused_without_asking(code, authed, time.monotonic() - t0)", src)


if __name__ == "__main__":
    unittest.main()
