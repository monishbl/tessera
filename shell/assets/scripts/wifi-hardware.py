#!/usr/bin/env python3
"""This computer's Wi-Fi chips, on any bus (PCI, USB, SDIO, platform), and the
ones that haven't started.

  wifi-hardware.py status   JSON: {"chips": [{"bus", "id" ("0bda:b812", as
                            lspci and lsusb write it), "module" (the kernel's
                            driver for it), "driver" (what has it now, ""
                            nothing), "working" (it has a radio in the
                            kernel), "firmware" (the package its firmware is
                            in), "firmwareMissing": bool}],
                            "modem": bool (a mobile broadband modem),
                            "cdMode": "0bda:1a2b" | "" (a USB Wi-Fi stick still
                            showing the disc its Windows driver is on)}

A chip is known by the kernel's own list (modules.alias: which driver takes
which device; modules.dep: which drivers are Wi-Fi ones), so there's no list
of adapters here to fall behind. Working: a radio (/sys/class/ieee80211) sits
under the device. A chip whose firmware isn't installed has a driver and no
radio.

Reads /sys and the kernel's module lists only: nothing is scanned, loaded,
unblocked or switched. TESSERA_SYSTEM_ROOT moves them somewhere else (tests).
Used by the installer (tools/installer/hardware.py) and System health.
"""
import fnmatch
import glob
import json
import os
import re
import sys

ROOT = os.environ.get("TESSERA_SYSTEM_ROOT", "/")
# (bcma, ssb: Broadcom's older cards, whose PCI device only carries that bus)
BUSES = ("pci", "usb", "sdio", "bcma", "ssb", "platform")
# The driver's folder under drivers/net/wireless → the package with its
# firmware (Arch split linux-firmware in 2025: linux-firmware brings all of
# these except Marvell's, which is optional)
FIRMWARE = {"intel": "linux-firmware-intel", "ath": "linux-firmware-atheros", "realtek": "linux-firmware-realtek",
            "mediatek": "linux-firmware-mediatek", "ralink": "linux-firmware-mediatek", "broadcom": "linux-firmware-broadcom",
            "marvell": "linux-firmware-marvell", "ti": "linux-firmware-ti", "rsi": "linux-firmware-other"}
# (b43's firmware may not be passed on, so no linux-firmware package has it)
NO_PACKAGE = {"b43", "b43legacy"}
# What makes a mobile broadband modem's interface
MODEM_DRIVERS = {"cdc_mbim", "qmi_wwan", "huawei_cdc_ncm", "iosm", "mtk_t7xx", "sierra_net", "hso"}
# Realtek's USB Wi-Fi sticks before usb_modeswitch turns them over (the
# kernel's usb-storage leaves these two alone for it, by the same ids)
CD_MODE = ("0bda:1a2b", "0bda:a192")


def path(p):
    return os.path.join(ROOT, p.lstrip("/"))


def read(p):
    try:
        with open(p, errors="replace") as f:
            return f.read().strip()
    except OSError:
        return ""


def modules_dir():
    """The running kernel's modules (after an update they can be gone until a
    restart: the newest kernel's then, whose drivers are the same ones)."""
    running = path("/usr/lib/modules/" + os.uname().release)
    if os.path.exists(os.path.join(running, "modules.alias")):
        return running
    found = [os.path.dirname(p) for p in glob.glob(path("/usr/lib/modules/*/modules.alias"))]
    return max(found, key=os.path.getmtime, default="")


def wifi_modules(dep):
    """modules.dep's Wi-Fi drivers: {module: its folder ("realtek")}"""
    out = {}
    for m in re.finditer(r"^\S*drivers/net/wireless/([^/:]+)/(?:[^:\s]*/)?([^/:\s]+?)\.ko[^:\s]*:", dep, re.M):
        if m[1] != "virtual":  # (mac80211_hwsim: a made-up radio)
            out[m[2].replace("-", "_")] = m[1]
    return out


def wifi_aliases(alias, modules):
    """modules.alias, only the Wi-Fi drivers': [(pattern, its text before the
    first wildcard, module)]"""
    out = []
    for line in alias.splitlines():
        f = line.split()
        if len(f) == 3 and f[0] == "alias" and f[2] in modules:
            out.append((f[1], re.split(r"[*?\[]", f[1], maxsplit=1)[0], f[2]))
    return out


