#!/usr/bin/env python3
"""Fingerprints (services/Fingerprint.qml): the reader, what it needs, the
fingers enrolled, and where a finger is accepted.

  fingerprint.py status          JSON (one line):
      {"reader": {"id": "0a5c:5843", "name"} | null,
       "fprintd": bool (installed), "device": bool (fprintd has the reader),
       "packages": [repo packages to install], "aur": [AUR packages],
       "enrolled": [finger names], "pam": {"polkit", "sudo", "login": bool},
       "slowStart": bool (systemd stopped fprintd while it was starting),
       "problem": "" | "noDevice" (fprintd runs and sees no reader) |
                  "notAllowed" | "noAnswer" (fprintd doesn't start or answer)}
  fingerprint.py enroll FINGER   enrolls one finger: JSON lines
      {"stage": "claimed", "stages": n} then {"result": "enroll-stage-passed"|
      "enroll-retry-scan"|…, "done": bool, "count": stages passed}, ending
      with {"ok", "error"}
  fingerprint.py delete FINGER   removes one ("all": every one): {"ok", "error"}
  fingerprint.py fix             fprintd gets longer to start (slowStart), then
                                 starts: {"ok", "error"}; it waits for the
                                 reader's firmware update (about a minute)

The reader: any listed in systemd's fingerprint hwdb (the readers libfprint
drives; those under its "Known unsupported devices" are readers with no
driver, and said so), and readers that need a vendor driver (DRIVERS: Dell's Broadcom
ControlVault 3 needs libfprint-tod and Dell's TOD driver from the AUR).
fprintd does the rest over D-Bus (net.reactivated.Fprint), as the person at
the computer: no root. Where a finger is accepted besides Tessera's lock
screen is a marked line in PAM files (tessera-root.py fingerprint), read here.
"""
import glob
import json
import os
import re
import shutil
import subprocess
import sys

HWDB = "/usr/lib/udev/hwdb.d/60-autosuspend-fingerprint-reader.hwdb"
# Readers whose driver isn't in libfprint itself: (name, AUR packages)
# (Broadcom's ControlVault 3 shows as 5841 while its firmware is still to be
# updated, which its driver does on fprintd's first start)
DRIVERS = {f"0a5c:{p}": ("Broadcom ControlVault 3", ["libfprint-tod", "libfprint-2-tod1-broadcom"])
           for p in ("5841", "5842", "5843", "5844", "5845")}
FINGERS = ["right-index-finger", "left-index-finger", "right-thumb", "left-thumb", "right-middle-finger",
           "left-middle-finger", "right-ring-finger", "left-ring-finger", "right-little-finger", "left-little-finger"]
