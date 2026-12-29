#!/usr/bin/env python3
"""What this computer has, and what the Tessera installer could set up for it.

  hardware.py plan             the plan, one item a line (tab-separated:
                               id, ticked 1/0, ask 1/0, locked 1/0, group,
                               title, why, packages, AUR packages)
  hardware.py plan --json      the same as JSON, with the detected facts
  hardware.py apply ID...      what install.sh does for the chosen items,
                               one a line: "pkg NAME" (pacman), "aur NAME"
                               (yay or paru), "svc NAME" (systemctl enable),
                               "scale OUTPUT SCALE" (Hyprland's monitor scale)
  --facts FILE                 (before the command) facts from a JSON file
                               instead of this computer's (tests)

Only reads: lspci, /sys, /proc and pacman's database; nothing here installs
or changes anything (install.sh does, after showing the plan). The plan
holds only what's missing and relevant: firmware and drivers for the
hardware found, what the installer builds for this machine (shown, always
done), and tuning. An NVIDIA driver is only ever installed when asked for by
name. The fingerprint reader, face unlock and energy modes are Tessera's
features (shell/assets/scripts/features.py: the installer's Features step).

Detection is pure functions over text (parse_lspci, parse_cpu, edid_size,
suggest_scale, plan): tests feed them fixtures. TESSERA_SYSTEM_ROOT moves /sys,
/proc and /var/lib/pacman somewhere else (tests).
"""
import glob
import importlib.util
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.realpath(__file__))
SCRIPTS = os.path.join(os.path.dirname(os.path.dirname(HERE)), "shell", "assets", "scripts")
ROOT = os.environ.get("TESSERA_SYSTEM_ROOT", "/")

GROUPS = ["Firmware & drivers", "Build for this machine", "Tuning"]
# PCI vendors
INTEL, AMD, NVIDIA, BROADCOM = "8086", "1002", "10de", "14e4"
# The cards Broadcom's own driver (wl) takes (wiki.debian.org/wl, version
# 6.30.223.271), without the BCM4313, 43224 and 43225: brcmsmac, in the
# kernel, drives those
BROADCOM_WL = {"4311", "4312", "4315", "4328", "4329", "432a", "432b", "432c", "432d", "4331", "4358", "4359", "4360", "4365",
               "43a0", "43b1"}
VENDOR_NAMES = {INTEL: "Intel", AMD: "AMD", NVIDIA: "NVIDIA", BROADCOM: "Broadcom"}
# Other power managers: power-profiles-daemon would fight them
POWER_MANAGERS = ("tlp", "auto-cpufreq", "tuned-ppd", "tuned")
# What else runs a network (install.sh's NET_UNITS)
NETWORK_UNITS = ("systemd-networkd", "dhcpcd", "dhcpcd@*", "iwd", "connman", "netctl@*", "netctl-auto@*", "netctl-ifplugd@*",
                 "wicked", "wpa_supplicant@*", "wpa_supplicant-nl80211@*", "wpa_supplicant-wired@*")


def path(p):
    return os.path.join(ROOT, p.lstrip("/"))