def driver_for(modalias, aliases):
    return next((m for pat, start, m in aliases if modalias.startswith(start) and fnmatch.fnmatchcase(modalias, pat)), "")


def installed_packages():
    return {re.sub(r"-[^-]+-[^-]+$", "", os.path.basename(d)) for d in glob.glob(path("/var/lib/pacman/local/*-*-*"))}


def firmware_missing(package, have):
    """Whether `package` (one of the split ones) is what this system lacks:
    not when linux-firmware is still the one whole package it used to be."""
    if not package or package in have:
        return False
    split = [p for p in have if p.startswith("linux-firmware-") and p != "linux-firmware-whence"]
    whole = any(p in have for p in ("linux-firmware-git", "linux-firmware-uncompressed")) or ("linux-firmware" in have and not split)
    return not whole


def device_id(dev, modalias):
    """"14e4:43a0", from the device's modalias (a bcma or ssb core: the PCI
    device's that carries it); its name when it has no such id"""
    if modalias.startswith(("bcma:", "ssb:")):
        modalias = read(os.path.join(os.path.dirname(dev), "modalias"))
    m = re.match(r"(?:pci:v0000(\w{4})d0000(\w{4})|usb:v(\w{4})p(\w{4})|sdio:c\w\wv(\w{4})d(\w{4}))", modalias)
    if not m:
        return os.path.basename(dev)
    a = [x for x in m.groups() if x]
    return f"{a[0]}:{a[1]}".lower()


def chips(have=None):
    mods = modules_dir()
    if not mods:
        return []
    modules = wifi_modules(read(os.path.join(mods, "modules.dep")))
    aliases = wifi_aliases(read(os.path.join(mods, "modules.alias")), modules)
    have = installed_packages() if have is None else have
    radios = [os.path.realpath(d) for d in glob.glob(path("/sys/class/ieee80211/*/device"))]
    out, seen = [], set()
    for bus in BUSES:
        for d in sorted(glob.glob(path(f"/sys/bus/{bus}/devices/*"))):
            alias = read(os.path.join(d, "modalias"))
            module = driver_for(alias, aliases) if alias else ""
            real = os.path.realpath(d)
            if not module:
                continue
            whole = os.path.dirname(real) if bus == "usb" and ":" in os.path.basename(real) else real
            if whole in seen:  # (a USB stick's several interfaces are one chip)
                continue
            seen.add(whole)
            folder = modules[module]
            package = "" if module in NO_PACKAGE else FIRMWARE.get(folder, "")
            driver = os.path.realpath(os.path.join(d, "driver")) if os.path.exists(os.path.join(d, "driver")) else ""
            if os.path.basename(driver) == "vfio-pci":
                continue  # (given to a virtual machine on purpose)
            out.append({"bus": bus, "id": device_id(real, alias), "module": module, "driver": os.path.basename(driver),
                        "working": any(r == whole or r.startswith(whole + "/") for r in radios),
                        "firmware": package, "firmwareMissing": firmware_missing(package, have)})
    return out


def modem():
    """A mobile broadband modem: the kernel's WWAN class, or a network
    interface one of its drivers made"""
    if glob.glob(path("/sys/class/wwan/*")):
        return True
    return any(os.path.basename(os.path.realpath(d)) in MODEM_DRIVERS for d in glob.glob(path("/sys/class/net/*/device/driver")))


def cd_mode():
    for d in glob.glob(path("/sys/bus/usb/devices/*")):
        i = f"{read(os.path.join(d, 'idVendor'))}:{read(os.path.join(d, 'idProduct'))}".lower()
        if i in CD_MODE:
            return i
    return ""


def status():
    return {"chips": chips(), "modem": modem(), "cdMode": cd_mode()}


if __name__ == "__main__":
    if sys.argv[1:] == ["status"]:
        print(json.dumps(status()))
        sys.exit(0)
    print(json.dumps({"error": "usage: wifi-hardware.py status"}))
    sys.exit(2)