def _old_names():
    """Tessera's old name (migrate-names.py: the one place that knows it)."""
    import importlib.util
    spec = importlib.util.spec_from_file_location("migrate_names", os.path.join(os.path.dirname(os.path.realpath(__file__)), "migrate-names.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


OLD = _old_names()
MARK = "# Tessera fingerprint"
OLD_MARK = OLD.OLD_FP_MARK  # (marked under the old name, until the root setup runs)
# Where a finger may be accepted (tessera-root.py fingerprint): the PAM file of each
PAM_FILES = {"polkit": ["polkit-1"], "sudo": ["sudo"], "login": ["greetd", "ly", "sddm", "lightdm", "lxdm"]}
# Makers of fingerprint readers (USB): one of theirs that libfprint doesn't
# know is a reader without a Linux driver yet, said so instead of hidden
VENDORS = {"27c6": "Goodix", "06cb": "Synaptics", "138a": "Validity", "10a5": "FPC", "1c7a": "Egis",
           "2808": "FocalTech", "147e": "UPEK", "08ff": "AuthenTec"}
ROOT = os.environ.get("TESSERA_SYSTEM_ROOT", "/")


def path(p):
    return os.path.join(ROOT, p.lstrip("/"))


def usb_ids():
    out = set()
    for d in glob.glob(path("/sys/bus/usb/devices/*")):
        try:
            with open(os.path.join(d, "idVendor")) as v, open(os.path.join(d, "idProduct")) as p:
                out.add(f"{v.read().strip().lower()}:{p.read().strip().lower()}")
        except OSError:
            continue
    return out


def input_ids():
    """USB devices that are a touchscreen, touchpad or keyboard (a HID
    interface, class 03): Goodix, Synaptics and FocalTech make those too, and
    theirs was shown as a fingerprint reader without a driver"""
    out = set()
    for f in glob.glob(path("/sys/bus/usb/devices/*:*/bInterfaceClass")):
        try:
            with open(f) as c:
                if c.read().strip() != "03":
                    continue
            dev = os.path.join(os.path.dirname(os.path.dirname(f)), os.path.basename(os.path.dirname(f)).split(":")[0])
            with open(os.path.join(dev, "idVendor")) as v, open(os.path.join(dev, "idProduct")) as p:
                out.add(f"{v.read().strip().lower()}:{p.read().strip().lower()}")
        except OSError:
            continue
    return out


def hwdb_readers():
    """systemd's fingerprint-reader hwdb: (the ids libfprint drives, the ids
    it lists as known but unsupported), lowercase "vvvv:pppp". The file ends
    with the second list, there only so those devices may sleep: taken for
    supported, they were "Found… Restart" for ever, whatever one did."""
    try:
        with open(path(HWDB)) as f:
            text = f.read()
    except OSError:
        return set(), set()
    ids = lambda t: {f"{v.lower()}:{p.lower()}" for v, p in re.findall(r"^usb:v([0-9A-Fa-f]{4})p([0-9A-Fa-f]{4})", t, re.M)}
    drives, _, rest = re.sub(r"(?im)^#.*unsupported.*$", "\0", text).partition("\0")
    good = ids(drives)
    return good, ids(rest) - good


def known_readers():
    """The USB ids libfprint drives."""
    return hwdb_readers()[0]


def find_reader(ids=None, known=None, undriven=None, inputs=None):
    # (an id given is taken as it is: only this computer's own are looked up)
    inputs = inputs if inputs is not None else input_ids() if ids is None else set()
    ids = usb_ids() if ids is None else ids
    known = known_readers() if known is None else known
    for i in sorted(ids):
        if i in DRIVERS:
            return {"id": i, "name": DRIVERS[i][0]}
    for i in sorted(ids):
        if i in known:
            return {"id": i, "name": "Fingerprint reader"}
    for i in sorted(ids):
        maker = VENDORS.get(i.split(":")[0])
        if maker and i not in inputs:
            return {"id": i, "name": maker + " fingerprint reader", "unsupported": True}
    undriven = hwdb_readers()[1] if undriven is None else undriven
    for i in sorted(ids):
        if i in undriven:
            return {"id": i, "name": "Fingerprint reader", "unsupported": True}
    return None


def seen(reader, device):
    """The lists aren't the last word: a reader fprintd has works here (a
    driver from elsewhere: libfprint-tod's, python-validity), so it isn't
    "without a driver"."""
    if reader and device:
        return {k: v for k, v in reader.items() if k != "unsupported"}
    return reader


def installed(pkg):
    return bool(glob.glob(path(f"/var/lib/pacman/local/{pkg}-[0-9]*")))


def needs(reader):
    """(repo packages, AUR packages) still to install for this reader."""
    if reader is None or reader.get("unsupported"):
        return [], []
    aur = [p for p in DRIVERS.get(reader["id"], ("", []))[1] if not installed(p)]
    repo = [] if installed("fprintd") else ["fprintd"]
    if aur and repo:
        # (fprintd needs libfprint, which libfprint-tod provides: the AUR
        # helper installs them together, so the repo's libfprint never comes)
        return [], aur + repo
    return repo, aur


def pam_state():
    out = {}
    for where, names in PAM_FILES.items():
        on = False
        for n in names:
            try:
                with open(path(f"/etc/pam.d/{n}")) as f:
                    text = f.read()
                    on = on or MARK in text or OLD_MARK in text
            except OSError:
                pass
        out[where] = on
    return out


# ── fprintd (D-Bus) ──────────────────────────────────────────────────────
FP = "net.reactivated.Fprint"


class Fprint:
    def __init__(self):
        import gi
        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
        self.Gio, self.GLib = Gio, GLib
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)

    def call(self, path_, iface, method, sig=None, args=(), timeout=30000):
        params = self.GLib.Variant(sig, args) if sig else None
        # (fprintd may ask polkit, and polkit may want your password first:
        # allowed to ask, Tessera's password prompt shows; not allowed, it
        # answered "Not Authorized" at once and adding a finger never began.
        # 19 Nov: system1. The time for that prompt: 2 minutes)
        flags = self.Gio.DBusCallFlags.ALLOW_INTERACTIVE_AUTHORIZATION
        timeout = max(timeout, 120000) if method in ("Claim", "EnrollStart", "DeleteEnrolledFingers2", "DeleteEnrolledFinger") else timeout
        r = self.bus.call_sync(FP, path_, iface, method, params, None, flags, timeout, None)
        return r.unpack() if r is not None else ()

    def device(self):
        (dev,) = self.call("/net/reactivated/Fprint/Manager", FP + ".Manager", "GetDefaultDevice")
        return dev

    def get(self, dev, prop):
        (v,) = self.call(dev, "org.freedesktop.DBus.Properties", "Get", "(ss)", (FP + ".Device", prop))
        return v


def dbus_error(e):
    """fprintd's error name, short ("NoEnrolledPrints", "PermissionDenied"…)."""
    msg = getattr(e, "message", str(e))
    m = re.search(r"net\.reactivated\.Fprint\.Error\.(\w+)", msg)
    return m.group(1) if m else msg


def enrolled():
    """(fprintd has the reader, the fingers enrolled, what's wrong: status()'s "problem")"""
    try:
        fp = Fprint()
        dev = fp.device()
        (fingers,) = fp.call(dev, FP + ".Device", "ListEnrolledFingers", "(s)", ("",))
        return True, list(fingers), ""
    except Exception as e:  # noqa: BLE001
        why = dbus_error(e)
        if why == "NoEnrolledPrints":
            return True, [], ""
        return False, [], {"NoSuchDevice": "noDevice", "PermissionDenied": "notAllowed"}.get(why, "noAnswer")


def slow_start(run=subprocess.run):
    """systemd stopped fprintd before it finished starting: Broadcom's driver
    updates the reader's firmware then (about a minute), and some systems
    (CachyOS) give a service 15 s. tessera-root.py's "fprintd" fix gives it
    longer."""
    try:
        out = run(["systemctl", "show", "fprintd", "-p", "Result", "--value"], capture_output=True, text=True,
                  timeout=5).stdout
    except (OSError, subprocess.SubprocessError):
        return False
    return out.strip() == "timeout"


def status():
    reader = find_reader()
    repo, aur = needs(reader)
    fprintd = installed("fprintd") or bool(shutil.which("fprintd-list"))
    # (asking fprintd starts it: not while it can't finish starting, which
    # would break off the reader's firmware update once more)
    slow = fprintd and slow_start()
    device, fingers, problem = enrolled() if fprintd and not slow else (False, [], "")
    reader = seen(reader, device)
    return {"reader": reader, "fprintd": fprintd, "device": device, "packages": repo, "aur": aur,
            "slowStart": slow, "problem": problem,
            "enrolled": fingers, "pam": pam_state(), "gdm": os.path.exists(path("/usr/lib/pam.d/gdm-fingerprint")) or os.path.exists(path("/etc/pam.d/gdm-fingerprint"))}


def emit(obj):
    print(json.dumps(obj), flush=True)


def enroll(finger):
    if finger not in FINGERS:
        emit({"ok": False, "error": "unknown finger"})
        return 1
    try:
        fp = Fprint()
        dev = fp.device()
        fp.call(dev, FP + ".Device", "Claim", "(s)", ("",))
    except Exception as e:  # noqa: BLE001
        emit({"ok": False, "error": {"NoSuchDevice": "No fingerprint reader found.",
                                     "PermissionDenied": "Not allowed to use the reader from here.",
                                     "AlreadyInUse": "The reader is busy. Try again in a moment."}.get(dbus_error(e), dbus_error(e))})
        return 1
    loop = fp.GLib.MainLoop()
    state = {"count": 0, "end": None}
    try:
        stages = int(fp.get(dev, "num-enroll-stages"))
    except Exception:  # noqa: BLE001
        stages = 0
    emit({"stage": "claimed", "stages": stages})

    # (waiting for a touch: 60 s each; after the last one Dell's driver
    # stores the print in its chip, which can take minutes: 5 then. One
    # deadline for the whole thing ended long enrollments as "too long",
    # and the save showed nothing, as if hung; 20 Nov, system1)
    timer = {"id": 0}

    def deadline(secs):
        if timer["id"]:
            fp.GLib.source_remove(timer["id"])
        timer["id"] = fp.GLib.timeout_add_seconds(secs, lambda: (state.update(end="enroll-timeout"), loop.quit(), False)[2])

    def on_status(conn, sender, path_, iface, signal, params):
        result, done = params.unpack()
        if result == "enroll-stage-passed":
            state["count"] += 1
        emit({"result": result, "done": bool(done), "count": state["count"]})
        if done:
            state["end"] = result
            loop.quit()
        elif stages and state["count"] >= stages:
            emit({"stage": "saving"})
            deadline(300)
        else:
            deadline(60)
    sub = fp.bus.signal_subscribe(FP, FP + ".Device", "EnrollStatus", dev, None, fp.Gio.DBusSignalFlags.NONE, on_status)
    try:
        fp.call(dev, FP + ".Device", "EnrollStart", "(s)", (finger,))
        deadline(60)
        loop.run()
    except Exception as e:  # noqa: BLE001
        state["end"] = "error:" + dbus_error(e)
    finally:
        fp.bus.signal_unsubscribe(sub)
        for m in ("EnrollStop", "Release"):
            try:
                fp.call(dev, FP + ".Device", m)
            except Exception:  # noqa: BLE001
                pass
    end = state["end"]
    errors = {"enroll-failed": "That didn't work. Try again.",
              "enroll-data-full": "The reader is full: delete a fingerprint first.",
              "enroll-duplicate": "That finger is already added.",
              "enroll-disconnected": "The reader was disconnected.",
              "enroll-timeout": "The reader stopped answering. Try again."}
    emit({"ok": end == "enroll-completed", "error": "" if end == "enroll-completed" else errors.get(end, end or "")})
    return 0 if end == "enroll-completed" else 1


def delete(finger):
    try:
        fp = Fprint()
        dev = fp.device()
        fp.call(dev, FP + ".Device", "Claim", "(s)", ("",))
        try:
            if finger == "all":
                fp.call(dev, FP + ".Device", "DeleteEnrolledFingers2")
            else:
                fp.call(dev, FP + ".Device", "DeleteEnrolledFinger", "(s)", (finger,))
        finally:
            fp.call(dev, FP + ".Device", "Release")
    except Exception as e:  # noqa: BLE001
        return {"ok": False, "error": dbus_error(e)}
    return {"ok": True, "error": ""}


def fix():
    """tessera-root.py's "fprintd" fix: through the installed helper (no
    password), or, while that's older than this folder's, its script with
    the password."""
    import importlib.util
    here = os.path.dirname(os.path.abspath(__file__))
    spec = importlib.util.spec_from_file_location("tessera_root", os.path.join(here, "tessera-root.py"))
    root = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(root)
    helper = path("/usr/lib/tessera/tessera-root")
    if not os.access(helper, os.X_OK):
        helper = path(OLD.OLD_ROOT_HELPER)  # (until the root setup installs Tessera's)
    try:
        p = None
        if os.access(helper, os.X_OK):
            p = subprocess.run(["pkexec", helper, "fix", "fprintd"], capture_output=True, text=True, timeout=400)
            if p.returncode == root.REFUSED_EXIT:  # (an older helper without this fix)
                p = None
        if p is None:
            p = subprocess.run(["pkexec", "/bin/sh", "-c", root.FPRINTD_SCRIPT], capture_output=True, text=True,
                               timeout=400)
    except FileNotFoundError:
        return {"ok": False, "error": "pkexec (from polkit) is needed to ask for your password."}
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": "The reader took too long to start. Restart, then open this page again."}
    if p.returncode in (126, 127):
        return {"ok": False, "error": "Cancelled: no password was given."}
    if p.returncode != 0:
        return {"ok": False, "error": (p.stderr or p.stdout).strip()[:200] or "fprintd didn't start."}
    return {"ok": True, "error": ""}


def main(argv):
    if argv[:1] == ["status"]:
        print(json.dumps(status()))
        return 0
    if len(argv) == 2 and argv[0] == "enroll":
        return enroll(argv[1])
    if len(argv) == 2 and argv[0] == "delete":
        r = delete(argv[1])
        print(json.dumps(r))
        return 0 if r["ok"] else 1
    if argv == ["fix"]:
        r = fix()
        print(json.dumps(r))
        return 0 if r["ok"] else 1
    print(json.dumps({"ok": False, "error": "usage: fingerprint.py status | enroll FINGER | delete FINGER|all | fix"}))
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