def load(name):
    """One of the shell's scripts (fingerprint.py, face.py) as a module: the
    installer asks them, rather than knowing readers and cameras twice."""
    spec = importlib.util.spec_from_file_location("tessera_" + name, os.path.join(SCRIPTS, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# ── Parsing ─────────────────────────────────────────────────────────────
DEV = re.compile(r"^(\S+) (.+?) \[([0-9a-f]{4})\]: (.*) \[([0-9a-f]{4}):([0-9a-f]{4})\](?: \(rev [0-9a-f]+\))?$")


def parse_lspci(text):
    """`lspci -nnk`: [{slot, cls (e.g. "0300"), kind, vendor, device, name,
    driver, modules}]"""
    out = []
    for line in text.splitlines():
        m = DEV.match(line)
        if m:
            out.append({"slot": m[1], "kind": m[2], "cls": m[3], "name": m[4], "vendor": m[5], "device": m[6],
                        "driver": "", "modules": []})
            continue
        if not out or not line.startswith(("\t", " ")):
            continue
        s = line.strip()
        if s.startswith("Kernel driver in use:"):
            out[-1]["driver"] = s.split(":", 1)[1].strip()
        elif s.startswith("Kernel modules:"):
            out[-1]["modules"] = [x.strip() for x in s.split(":", 1)[1].split(",") if x.strip()]
    return out


def parse_lsusb(text):
    """`lsusb`: the USB ids ("vvvv:pppp"), as fingerprint.find_reader takes them."""
    return {m[1].lower() for m in re.finditer(r"\bID ([0-9a-fA-F]{4}:[0-9a-fA-F]{4})\b", text)}


def parse_cpu(text):
    m = re.search(r"^vendor_id\s*:\s*(\S+)", text, re.M)
    return {"GenuineIntel": "intel", "AuthenticAMD": "amd"}.get(m[1] if m else "", "")


def edid_size(blob):
    """The screen's size from its EDID, in mm (bytes 21 and 22 are cm); None
    for projectors and EDIDs that leave it out."""
    if len(blob) < 23 or blob[:8] != b"\x00\xff\xff\xff\xff\xff\xff\x00":
        return None
    w, h = blob[21], blob[22]
    return (w * 10, h * 10) if w and h else None


# The shape of the screen given as its size, in mm: TVs and projectors do (the
# pairs GNOME's mutter knows, meta_monitor_has_aspect_as_size)
SHAPES = {(1600, 900), (1600, 1000), (160, 90), (160, 100)}
SCALES = (1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0)


def clean_scale(w, h, scale):
    """The nearest scale Hyprland takes for this mode: a 120th that leaves
    whole pixels both ways, looked for as it does (CMonitor::applyMonitorRule,
    src/output/Monitor.cpp; the shell's displays.rs clean_scale)."""
    whole = lambda s: s > 0 and (w / s).is_integer() and (h / s).is_integer()
    n = round(scale * 120)
    for i in range(90):
        for s in ((n + i) / 120, (n - i) / 120):
            if whole(s):
                return s
    return 1.0


def suggest_scale(px_w, mm_w, internal, px_h=0, mm_h=0):
    """A scale for a screen this sharp: a laptop's own screen is nearer the
    eyes (about 120 dpi feels like 1x) than a monitor on a desk (about 130).
    With both heights, by the diagonal (a panel mounted on its side may give
    its size the other way round), rounded to one Hyprland takes, and never
    so large that a window has no room (a handheld's 7" screen)."""
    if not px_w or not mm_w:
        return 1.0
    both = px_h and mm_h
    dpi = ((px_w ** 2 + px_h ** 2) / (mm_w ** 2 + mm_h ** 2)) ** 0.5 * 25.4 if both else px_w / (mm_w / 25.4)
    want = dpi / (120 if internal else 130)
    if want <= 1.12:
        return 1.0
    if not both:
        return min(SCALES, key=lambda s: abs(s - want))
    room = lambda s: max(px_w, px_h) / s >= 1024 and min(px_w, px_h) / s >= 576
    fit = [s for s in (clean_scale(px_w, px_h, s) for s in SCALES) if s == 1.0 or room(s)]
    return min(fit, key=lambda s: abs(s - want))


def packages_list(name):
    """An array of tools/packages.sh, read as text (one list for both)"""
    m = re.search(r"^" + name + r"=\(([^)]*)\)", read(os.path.join(os.path.dirname(HERE), "packages.sh")), re.M)
    return re.sub(r"#.*", "", m[1]).split() if m else []


def intel_packages(gpus):
    """The video driver and Vulkan for these Intel GPUs. intel-media-driver
    drives Broadwell (2014) and newer; the ones before have
    libva-intel-driver, and Vulkan from Ivy Bridge (2012) on"""
    old, none = set(packages_list("GPU_INTEL_OLD_IDS")), set(packages_list("GPU_INTEL_NONE_IDS"))
    out = []
    for d in gpus:
        if d["device"] in none:
            continue
        out.append("libva-intel-driver" if d["device"] in old else "intel-media-driver")
        # (Mesa's hasvk: Gen7 and 8. Not the 4500, Ironlake, Sandy Bridge)
        if d["device"] not in old or not d["device"].startswith(("2a", "2e", "00", "010", "011", "012")):
            out.append("vulkan-intel")
    return sorted(set(out))


def nvidia_open_drives(d):
    """NVIDIA's open kernel modules drive Turing (GTX 16xx, RTX 20xx) and
    newer: PCI device ids from 0x1e00 on"""
    try:
        return int(d.get("device") or "0", 16) >= 0x1E00
    except ValueError:
        return False


def kernel_headers(installed, kernels=None):
    """The headers of each installed kernel (what DKMS drivers build against).
    kernels: the packages that own the installed kernels (installed_kernels());
    without them, guessed from the package names (which also takes module
    packages such as linux-cachyos-nvidia-open for kernels)."""
    if kernels:
        return sorted({k + "-headers" for k in kernels if not installed or k in installed})
    kernels = [p for p in installed if re.fullmatch(r"linux(-[a-z0-9]+)*", p)
               and not p.endswith(("-headers", "-docs", "-api-headers", "-firmware", "-tools"))
               and not p.startswith("linux-firmware")]
    return sorted(k + "-headers" for k in kernels)


SCALE_MARK = "-- Written by the Tessera installer"


def monitors_set(f):
    """Settings → Displays has saved the displays (monitors.lua is its): not
    when the file is the one the installer wrote for the scales (install.sh's
    write_scale, one line a screen)"""
    try:
        with open(f) as fh:
            return not fh.readline().startswith(SCALE_MARK)
    except FileNotFoundError:
        return False
    except OSError:
        return True


def installed_kernels():
    """The package of each installed kernel: /usr/lib/modules/*/pkgbase names it."""
    out = set()
    for f in glob.glob(path("/usr/lib/modules/*/pkgbase")):
        name = read(f).strip()
        if re.fullmatch(r"linux[a-z0-9._+-]*", name):
            out.add(name)
    return sorted(out)


# ── The plan ────────────────────────────────────────────────────────────
def item(id, group, title, why, packages=(), aur=(), services=(), ticked=True, ask=False, locked=False):
    return {"id": id, "group": group, "title": title, "why": why, "packages": list(packages), "aur": list(aur),
            "services": list(services), "ticked": ticked, "ask": ask, "locked": locked}


def plan(f):
    """The items for these facts (collect()'s): only what's missing."""
    have = set(f.get("installed", ()))
    miss = lambda pkgs: [p for p in pkgs if p not in have]
    pci = f.get("pci", [])
    out = []
    G = GROUPS

    # Firmware
    whole = not any(p == "linux-firmware" or p.startswith("linux-firmware-") and p != "linux-firmware-whence" for p in have)
    if whole:
        out.append(item("firmware", G[0], "Linux firmware", "Wi-Fi, Bluetooth and graphics chips load their firmware from it",
                        ["linux-firmware"]))
    # (Arch split it by maker in 2025: some can be left out, and Marvell's is
    # never brought by linux-firmware itself)
    for c in f.get("wifi", []):
        if c.get("firmwareMissing") and not (whole and c["firmware"] != "linux-firmware-marvell") \
                and "firmware-wifi" not in {i["id"] for i in out}:
            out.append(item("firmware-wifi", G[0], "Wi-Fi firmware", "The Wi-Fi chip (" + c["id"] + ") can't start without it", [c["firmware"]]))
    if f.get("wifi_cd") and miss(["usb_modeswitch"]):
        out.append(item("usb-modeswitch", G[0], "USB Wi-Fi stick",
                        "It shows up as a disc with its Windows driver on it; usb_modeswitch turns it into a Wi-Fi adapter when it's plugged in",
                        miss(["usb_modeswitch"])))
    if f.get("wwan") and miss(["modemmanager"]):
        out.append(item("modem", G[0], "Mobile broadband", "This computer has a mobile modem; NetworkManager connects it through ModemManager. "
                        "Only if you use a SIM card in it", ["modemmanager"], services=["ModemManager"], ticked=False))
    audio = [d for d in pci if d["cls"] in ("0401", "0403", "0480") and d["vendor"] == INTEL]
    # (the kernel gives the card to snd_hda_intel when it has no need of SOF:
    # sound/hda/intel-dsp-config.c)
    sof = [d for d in audio if d["driver"].startswith("sof") or not d["driver"] and any(m.startswith("snd_sof") for m in d["modules"])]
    if sof and miss(["sof-firmware", "alsa-ucm-conf"]):
        out.append(item("sof", G[0], "Sound firmware (SOF)",
                        "This laptop's sound (" + sof[0]["name"] + ") needs Sound Open Firmware, or the speakers and mic stay silent",
                        miss(["sof-firmware", "alsa-ucm-conf"])))
    # AMD's sound coprocessor (ACP) with SOF: its firmware is in linux-firmware's AMD part
    if any(d["driver"].startswith("snd_sof_amd") for d in pci) and "linux-firmware-amd" not in have \
            and any(p.startswith("linux-firmware-") and p != "linux-firmware-whence" for p in have):
        out.append(item("firmware-sound", G[0], "Sound firmware (AMD)",
                        "This laptop's sound chip needs it, or the speakers and mic stay silent", ["linux-firmware-amd"]))
    headers = kernel_headers(have, f.get("kernels"))
    wifi = [d for d in pci if d["cls"] == "0280"]
    for d in wifi:
        # (no driver of its own in the kernel, bcma being only its bus: the
        # usual BCM43xx laptop shows bcma-pci-bridge bound and no Wi-Fi;
        # audit #185. But so does one that works: brcmsmac and b43 hang off
        # that bus, and wl turns them off; 29 Dec: "radio", one that works)
        if d["vendor"] == BROADCOM and d["device"] in BROADCOM_WL and not d.get("radio") \
                and d["driver"] in ("", "bcma-pci-bridge", "b43-pci-bridge") and not have & {"broadcom-wl", "broadcom-wl-dkms"}:
            # Asked, never by default: it changes which driver has the card
            out.append(item("broadcom-wl", G[0], "Broadcom Wi-Fi driver",
                            d["name"] + " isn't working with the drivers here; Broadcom's own (wl) can drive it. "
                            "It replaces the ones that come with Linux", miss(["broadcom-wl-dkms"] + headers), ticked=False, ask=True))
            break

    # Graphics: video decoding and Vulkan for each GPU
    # (one handed to a virtual machine isn't this desktop's)
    gpus = [d for d in pci if d["cls"] in ("0300", "0302", "0380") and d["driver"] not in ("vfio-pci", "pci-stub")]
    intel = miss(intel_packages([d for d in gpus if d["vendor"] == INTEL]))
    if intel:
        vulkan = "vulkan-intel" in intel
        video = any(p != "vulkan-intel" for p in intel)
        out.append(item("gpu-intel", G[0], "Intel graphics: " + " and ".join((["video decoding"] if video else []) + (["Vulkan"] if vulkan else [])),
                        ", ".join((["Smooth video playback and recording on the GPU (VA-API)"] if video else [])
                                  + (["Vulkan for apps and games"] if vulkan else [])), intel))
    # (not for a card on the older radeon driver: Mesa's Vulkan needs amdgpu)
    if any(d["vendor"] == AMD and d["driver"] != "radeon" for d in gpus) and miss(["vulkan-radeon"]):
        out.append(item("gpu-amd", G[0], "AMD graphics: Vulkan", "Vulkan for apps and games (video decoding is in mesa)",
                        miss(["vulkan-radeon"])))
    nv = [d for d in gpus if d["vendor"] == NVIDIA]
    # (libva-vdpau-driver can't be installed next to it: pacman would stop)
    nvva = [] if "libva-vdpau-driver" in have else ["libva-nvidia-driver"]
    if nv:
        if any(d["driver"] == "nvidia" for d in nv):
            if miss(nvva) and miss(["libva-nvidia-driver"]):
                out.append(item("gpu-nvidia-video", G[0], "NVIDIA: video decoding",
                                "Video playback on the GPU through NVIDIA's driver (VA-API)", miss(["libva-nvidia-driver"])))
        elif nvidia_open_drives(nv[0]):
            # Never by default: a driver change is the one thing that can
            # leave a desktop without a picture
            now = " runs on nouveau now" if nv[0]["driver"] == "nouveau" else " has no driver loaded now"
            out.append(item("gpu-nvidia", G[0], "NVIDIA driver (open kernel modules)",
                            nv[0]["name"] + now + "; NVIDIA's driver is faster and needed for many games. Changes how the screen is driven: only if you want it",
                            miss(["nvidia-open-dkms", "nvidia-utils"] + nvva + headers), ticked=False, ask=True))
        # (an older card: NVIDIA's open modules refuse it, and nvidia-utils
        # turns nouveau off: no picture. Nothing offered; audit #76)

    # What the installer builds here (always, in its Building step)
    # (the glass plugin is one of the features: features.py)
    out.append(item("build-native", G[1], "Native helpers for this Qt",
                    "Faster glass sync and requests than the fall-backs, built for the Qt installed here; "
                    "and tessera-events, one process that follows the system for the shell", locked=True))
    out.append(item("build-shaders", G[1], "Shaders", "Compiled once for this machine's Qt", locked=True))

    # Tuning
    laptop = f.get("laptop", False)
    pm = f.get("power_manager", "")
    if laptop and f.get("cpu") == "intel" and "thermald" not in have and not pm:
        out.append(item("thermald", G[2], "Intel thermal daemon",
                        "Keeps an Intel laptop cooler and quieter under load, before it has to slow down",
                        ["thermald"], services=["thermald"], ticked=False))
    # (only before Settings → Displays has its own: that's yours to change)
    for s in [] if f.get("monitors_set") else f.get("screens", []):
        if s.get("scale", 1.0) > 1.0:
            i = item("scale-" + s["name"], G[2], "Display scale {:g} for {}".format(round(s["scale"], 2), s["name"]),
                     "{}×{} on a {:.1f}\" screen: text and controls at a comfortable size (Settings → Displays changes it)".format(
                         s["width"], s["height"], s["inches"]))
            i["scale"] = s["scale"]
            out.append(i)
    return out


def apply_lines(items, ids):
    """What install.sh does for the chosen items (only those)."""
    out = []
    for i in items:
        if i["id"] not in ids or i["locked"]:
            continue
        out += ["pkg " + p for p in i["packages"]]
        out += ["aur " + p for p in i["aur"]]
        out += ["svc " + s for s in i["services"]]
        if "scale" in i:
            out.append("scale {} {:g}".format(i["id"][len("scale-"):], i["scale"]))
    return out


# ── This computer ───────────────────────────────────────────────────────
def read(p, binary=False):
    """A file, by its path as found (already under TESSERA_SYSTEM_ROOT)."""
    try:
        with open(p, "rb" if binary else "r") as f:
            return f.read()
    except OSError:
        return b"" if binary else ""


def installed_packages():
    return sorted({re.sub(r"-[^-]+-[^-]+$", "", os.path.basename(d)) for d in glob.glob(path("/var/lib/pacman/local/*-*-*"))})


def sysfs_pci():
    """The PCI devices, from /sys: the same fields as parse_lspci (no names)."""
    out = []
    radios = [os.path.realpath(r) for r in glob.glob(path("/sys/class/ieee80211/*/device"))]
    for d in sorted(glob.glob(path("/sys/bus/pci/devices/*"))):
        cls = read(os.path.join(d, "class")).strip()
        vendor = read(os.path.join(d, "vendor")).strip().lower().removeprefix("0x")
        device = read(os.path.join(d, "device")).strip().lower().removeprefix("0x")
        if not cls or not vendor:
            continue
        drv = os.path.join(d, "driver")
        out.append({"slot": os.path.basename(d), "kind": "", "cls": cls.lower().removeprefix("0x")[:4],
                    "vendor": vendor, "device": device,
                    "name": "{} device {}:{}".format(VENDOR_NAMES.get(vendor, "PCI"), vendor, device),
                    "driver": os.path.basename(os.readlink(drv)) if os.path.islink(drv) else "", "modules": []})
        real = os.path.realpath(d)
        if any(r == real or r.startswith(real + "/") for r in radios):
            out[-1]["radio"] = True  # (Wi-Fi works through it, whatever drives it)
    return out


def screens():
    out = []
    for d in sorted(glob.glob(path("/sys/class/drm/card*-*"))):
        if read(os.path.join(d, "status")).strip() != "connected":
            continue
        name = os.path.basename(d).split("-", 1)[1]
        # (none, or a made-up one: listed with no scale suggested. Hyprland's
        # own pick is put right by the shell's display-scale.lua)
        size = edid_size(read(os.path.join(d, "edid"), binary=True))
        if size in SHAPES:
            size = None
        mode = read(os.path.join(d, "modes")).split("\n", 1)[0]
        m = re.match(r"(\d+)x(\d+)", mode)
        if not m:
            continue
        w, h = int(m[1]), int(m[2])
        internal = name.startswith(("eDP", "LVDS", "DSI"))
        out.append({"name": name, "width": w, "height": h, "mm": size, "internal": internal,
                    "inches": (size[0] ** 2 + size[1] ** 2) ** 0.5 / 25.4 if size else 0,
                    "scale": suggest_scale(w, size[0], internal, h, size[1]) if size else 1.0})
    return out


def collect(run=subprocess.run):
    have = installed_packages()
    pci = sysfs_pci()
    # lspci's names, and the modules that could drive each device (pciutils
    # isn't one of Tessera's packages: without it, sysfs alone)
    if ROOT == "/":
        try:
            named = {d["slot"]: d for d in parse_lspci(run(["lspci", "-nnk"], capture_output=True, text=True, timeout=10).stdout)}
        except (OSError, subprocess.SubprocessError):
            named = {}
        for d in pci:
            n = named.get(d["slot"].split(":", 1)[1]) or named.get(d["slot"])
            if n:
                d.update(name=n["name"], kind=n["kind"], modules=n["modules"])
    supplies = glob.glob(path("/sys/class/power_supply/*/type"))
    # A laptop: a battery of its own (not a mouse's: those are "scope Device"), or a lid
    laptop = any(read(t).strip() == "Battery" and read(os.path.join(os.path.dirname(t), "scope")).strip() != "Device"
                 for t in supplies) or bool(glob.glob(path("/proc/acpi/button/lid/*")))
    fp = None
    try:
        fpm = load("fingerprint")
        reader = fpm.find_reader()
        if reader:
            repo, aur = fpm.needs(reader)
            fp = dict(reader, repo=repo, aur=aur)
    except Exception:  # (an older shell's script: no reader shown, nothing breaks)
        fp = None
    try:
        wh = load("wifi-hardware")
        net = {"wifi": wh.chips(set(have)), "wwan": wh.modem(), "wifi_cd": wh.cd_mode()}
    except Exception:  # (an older shell's scripts, as above)
        net = {}
    try:
        cam = load("face").ir_camera()
    except Exception:
        cam = None
    # What else runs the network when NetworkManager doesn't (the installer
    # asks before switching), and the login manager in use
    def active(unit):
        try:
            return run(["systemctl", "is-active", "--quiet", unit], timeout=5).returncode == 0
        except (OSError, subprocess.SubprocessError):
            return False
    network = ""
    if ROOT == "/" and not active("NetworkManager"):
        network = next((u.split("@")[0] for u in NETWORK_UNITS if active(u)), "")
    try:
        dm = os.path.basename(os.readlink(path("/etc/systemd/system/display-manager.service"))).removesuffix(".service")
    except OSError:
        # (ly has no such link: ly@tty2.service, turned on for a console)
        on = sorted(glob.glob(path("/etc/systemd/system/*.wants/ly@*.service")))
        dm = os.path.basename(on[0]).removesuffix(".service") if on else ""
    hv = ""
    m = re.search(r"/hyprland-([0-9.]+)", " ".join(glob.glob(path("/var/lib/pacman/local/hyprland-[0-9]*"))))
    if m:
        hv = m[1].rstrip(".")
    return {
        "cpu": parse_cpu(read(path("/proc/cpuinfo"))),
        "pci": pci,
        "laptop": laptop,
        "installed": have,
        "kernels": installed_kernels(),
        "power_manager": next((p for p in POWER_MANAGERS if p in have), ""),
        "fingerprint": fp,
        "ir_camera": cam,
        "screens": screens(),
        "monitors_set": monitors_set(os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"),
                                                  "tessera", "monitors.lua")),
        "hyprland": hv,
        "pulseaudio": "pulseaudio" in have,
        "network": network,
        **net,
        "display_manager": "" if dm == "greetd" else dm,
    }


def main(argv):
    facts = None
    if argv[:1] == ["--facts"] and len(argv) > 1:
        with open(argv[1]) as f:
            facts = json.load(f)
        argv = argv[2:]
    if not argv or argv[0] not in ("plan", "apply"):
        print(__doc__, file=sys.stderr)
        return 2
    facts = collect() if facts is None else facts
    items = plan(facts)
    if argv[0] == "apply":
        for line in apply_lines(items, set(argv[1:])):
            print(line)
        return 0
    if argv[1:] == ["--json"]:
        print(json.dumps({"facts": {k: v for k, v in facts.items() if k != "installed"}, "groups": GROUPS, "items": items}, indent=1))
        return 0
    for i in items:
        print("\t".join([i["id"], "1" if i["ticked"] else "0", "1" if i["ask"] else "0", "1" if i["locked"] else "0",
                         i["group"], i["title"], i["why"], " ".join(i["packages"]), " ".join(i["aur"])]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
