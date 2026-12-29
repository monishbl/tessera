"""fingerprint.py: finding the reader (vendor drivers first, then systemd's
fingerprint hwdb), what it still needs, and where a finger is accepted (the
marked PAM lines), all against a stand-in system root."""
import importlib.util
import os
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/fingerprint.py"
spec = importlib.util.spec_from_file_location("fingerprint", SCRIPT)
fp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fp)


class Root(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.old = fp.ROOT
        fp.ROOT = str(self.root)

    def tearDown(self):
        fp.ROOT = self.old
        self.tmp.cleanup()

    def write(self, rel, text=""):
        p = self.root / rel.lstrip("/")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def usb(self, name, vid, pid):
        self.write(f"/sys/bus/usb/devices/{name}/idVendor", vid + "\n")
        self.write(f"/sys/bus/usb/devices/{name}/idProduct", pid + "\n")

    def package(self, name):
        (self.root / f"var/lib/pacman/local/{name}-1.0-1").mkdir(parents=True)


class Reader(Root):
    def test_none(self):
        self.usb("1-1", "8087", "0033")
        self.assertIsNone(fp.find_reader())

    def test_hwdb_reader(self):
        self.write(fp.HWDB, "# comment\nusb:v27C6p5110*\n ID_AUTOSUSPEND=1\nusb:v06CBp00BD*\n")
        self.usb("1-1", "27c6", "5110")
        self.assertEqual(fp.find_reader(), {"id": "27c6:5110", "name": "Fingerprint reader"})

    def test_vendor_driver_first(self):
        self.write(fp.HWDB, "usb:v27C6p5110*\n")
        self.usb("1-1", "27c6", "5110")
        self.usb("1-2", "0a5c", "5843")
        self.assertEqual(fp.find_reader()["name"], "Broadcom ControlVault 3")

    def test_controlvault_before_its_firmware_update(self):
        # (it shows as 5841 until its driver has updated the firmware)
        self.usb("3-8", "0a5c", "5841")
        r = fp.find_reader()
        self.assertEqual(r["name"], "Broadcom ControlVault 3")
        self.assertEqual(fp.needs(r), ([], ["libfprint-tod", "libfprint-2-tod1-broadcom", "fprintd"]))


class SlowStart(unittest.TestCase):
    def run_with(self, out):
        return lambda argv, **kw: type("P", (), {"stdout": out})()

    def test_stopped_while_starting(self):
        self.assertTrue(fp.slow_start(self.run_with("timeout\n")))

    def test_started_or_never_run(self):
        for out in ("success\n", "", "exit-code\n"):
            self.assertFalse(fp.slow_start(self.run_with(out)), out)

    def test_without_systemctl(self):
        def missing(argv, **kw):
            raise FileNotFoundError(argv[0])
        self.assertFalse(fp.slow_start(missing))


class Unsupported(Root):
    def test_maker_without_a_driver(self):
        self.usb("1-1", "27c6", "55a4")  # (a Goodix reader libfprint doesn't list)
        r = fp.find_reader()
        self.assertEqual(r, {"id": "27c6:55a4", "name": "Goodix fingerprint reader", "unsupported": True})
        self.assertEqual(fp.needs(r), ([], []))

    def test_known_one_wins(self):
        self.write(fp.HWDB, "usb:v27C6p55A4*\n")
        self.usb("1-1", "27c6", "55a4")
        self.assertNotIn("unsupported", fp.find_reader())


class HwdbUnsupported(Root):
    """systemd's list ends with readers known not to work: "Found… Restart"
    showed for them for ever (29 Dec)"""
    HW = ("# Supported by libfprint driver elan\nusb:v04F3p0903*\nusb:v04F3p0907*\n ID_AUTOSUSPEND=1\n"
          "# Known unsupported devices\nusb:v04F3p036B*\nusb:v27C6p5110*\nusb:v04F3p0903*\n ID_AUTOSUSPEND=1\n")

    def test_the_two_lists(self):
        self.write(fp.HWDB, self.HW)
        # (one in both is driven)
        self.assertEqual(fp.hwdb_readers(), ({"04f3:0903", "04f3:0907"}, {"04f3:036b", "27c6:5110"}))

    def test_a_reader_without_a_driver_says_so(self):
        self.write(fp.HWDB, self.HW)
        self.usb("1-1", "04f3", "036b")
        r = fp.find_reader()
        self.assertEqual(r, {"id": "04f3:036b", "name": "Fingerprint reader", "unsupported": True})
        self.assertEqual(fp.needs(r), ([], []))

    def test_its_maker_is_named(self):
        self.write(fp.HWDB, self.HW)
        self.usb("1-1", "27c6", "5110")
        self.assertEqual(fp.find_reader()["name"], "Goodix fingerprint reader")

    def test_a_driven_one_wins(self):
        self.write(fp.HWDB, self.HW)
        self.usb("1-1", "27c6", "5110")
        self.usb("1-2", "04f3", "0907")
        self.assertNotIn("unsupported", fp.find_reader())


    def test_one_that_works_is_never_called_undriven(self):
        # (python-validity, a TOD driver: fprintd has it, whatever the lists say)
        self.write(fp.HWDB, self.HW)
        self.usb("1-1", "04f3", "036b")
        r = fp.find_reader()
        self.assertNotIn("unsupported", fp.seen(r, True))
        self.assertTrue(fp.seen(r, False)["unsupported"])
        self.assertIsNone(fp.seen(None, True))


class Problem(unittest.TestCase):
    def why(self, message):
        class F:
            def device(self):
                raise RuntimeError(message)
        old, fp.Fprint = fp.Fprint, F
        try:
            return fp.enrolled()
        finally:
            fp.Fprint = old

    def test_what_fprintd_says(self):
        e = "GDBus.Error:net.reactivated.Fprint.Error."
        self.assertEqual(self.why(e + "NoSuchDevice: No devices available"), (False, [], "noDevice"))
        self.assertEqual(self.why(e + "PermissionDenied: Not Authorized"), (False, [], "notAllowed"))
        self.assertEqual(self.why(e + "NoEnrolledPrints: none"), (True, [], ""))
        self.assertEqual(self.why("Timeout was reached"), (False, [], "noAnswer"))


class Needs(Root):
    cv3 = {"id": "0a5c:5843", "name": "Broadcom ControlVault 3"}

    def test_no_reader(self):
        self.assertEqual(fp.needs(None), ([], []))

    def test_plain_reader_needs_fprintd(self):
        self.assertEqual(fp.needs({"id": "27c6:5110", "name": ""}), (["fprintd"], []))
        self.package("fprintd")
        self.assertEqual(fp.needs({"id": "27c6:5110", "name": ""}), ([], []))

    def test_vendor_reader_all_from_the_aur_helper(self):
        # (fprintd goes with the AUR packages, so the repo's libfprint never comes)
        self.assertEqual(fp.needs(self.cv3), ([], ["libfprint-tod", "libfprint-2-tod1-broadcom", "fprintd"]))

    def test_vendor_reader_only_whats_missing(self):
        self.package("fprintd")
        self.package("libfprint-tod")
        self.assertEqual(fp.needs(self.cv3), ([], ["libfprint-2-tod1-broadcom"]))

    def test_prefix_is_not_installed(self):
        self.package("libfprint-tod-git")  # (another package, not libfprint-tod)
        self.assertFalse(fp.installed("libfprint-tod"))
        self.assertTrue(fp.installed("libfprint-tod-git"))


class Pam(Root):
    def test_marked_lines(self):
        self.write("/etc/pam.d/sudo", "auth sufficient pam_fprintd.so " + fp.MARK + "\nauth include system-auth\n")
        self.write("/etc/pam.d/polkit-1", "auth include system-auth\n")
        self.write("/etc/pam.d/lightdm", "auth sufficient pam_fprintd.so " + fp.MARK + "\n")
        self.assertEqual(fp.pam_state(), {"polkit": False, "sudo": True, "login": True})

    def test_missing_files(self):
        self.assertEqual(fp.pam_state(), {"polkit": False, "sudo": False, "login": False})


class Cli(unittest.TestCase):
    def test_unknown_finger(self):
        import io
        from contextlib import redirect_stdout
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(fp.enroll("nose"), 1)
        self.assertIn("unknown finger", out.getvalue())

    def test_usage(self):
        import io
        from contextlib import redirect_stdout
        with redirect_stdout(io.StringIO()):
            self.assertEqual(fp.main(["frobnicate"]), 2)

    def test_dbus_error_names(self):
        class E(Exception):
            message = "GDBus.Error:net.reactivated.Fprint.Error.NoEnrolledPrints: none"
        self.assertEqual(fp.dbus_error(E()), "NoEnrolledPrints")
        self.assertEqual(fp.dbus_error(ValueError("plain")), "plain")


if __name__ == "__main__":
    unittest.main()
