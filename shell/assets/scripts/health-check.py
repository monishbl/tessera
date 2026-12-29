#!/usr/bin/env python3
"""System health for Tessera (Settings → About → System health).

Each check asks the service itself, not whether its package is installed:
PipeWire answers pw-cli (and its PulseAudio part pactl), NetworkManager reports itself running, Avahi gives
its version, the glass plugin answers a ping. They run side by side, each
given 2 s and all of them 3 s, so a hung daemon shows up as "didn't answer"
instead of holding the page.

  health-check.py [--shell-pid N] [--polkit yes|no|off] [--google]
        every check, as JSON: [{id, name, group, status, detail, fix, canFix,
        page, target, steps}]: every warn and fail has a remedy, at least
        one of: a fix the page runs (canFix), the Settings page where that
        setting lives (page, and the part of it to show: target; ids from
        native/tessera-ui/surfaces/settings/src/map.rs), numbered steps
        status: ok | warn (works, but something's off) | fail | off (turned
        off on purpose, or not used)
  health-check.py text [same options]
        the same as plain text, scrubbed like a bug report (for Copy report)
  health-check.py fix <id>
        the fix for a check, if it has one, from a fixed list (nothing
        free-form ever runs): restarting a user service runs directly;
        starting a system service runs as root through pkexec, only after
        the page showed the exact command and the person pressed the button
        for it: through Tessera's root helper (/usr/lib/tessera/tessera-root fix
        <id>, no password) once an update installed it, and until then the
        command itself, after the password in Tessera's own dialog.

Nothing runs until the page asks: there's no background polling.
"""
import argparse
import concurrent.futures
import contextlib
import functools
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time


def app_dir(base):
    """Tessera's folder under base."""
    return os.path.join(base, "tessera")

HERE = os.path.dirname(os.path.realpath(__file__))  # (the real folder, from the Material look's links too)
SHELL = os.path.dirname(os.path.dirname(HERE))
REPO = os.path.dirname(SHELL)
EACH = 2.0   # seconds a check may take
TOTAL = 3.0  # seconds for all of them together
PLUGIN_VERSION = 5  # what `hyprctl tessera-glass ping` answers when current

GROUPS = ("Sound", "Network & sharing", "Power", "Desktop", "Tessera itself")

# The Quickshell the idle timers' lock command reaches the shell through
# (launch-shell.sh's: Tessera's own build when there is one)
_OWN_QS = os.path.expanduser("~/.local/share/tessera/quickshell/bin/qs")
QS_BIN = _OWN_QS if os.access(_OWN_QS, os.X_OK) else "qs"

# The fixes this script will run, and nothing else: user services directly,
# root ones (ROOT_FIXES, below) through pkexec. The firewall's: sharing's
# ports asked for again, as they were last (sharing-check.py, which asks the
# root helper's fixed sharing-ports job)
FIXES = {
    "pipewire": ["systemctl", "--user", "restart", "pipewire", "pipewire-pulse", "wireplumber"],
    "wireplumber": ["systemctl", "--user", "restart", "wireplumber"],
    "portal": ["systemctl", "--user", "restart", "xdg-desktop-portal", "xdg-desktop-portal-hyprland"],
    "firewall": [sys.executable, "-I", os.path.join(HERE, "sharing-check.py"), "ports", "again"],
    # (the session's own programs started again as the session starts them,
    # on their own (setsid), and only when none runs: never a second one)
    "hypridle": ["sh", "-c", 'pgrep -u "$(id -u)" -x hypridle >/dev/null || setsid -f "$0" "$1" </dev/null >/dev/null 2>&1',
                 os.path.join(HERE, "start-idle.sh"), QS_BIN],
    # (this sh's own command line holds these words too: written so that the
    # pattern doesn't find it, or it never started anything; 24 Dec)
    "clipboard": ["sh", "-c", 'pgrep -u "$(id -u)" -f "[w]l-paste --watch cliphist" >/dev/null || '
                  'setsid -f "$0" </dev/null >/dev/null 2>&1', os.path.join(HERE, "clipboard-watch.sh")],
    # (what the shell does as it starts: only groups whose wrapper is gone, by their records)
    "watchers": [sys.executable, "-I", os.path.join(HERE, "process-identity.py"), "reap"],
    # (the native helpers' own build, in the folder the check looks in)
    "native": ["bash", os.path.join(SHELL, "native", "build.sh")],
}
# Fixes that take longer than a restart (a build), in seconds
FIX_TIMEOUT = {"native": 600}
# Sharing's own checks (firewall, Bluetooth pairing prompts), and the root
# fixes: the fixed list in the root helper (tessera-root.py)
_spec = importlib.util.spec_from_file_location("sharing_check", os.path.join(HERE, "sharing-check.py"))
sharing = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sharing)
_spec = importlib.util.spec_from_file_location("main_key", os.path.join(HERE, "main_key.py"))
main_key = importlib.util.module_from_spec(_spec)
try:
    _spec.loader.exec_module(main_key)
except (OSError, SyntaxError):  # (the checks matter more than the key's name)
    main_key.restart_keys = lambda: "Super+Ctrl+Escape"
ROOT_FIXES = sharing.tessera_root.FIXES
SHOWN = {"btpairing": sharing.PAIRING_SHOWN, "networkmanager": sharing.tessera_root.NETWORK_SHOWN,
         "wifidaemons": sharing.tessera_root.WIFI_SHOWN}  # (what the page shows for these)
# Root fixes that always ask for the password (their polkit action is
# auth_admin, not the fixed passwordless `fix`): the login rescue's Restore,
# Settings → Health → Login screen's "Restore the login screen" (audit #805:
# only when you press it; nothing switches back by itself)
PASSWORD_FIXES = {"loginrestore": [sharing.HELPER, "rescue", "undo"],
                  # (a tessera-ui built here, approved once for the login
                  # screen in root's own list: audit #802)
                  "loginui": [sharing.HELPER, "login-ui-trust"]}
FIX_LABELS = {"loginrestore": "Restore the login screen", "loginui": "Use it at the login screen"}
SYSTEM = os.environ.get("TESSERA_SYSTEM_ROOT", "/")  # where /usr is looked for (tests)

_local = threading.local() # per check: whether something it asked hung


# (commands whose output is read: untranslated words, "." decimals, UTF-8 names)
PLAIN_ENV = {**{k: v for k, v in os.environ.items() if k != "LANGUAGE"}, "LC_ALL": "C.UTF-8"}


def run(cmd, timeout=EACH):
    """(exit code, stdout) of a command; (None, why) if it couldn't run."""
    try:
        # (read, so in one language: nmcli's "running", pactl's "Server Name")
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, env=PLAIN_ENV)
        return p.returncode, (p.stdout or "") + ("" if p.stdout else p.stderr or "")
    except FileNotFoundError:
        return None, "not installed"
    except subprocess.TimeoutExpired:
        _local.hung = True
        return None, "didn't answer in time"
    except OSError as e:
        return None, str(e)


def result(id, name, group, status, detail="", fix="", page="", target="", steps=()):
    """One check's row. page/target: the Settings page where its setting
    lives (and the part of it to show); steps: what to do by hand, in order"""
    broken = status in ("fail", "warn")
    asks = broken and id in PASSWORD_FIXES
    root = broken and (id in ROOT_FIXES or asks)
    return {"id": id, "name": name, "group": group, "status": status, "detail": detail, "fix": fix,
            "page": page, "target": target, "steps": list(steps),
            "canFix": broken and (id in FIXES or root), "fixRoot": root,
            # a root fix asks for the password (no root helper installed yet,
            # or one that always does)
            "fixPassword": asks or (root and not sharing.helper_installed()),
            # what the button will run, shown before a root fix is confirmed
            "fixCommand": ("pkexec " + " ".join(PASSWORD_FIXES[id])) if asks else
                          (SHOWN.get(id) or " ".join(ROOT_FIXES[id])) if root else "",
            # the button's own words, where "Fix" isn't what it does
            "fixLabel": FIX_LABELS.get(id, "") if broken else ""}


def no_fix(r):
    """r without its Fix button (a fix that can't help here)"""
    r.update(canFix=False, fixRoot=False, fixPassword=False, fixCommand="")
    return r


TERMINAL = "In a terminal, run: "
RESTART = "Restart Tessera: " + main_key.restart_keys()
# (Health's list of programs doing Tessera's jobs twice: conflicts.py)
ALSO_RUNNING = "Health's “Also running” list"


def bus_value(out):
    """The value from `busctl get-property` output: `s "x"` → x, `b true` → True."""
    out = out.strip()
    m = re.match(r'^[a-z]+\s+(.*)$', out)
    v = m.group(1) if m else out
    if v in ("true", "false"):
        return v == "true"
    return v.strip('"')


# ── Sound ───────────────────────────────────────────────────────────────

def check_pipewire(_):
    # PipeWire itself first: without pipewire-pulse (apps that speak
    # PulseAudio, pactl) it still plays sound, so that's a warning, not a failure
    code, out = run(["pw-cli", "info", "0"])
    if code == 0 and "PipeWire:Interface:Core" in out:
        version = re.search(r'^\W*version:\s*"([^"]+)"', out, re.M)
        name = f"PipeWire {version.group(1)}" if version else "PipeWire"
        pcode, pout = run(["pactl", "info"])
        if pcode == 0 and "Server" in pout:
            return result("pipewire", "PipeWire", "Sound", "ok", name)
        return result("pipewire", "PipeWire", "Sound", "warn",
                      f"{name} runs, but its PulseAudio part (pipewire-pulse) doesn't answer: most apps and the volume controls use it",
                      "systemctl --user restart pipewire pipewire-pulse wireplumber (sudo pacman -S pipewire-pulse if it's missing)",
                      page="sound", steps=["Press Fix: it restarts PipeWire, its PulseAudio part and WirePlumber",
                                           "If it still says this: " + TERMINAL + "sudo pacman -S pipewire-pulse",
                                           "Log out and in again"])
    code, out = run(["pactl", "info"])
    if code == 0 and "Server" in out:
        name = re.search(r"Server Name: (.*)", out)
        return result("pipewire", "PipeWire", "Sound", "ok", name.group(1).strip() if name else "Running")
    return result("pipewire", "PipeWire", "Sound", "fail", f"Sound server not answering ({out.strip()[:80]})",
                  "systemctl --user restart pipewire pipewire-pulse wireplumber", page="sound")


def check_wireplumber(_):
    code, out = run(["systemctl", "--user", "is-active", "wireplumber"])
    if code == 0 and out.strip() == "active":
        return result("wireplumber", "WirePlumber", "Sound", "ok", "Running")
    if code is None and out == "not installed":
        return result("wireplumber", "WirePlumber", "Sound", "warn", "Couldn't ask systemd", "systemctl --user status wireplumber",
                      page="sound", steps=[TERMINAL + "systemctl --user status wireplumber", "If it isn't running, press Fix"])
    return result("wireplumber", "WirePlumber", "Sound", "fail", "Not running: devices and volume won't follow",
                  "systemctl --user restart wireplumber", page="sound")


# ── Network & sharing ───────────────────────────────────────────────────

def active(unit):
    code, out = run(["systemctl", "is-active", unit])
    return code == 0 and out.strip() == "active"


# What else runs a network: with one of these on, NetworkManager off isn't a
# fault (29 Dec: beside dhcpcd or ConnMan, Fix started it on their connection)
NETWORK_UNITS = ("iwd", "systemd-networkd", "connman", "dhcpcd", "dhcpcd@*", "netctl@*", "netctl-auto@*", "netctl-ifplugd@*",
                 "wicked", "wpa_supplicant@*", "wpa_supplicant-nl80211@*", "wpa_supplicant-wired@*")


def network_active(unit):
    # (a pattern answers a line for each unit it matches: the exit code says it)
    return run(["systemctl", "is-active", unit])[0] == 0


def check_networkmanager(_):
    code, out = run(["nmcli", "-t", "-f", "RUNNING,STATE", "general"])
    if code == 0 and out.startswith("running"):
        state = out.strip().split(":", 1)[-1]
        if state.startswith("connected"):
            return result("networkmanager", "NetworkManager", "Network & sharing", "ok", "Connected")
        # (running, only not connected: starting it again wouldn't help)
        return no_fix(result("networkmanager", "NetworkManager", "Network & sharing", "warn", f"Running, {state}",
                             page="network", target="Wi-Fi", steps=["Open Wi-Fi & Bluetooth and choose a network"]))
    # Something else runs the network on purpose: switching is a choice (the
    # installer offers it), not a fix. (NetworkManager turned on but stopped
    # is still broken, even with iwd under it.)
    # (nmcli hanging means NetworkManager is there, just stuck)
    if not getattr(_local, "hung", False) and run(["systemctl", "is-enabled", "--quiet", "NetworkManager"])[0] != 0:
        others = list(dict.fromkeys(u.split("@")[0] for u in NETWORK_UNITS if network_active(u)))
        if others:
            return result("networkmanager", "NetworkManager", "Network & sharing", "off",
                          f"Network managed by {'/'.join(others)}; Tessera's Wi-Fi menus need NetworkManager")
    return result("networkmanager", "NetworkManager", "Network & sharing", "fail", "Not running: Wi-Fi and the network menu won't work",
                  "sudo systemctl enable --now NetworkManager", page="network", target="Wi-Fi")


def nm_backend_is_iwd(config):
    """NetworkManager --print-config's answer: Wi-Fi through iwd?"""
    return bool(re.search(r"^\s*wifi\.backend\s*=\s*iwd\s*$", config, re.M))


def check_wifidaemons(_):
    """One program runs the Wi-Fi card (9 Dec: iwd left running beside
    NetworkManager's wpa_supplicant, both scanning and connecting it)"""
    name = "Wi-Fi service"
    if not active("iwd") or not active("NetworkManager"):
        return result("wifidaemons", name, "Network & sharing", "ok", "One service runs the Wi-Fi")
    code, out = run(["NetworkManager", "--print-config"])
    if code == 0 and nm_backend_is_iwd(out):
        return result("wifidaemons", name, "Network & sharing", "ok", "NetworkManager runs the Wi-Fi through iwd")
    if code != 0:
        return result("wifidaemons", name, "Network & sharing", "ok", "One service runs the Wi-Fi")
    return result("wifidaemons", name, "Network & sharing", "warn",
                  "iwd runs beside NetworkManager's own Wi-Fi service; both use the card, so Wi-Fi can drop",
                  "sudo systemctl disable --now iwd")


def wifi_result(chips):
    """The Wi-Fi chip has started: its driver took it and it has a radio
    (wifi-hardware.py). Without its firmware the menus only said "No Wi-Fi
    adapter" (29 Dec)."""
    name = "Wi-Fi chip"
    row = lambda status, detail, **kw: result("wifihardware", name, "Network & sharing", status, detail, **kw)
    if not chips:
        return row("off", "No Wi-Fi chip found")
    if any(c["working"] for c in chips):
        return row("ok", "Started")
    c = next((c for c in chips if c["firmwareMissing"]), chips[0])
    if c["firmwareMissing"]:
        cmd = "sudo pacman -S " + c["firmware"]
        return row("warn", f"Found ({c['id']}), but its firmware isn't installed, so Wi-Fi can't start", fix=cmd + ", then restart the computer",
                   page="network", target="Wi-Fi", steps=[TERMINAL + cmd, "Restart the computer"])
    if c["module"] in ("b43", "b43legacy"):
        return row("warn", f"Found (Broadcom {c['id']}), but it needs firmware or a driver that Linux can't include", page="network", target="Wi-Fi",
                   steps=["Run Tessera's installer again and say yes to the Broadcom Wi-Fi driver, if it offers it",
                          "Or install b43-firmware from the AUR, then restart the computer"])
    if not c["driver"]:
        return row("off", f"Found ({c['id']}), but its driver ({c['module']}) isn't running. After an update, restart the computer")
    return row("warn", f"Found ({c['id']}), but its driver ({c['module']}) couldn't start it", page="network", target="Wi-Fi",
               steps=["Restart the computer", "If it says the same, " + TERMINAL + "sudo dmesg | grep -i firmware", "Copy report and send it with Report a Bug"])


def check_wifihardware(_):
    spec = importlib.util.spec_from_file_location("wifi_hardware", os.path.join(HERE, "wifi-hardware.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return wifi_result(mod.chips())


def adapters(tree):
    """`busctl tree --list org.bluez` → the adapters' object paths (/org/bluez/hciN)."""
    return sorted(p for p in tree.split() if re.fullmatch(r"/org/bluez/hci\d+", p))


def check_bluetooth(_):
    name = "Bluetooth"
    code, out = run(["busctl", "--system", "tree", "--list", "org.bluez"])
    if code == 0:
        found = adapters(out)
        if not found:
            return result("bluetooth", name, "Network & sharing", "off", "No Bluetooth adapter found")
        for path in found:
            c, v = run(["busctl", "--system", "get-property", "org.bluez", path, "org.bluez.Adapter1", "Powered"])
            if c == 0 and bus_value(v) is True:
                return result("bluetooth", name, "Network & sharing", "ok", "On")
        return result("bluetooth", name, "Network & sharing", "off", "Off. Quick Share needs it to find phones without Wi-Fi",
                      "Turn it on in Quick Settings or Settings → Bluetooth", page="network", target="Bluetooth")
    if not any(os.path.exists(os.path.join(SYSTEM, d, "bluetooth/bluetoothd")) for d in ("usr/lib", "usr/libexec")) and \
            not shutil.which("bluetoothd"):
        r = result("bluetooth", name, "Network & sharing", "fail", "BlueZ (the Bluetooth service) isn't installed",
                   "sudo pacman -S bluez bluez-utils, then sudo systemctl enable --now bluetooth",
                   steps=[TERMINAL + "sudo pacman -S bluez bluez-utils", TERMINAL + "sudo systemctl enable --now bluetooth",
                          "Come back here and press Check again"])
        return no_fix(r)  # (installing isn't one of the fixes)
    return result("bluetooth", name, "Network & sharing", "fail", "The Bluetooth service isn't running",
                  "sudo systemctl enable --now bluetooth", page="network", target="Bluetooth")


def check_avahi(_):
    code, out = run(["busctl", "--system", "call", "org.freedesktop.Avahi", "/", "org.freedesktop.Avahi.Server", "GetVersionString"])
    if code == 0:
        return result("avahi", "Avahi (finding nearby devices)", "Network & sharing", "ok", bus_value(out))
    return result("avahi", "Avahi (finding nearby devices)", "Network & sharing", "fail",
                  "Not running: LocalSend and Quick Share can't find devices on your network",
                  "sudo systemctl enable --now avahi-daemon", page="phone", target="Nearby sharing")


def check_firewall(_):
    # Sharing's ports open only while you're visible to others or sharing
    # (services/SharingPorts.qml): a warning only when they didn't open (or
    # close) as asked, or can't yet
    f = sharing.firewall()
    name = "Firewall lets sharing through"
    kind = f["kind"]
    if kind is None:
        return result("firewall", name, "Network & sharing", "ok", "No firewall turned on")
    if f["error"] or (not f["asked"] and not sharing.helper_installed()):
        closing = bool(f["error"]) and not f["want"]
        older = not f["error"] or f["code"] == sharing.tessera_root.REFUSED_EXIT
        r = result("firewall", name, "Network & sharing", "warn",
                   f"{kind}: sharing's ports didn't {'close' if closing else 'open'}: " +
                   (f["error"] or "Tessera's system helper isn't installed yet.") +
                   ("" if closing else " Phones can't reach this computer while it's visible."),
                   "Run Software Update once" if older else "Try again: the Fix button here",
                   page="update" if older else "security", target="" if older else "Firewall",
                   steps=["Open Software Update and install what it offers: it installs Tessera's system helper",
                          "Then turn visibility on again in Phone & Sharing"] if older else ())
        r["canFix"] = not older  # (an older helper: only an update helps)
        return r
    if f["open"]:
        return result("firewall", name, "Network & sharing", "ok", f"{kind}: open now ({f['why'] or 'sharing'})")
    return result("firewall", name, "Network & sharing", "ok",
                  f"{kind}: opened while you're visible to others" + ("; closed now" if f["asked"] else ""))


def check_btpairing(_):
    p = sharing.pairing()
    name = "Bluetooth sharing without pairing"
    if not p["risk"]:
        return result("btpairing", name, "Network & sharing", "ok",
                      "Phones connect for Quick Share without pairing")
    return result("btpairing", name, "Network & sharing", "warn",
                  "BlueZ's experimental Ranging and LE Audio control profiles make phones ask to pair when they send with Quick Share",
                  "Turn those profiles off (headphone batteries keep working): the Fix button, which restarts Bluetooth",
                  page="phone", target="Android phones (Quick Share)")


def check_portal(_):
    code, out = run(["busctl", "--user", "get-property", "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
                     "org.freedesktop.portal.FileChooser", "version"])
    if code != 0:
        return result("portal", "Desktop portal", "Desktop", "fail",
                      "Not answering: file pickers, screen sharing and screenshots from apps won't open",
                      "systemctl --user restart xdg-desktop-portal xdg-desktop-portal-hyprland",
                      steps=["Press Fix: it restarts the portals", "If it still says this, log out and in again"])
    code2, names = run(["busctl", "--user", "list", "--activatable"])
    if code2 == 0 and "org.freedesktop.impl.portal.desktop.hyprland" not in names:
        # (restarting the portals doesn't install it)
        return no_fix(result("portal", "Desktop portal", "Desktop", "warn", "The Hyprland portal isn't installed: screen sharing won't work",
                             "sudo pacman -S xdg-desktop-portal-hyprland",
                             steps=[TERMINAL + "sudo pacman -S xdg-desktop-portal-hyprland", "Log out and in again"]))
    return result("portal", "Desktop portal", "Desktop", "ok", f"File chooser version {bus_value(out)}")


def check_goa(opts):
    if not opts.google:
        return result("goa", "GNOME Online Accounts", "Network & sharing", "off", "Google isn't connected")
    code, out = run(["busctl", "--user", "list", "--activatable"])
    if code == 0 and "org.gnome.OnlineAccounts" in out:
        return result("goa", "GNOME Online Accounts", "Network & sharing", "ok", "Available")
    return result("goa", "GNOME Online Accounts", "Network & sharing", "fail", "Not installed: Google sign-in needs it",
                  "sudo pacman -S gnome-online-accounts", page="accounts", target="Google",
                  steps=[TERMINAL + "sudo pacman -S gnome-online-accounts", "Log out and in again",
                         "Open Accounts: your Google account should be connected again"])


def check_geoclue(_):
    code, out = run(["busctl", "--system", "list", "--activatable"])
    if code == 0 and "org.freedesktop.GeoClue2" in out:
        return result("geoclue", "Location (GeoClue)", "Network & sharing", "ok", "Available")
    return result("geoclue", "Location (GeoClue)", "Network & sharing", "warn",
                  "Not installed: weather uses your network's rough location instead", "sudo pacman -S geoclue",
                  steps=[TERMINAL + "sudo pacman -S geoclue", "Log out and in again"])


# ── Power ───────────────────────────────────────────────────────────────

def check_upower(_):
    code, out = run(["busctl", "--system", "get-property", "org.freedesktop.UPower", "/org/freedesktop/UPower",
                     "org.freedesktop.UPower", "DaemonVersion"])
    if code == 0:
        return result("upower", "UPower (battery)", "Power", "ok", f"Version {bus_value(out)}")
    return result("upower", "UPower (battery)", "Power", "fail", "Not answering: battery level and charging won't show",
                  "sudo systemctl enable --now upower", page="power")


# Power managers that power-profiles-daemon would fight with (Tessera leaves it
# out next to them: install.sh, tools/tessera-packages.sh)
POWER_MANAGERS = (("tlp", "TLP"), ("auto-cpufreq", "auto-cpufreq"), ("tuned", "tuned"))


def power_manager():
    for unit, name in POWER_MANAGERS:
        if any(os.path.exists(os.path.join(SYSTEM, d, unit)) for d in ("usr/bin", "usr/local/bin")) or active(unit):
            return name
    return ""


def check_profiles(_):
    for name, path, iface in (("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles", "org.freedesktop.UPower.PowerProfiles"),
                              ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles", "net.hadess.PowerProfiles")):
        code, out = run(["busctl", "--system", "get-property", name, path, iface, "ActiveProfile"])
        if code == 0:
            return result("profiles", "Energy modes", "Power", "ok", bus_value(out).replace("-", " ").capitalize())
    other = power_manager()
    if other:
        return result("profiles", "Energy modes", "Power", "off", f"Managed by {other}")
    return result("profiles", "Energy modes", "Power", "fail", "power-profiles-daemon isn't running: Low Power and Performance won't work",
                  "sudo systemctl enable --now power-profiles-daemon", page="power", target="Energy mode")


def check_hypridle(_):
    code, out = run(["pgrep", "-u", str(os.getuid()), "-x", "hypridle"])
    if code == 0 and out.strip():
        return result("hypridle", "Idle and lock", "Power", "ok", "Running")
    if not shutil.which("hypridle"):
        return no_fix(result("hypridle", "Idle and lock", "Power", "fail",
                             "hypridle isn't installed: the screen won't dim, lock or sleep when you're away",
                             "sudo pacman -S hypridle", page="power", target="When you're away",
                             steps=[TERMINAL + "sudo pacman -S hypridle", "Log out and in again"]))
    return result("hypridle", "Idle and lock", "Power", "fail",
                  "Not running: the screen won't dim, lock or sleep when you're away",
                  "Log out and in again; if it stays, run hypridle from a terminal to see why",
                  page="power", target="When you're away",
                  steps=["Press Fix: it starts the idle timers again", "If it still says this, log out and in again",
                         "Still not running: " + TERMINAL + "hypridle, and read what it says"])


# ── Desktop ─────────────────────────────────────────────────────────────

def check_keyboard(_):
    """The console has another country's keys and nothing else does: an
    install from before 29 Dec, where only KEYMAP= was set (by hand),
    types US in Tessera and at the login screen until its next update
    (tools/keyboard-lua.sh)."""
    name = "Keyboard layout"
    conf = {}
    with contextlib.suppress(OSError):
        for line in open(os.path.join(SYSTEM, "etc/vconsole.conf"), encoding="utf-8", errors="replace"):
            key, eq, value = line.strip().partition("=")
            if eq:
                conf[key] = value.strip().strip("\"'")
    layout = ""
    with contextlib.suppress(OSError):
        for line in open(os.path.join(SYSTEM, "usr/share/systemd/kbd-model-map"), encoding="utf-8", errors="replace"):
            row = line.split()
            if len(row) > 1 and row[0] == conf.get("KEYMAP"):
                layout = row[1].split(",")[0]
                break
    hypr = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "hypr", "tessera")
    chosen = conf.get("XKBLAYOUT") or os.path.exists(os.path.join(SYSTEM, "etc/X11/xorg.conf.d/00-keyboard.conf")) \
        or os.path.exists(os.path.join(hypr, "keyboard.lua")) \
        or os.path.exists(os.path.join(os.path.dirname(os.path.dirname(hypr)), "tessera", "keyboard-layouts.lua"))
    if not layout or layout == "us" or chosen:
        return result("keyboard", name, "Desktop", "ok", "As you set it")
    return result("keyboard", name, "Desktop", "warn", f"The console types “{layout}”, but Tessera and the login screen type US",
                  "Choose your layout in Settings → Keyboard", page="shortcuts", target="Keyboard layouts",
                  steps=[f"Tessera's next update changes both to “{layout}”: your password's letters may be on other keys then",
                         "To keep US: add it in Settings → Keyboard", f"To change now: {TERMINAL}sudo localectl set-x11-keymap {layout}, then update"])


def check_notifications(opts):
    code, out = run(["busctl", "--user", "call", "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                     "GetConnectionUnixProcessID", "s", "org.freedesktop.Notifications"])
    if code != 0:
        return result("notifications", "Notifications", "Desktop", "fail", "Nothing is receiving notifications",
                      RESTART, page="notifications",
                      steps=[RESTART, "If it still says this, log out and in again"])
    m = re.search(r"(\d+)\s*$", out.strip())
    pid = int(m.group(1)) if m else 0
    owner = ""
    try:
        owner = open(f"/proc/{pid}/comm").read().strip()
    except OSError:
        pass
    # (the shell itself, or, asked from somewhere else, a Quickshell; or
    # tessera-ui, Tessera's interface in Rust, while it draws notifications)
    if (opts.shell_pid and pid == opts.shell_pid) or owner in ("tessera-shell", "qs", "quickshell") or owner.startswith("tessera-ui"):
        return result("notifications", "Notifications", "Desktop", "ok", "Tessera shows them")
    return result("notifications", "Notifications", "Desktop", "warn",
                  f"Another program ({owner or 'unknown'}) is showing notifications instead of Tessera",
                  f"Stop it from starting with your session (pid {pid}), then restart Tessera", page="notifications",
                  steps=[f"Find {owner or 'it'} in {ALSO_RUNNING}, your Hyprland config's exec-once lines or ~/.config/autostart",
                         f"Stop it from starting with your session (if it's a service: systemctl --user disable --now {owner})"
                         if owner else "Stop it from starting with your session",
                         RESTART])


def check_polkit(opts):
    if opts.polkit == "off":
        return result("polkit", "Password prompts", "Desktop", "off", "Not used in this session")
    if opts.polkit == "yes":
        return result("polkit", "Password prompts", "Desktop", "ok", "Tessera asks for your password")
    return result("polkit", "Password prompts", "Desktop", "fail",
                  "Tessera's password prompt isn't registered: apps asking for admin rights will fail",
                  "Close any other polkit agent (polkit-gnome, polkit-kde), then restart Tessera: " + main_key.restart_keys(),
                  page="security",
                  steps=[f"Stop any other password agent (polkit-gnome, polkit-kde) from starting with your session: {ALSO_RUNNING} names it",
                         RESTART])


LOGIN_STEPS = ["Don't log out or restart until this is fixed",
               "Press Fix and give your password: Tessera checks again and undoes its own change that's in the way",
               "Still failing: see docs/RECOVERY.md. If there's no login screen later, Ctrl+Alt+F2 gives a console: "
               "log in there and run sudo /usr/lib/tessera/tessera-root rescue"]
RESTORE_STEPS = ["Press Restore the login screen and give your password: Tessera puts back what the rescue took out, "
                 "only what would no longer stop the login screen, and says what it couldn't",
                 "Or in a terminal, run: pkexec /usr/lib/tessera/tessera-root rescue undo",
                 "Or leave it: logging in with the password works as before"]


def read_json(path):
    try:
        with open(path) as f:
            v = json.load(f)
        return v if isinstance(v, dict) else None
    except (OSError, ValueError):
        return None


APPROVE_STEPS = ["Only if you built it yourself: press Use it at the login screen and give your password. "
                 "The login screen sees every password typed there, so root keeps its own list of the builds you approved",
                 "Or in a terminal, run: sudo /usr/lib/tessera/tessera-root login-ui-trust",
                 "Or leave it: the login screen keeps working as it is"]


def unapproved_build(home=None):
    """The sha256 your tessera-ui's record gives when it was built on this
    computer, Tessera's login screen runs a tessera-ui (its bin/ folder),
    and root's own list (tessera-root.py LOGIN_UI_TRUST) doesn't have it:
    the login screen then keeps the one it had, or the QML one, until you
    approve it (audit #802). "" otherwise. Read only; root checks the
    program itself when asked."""
    tr = sharing.tessera_root
    at = lambda p: os.path.join(SYSTEM, p.lstrip("/"))
    if not os.path.isdir(at(tr.LOGIN_SHARE + "/bin")):
        return ""
    rec = read_json(os.path.join(home or os.path.expanduser("~"), tr.LOGIN_UI_RECORD)) or {}
    sha = rec.get("sha256")
    if rec.get("source") not in ("built", "built-tuned", "bundle-built") or not isinstance(sha, str) or not tr.SHA_HEX.match(sha):
        return ""
    built = (read_json(at(tr.LOGIN_UI_TRUST)) or {}).get("built")
    return "" if isinstance(built, list) and sha in built else sha


def check_login(_):
    """Will the next login work? What can be read without root, now (the
    login screen's config, its PAM files' password path), with the root
    helper's last check (after the last update) and the login rescue's note"""
    tr = sharing.tessera_root
    at = lambda p: os.path.join(SYSTEM, p.lstrip("/"))
    name = "Login screen"
    try:
        live = tr.boot_check(SYSTEM, hyprland=False)
    except Exception as e:  # (a check's own bug: said, never the page's)
        live = {"ok": True, "problems": [], "error": str(e)}
    last = read_json(at(tr.BOOT_CHECK)) or {}
    problems = [p["what"] for p in live["problems"]] + [p.get("what", "") for p in last.get("problems") or []
                                                      if isinstance(p, dict) and p.get("id", "").startswith(("hyprland", "pam:"))]
    problems = list(dict.fromkeys(p for p in problems if p))
    if problems:
        return result("login", name, "Tessera itself", "fail", "The login screen may not start: " + "; ".join(problems[:2]),
                      " ".join(tr.FIXES["login"]), page="lock", steps=LOGIN_STEPS)
    note = read_json(at(tr.RESCUE_NOTE))
    if note:
        when = time.strftime("%d %b %H:%M", time.localtime(note.get("time", 0))) if isinstance(note.get("time"), (int, float)) else "lately"
        did = [d for d in note.get("did") or [] if isinstance(d, str)]
        # (its button: rescue undo, with the password; never by itself)
        return result("loginrestore", name, "Tessera itself", "warn",
                      f"The login rescue stepped in ({when}): " + ("; ".join(did[:2]) or "see the note"),
                      page="lock", steps=RESTORE_STEPS)
    if live.get("error"):
        return result("login", name, "Tessera itself", "warn", "Couldn't check: " + live["error"], page="about/bugreport", steps=UNANSWERED)
    if unapproved_build():
        # (asked once for each new build; the login screen works meanwhile)
        return result("loginui", name, "Tessera itself", "warn",
                      "Will start, with the tessera-ui it had or the standard one: the tessera-ui built on this "
                      "computer isn't approved for the login screen yet", page="lock", steps=APPROVE_STEPS)
    return result("login", name, "Tessera itself", "ok", "Will start" + (" (checked after the last update too)" if last.get("ok") else ""))


def check_clipboard(_):
    if not shutil.which("cliphist"):
        return result("clipboard", "Clipboard history", "Desktop", "fail", "cliphist isn't installed", "sudo pacman -S cliphist",
                      steps=[TERMINAL + "sudo pacman -S cliphist", "Log out and in again (the session starts its recorder)"])
    code, out = run(["pgrep", "-u", str(os.getuid()), "-f", "wl-paste --watch cliphist"])
    if code == 0 and out.strip():
        return result("clipboard", "Clipboard history", "Desktop", "ok", "Recording")
    return result("clipboard", "Clipboard history", "Desktop", "fail", "Nothing is recording what you copy",
                  "Log out and in again (the session starts it)",
                  steps=["Press Fix: it starts the recorder again", "If it still says this, log out and in again"])


def check_recorder(_):
    if shutil.which("gpu-screen-recorder"):
        return result("recorder", "Screen recording", "Desktop", "ok", "gpu-screen-recorder")
    if shutil.which("wf-recorder"):
        return result("recorder", "Screen recording", "Desktop", "warn", "Using wf-recorder: no pause, one sound source",
                      "sudo pacman -S gpu-screen-recorder", steps=[TERMINAL + "sudo pacman -S gpu-screen-recorder"])
    return result("recorder", "Screen recording", "Desktop", "fail", "No screen recorder installed", "sudo pacman -S gpu-screen-recorder",
                  steps=[TERMINAL + "sudo pacman -S gpu-screen-recorder"])


FREE_SPACE = ["Empty the Trash", "Delete big files you don't need from Downloads",
              "Remove old packages: " + TERMINAL + "sudo pacman -Sc"]


def check_disk(_):
    path = os.path.join(os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state"))
    try:
        free = shutil.disk_usage(path if os.path.exists(path) else os.path.expanduser("~")).free
    except OSError as e:
        return result("disk", "Disk space", "Desktop", "warn", str(e),
                      steps=["Check that your home folder's disk is there and not read-only", "Press Check again"])
    gb = free / 1024 ** 3
    if gb < 0.5:
        return result("disk", "Disk space", "Desktop", "fail", f"{gb:.1f} GB free: settings and history may fail to save",
                      "Free some space (empty the Trash, or sudo pacman -Sc for old packages)", steps=FREE_SPACE)
    if gb < 2:
        return result("disk", "Disk space", "Desktop", "warn", f"{gb:.1f} GB free", "Free some space soon", steps=FREE_SPACE)
    return result("disk", "Disk space", "Desktop", "ok", f"{gb:.0f} GB free")


# ── Tessera itself ────────────────────────────────────────────────────────

def source():
    """The Tessera folder: this one, or (an installed copy of the shell) the one
    the installer recorded."""
    if os.path.isfile(os.path.join(REPO, "compat.json")):
        return REPO
    for base in (os.environ.get("XDG_DATA_HOME", ""), os.path.expanduser("~/.local/share")):
        try:
            src = open(os.path.join(app_dir(base), "source")).read().strip() if base else ""
        except OSError:
            continue
        if src and os.path.isfile(os.path.join(src, "compat.json")):
            return src
    return REPO


def compat():
    try:
        return json.load(open(os.path.join(source(), "compat.json")))
    except (OSError, ValueError):
        return {}


@functools.lru_cache(maxsize=None)
def install_mode():
    """How this copy is installed and updates: bundle (a signed version,
    nothing built here: its plugin and helpers came built, and a file
    written into it breaks its check), git (a normal install following a
    branch) or dev (a checkout of your own). tools/tessera-bundle.py says;
    without it, a bundle.json beside the source means a bundle"""
    forced = os.environ.get("TESSERA_UPDATE_MODE", "")
    if forced in ("bundle", "git", "dev"):
        return forced
    src = source()
    try:
        spec = importlib.util.spec_from_file_location("tessera_bundle", os.path.join(src, "tools", "tessera-bundle.py"))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod.mode(src)
    except Exception:
        return "bundle" if os.path.isfile(os.path.join(src, "bundle.json")) else "dev"


def bundle_steps(what):
    """A bundle's part missing or out of step (what: "glass plugin", …):
    nothing is built on a bundle install, so Software Update (it puts the
    held packages back at the versions the bundle was built with and fetches
    a whole version), then the links put back"""
    ensure = os.path.join(source(), "tools", "tessera-bundle.py")
    return ["Open Software Update and install what it offers: it brings this version's " + what +
            " and the Hyprland it's built for", "Log out and in again",
            "Still the same: " + TERMINAL + f"python3 -I {ensure} ensure, then log out and in"]


def version_tuple(v):
    return tuple(int(x) for x in re.findall(r"\d+", v)[:3])


def check_hyprland(_):
    code, out = run(["hyprctl", "version", "-j"])
    try:
        tag = json.loads(out).get("tag", "") if code == 0 else ""
    except ValueError:
        tag = ""
    if not tag:
        return result("hyprland", "Hyprland", "Tessera itself", "fail", "Couldn't ask Hyprland", "Is this a Hyprland session?",
                      steps=["Log out", "Choose the Tessera (Hyprland) session at the login screen, then log in"])
    rng = compat().get("hyprland", {})
    v = version_tuple(tag)
    lo = version_tuple(rng.get("min", "0"))
    hi = rng.get("max", "")
    # "0.56.x": any 0.56 release; otherwise an exact upper bound
    if hi.endswith(".x"):
        top = version_tuple(hi[:-2])
        ok = v >= lo and v[:len(top)] <= top
    else:
        ok = v >= lo and (not hi or v <= version_tuple(hi))
    if ok:
        return result("hyprland", "Hyprland", "Tessera itself", "ok", tag.lstrip("v"))
    if v >= lo:
        return result("hyprland", "Hyprland", "Tessera itself", "warn",
                      f"{tag.lstrip('v')} is newer than Tessera is tested with ({hi}): the glass or some settings may not work",
                      "Run Software Update when a Tessera that supports it is out", page="update",
                      steps=["Open Software Update and install Tessera's update when there is one",
                             "Until then, if the glass or a setting misbehaves, Report a Bug and say what you saw"])
    return result("hyprland", "Hyprland", "Tessera itself", "warn",
                  f"{tag.lstrip('v')} is older than Tessera needs ({rng.get('min', '?')})",
                  "Run Software Update (it updates the system)", page="update",
                  steps=["Open Software Update and install the system update", "Log out and in again"])


def look():
    """appearance.look from Tessera's settings ("glass" when unset or unreadable)."""
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        with open(os.path.join(app_dir(base), "config.json"), encoding="utf-8") as f:
            v = (json.load(f).get("appearance") or {}).get("look")
    except (OSError, ValueError, AttributeError):
        v = None
    return v if isinstance(v, str) and v else "glass"


def plugin_answer(out):
    """What `hyprctl tessera-glass ping` said: (loaded, version, current).

    Loaded is what `tessera doctor` checks: the answer names the plugin.
    The version alone doesn't say how old a build is: a current build answers
    "tessera-glass 2 shadow blur turned" when Hyprland's pointer function
    couldn't be hooked (pointer.cpp: pointerReady), so "blur" (16 Nov) marks
    a current build whatever the number; an old one is 3 or 4 without it, as
    Appearance's Glass row (glassplugin.rs) calls them outdated."""
    m = re.search(r"^tessera-glass\b(.*)$", out or "", re.M)
    if not m:
        return False, 0, False
    words = m.group(1).split()
    n = int(words[0]) if words and words[0].isdigit() else 1
    return True, n, "blur" in words or n >= PLUGIN_VERSION


def check_plugin(_):
    code, out = run(["hyprctl", "tessera-glass", "ping"])
    m = re.search(r"tessera-glass (\d+)", out or "")
    if code == 0 and m:
        n = int(m.group(1))
        hook = re.search(r"nohook:(\w+)", out)
        if n >= PLUGIN_VERSION and hook:
            # a current build whose pointer hook didn't take: glass and
            # focus-follow work; pointer boundaries can't (seen on CachyOS's
            # Hyprland, 22 Nov)
            return result("plugin", "Glass plugin", "Tessera itself", "warn",
                          f"Loaded (version {n}), but pointer boundaries are off: this Hyprland build "
                          + ("has no pointer function Tessera can hook" if hook.group(1) == "notfound" else "refused Tessera's pointer hook"),
                          "Glass and focus-follow work. If Hyprland was just updated, log out and in; otherwise pointer boundaries stay off with this Hyprland build",
                          page="appearance/glass",
                          steps=["If Hyprland was updated since you logged in: log out and in again",
                                 "Still off after that: pointer boundaries stay off with this Hyprland build; glass and focus-follow keep working"])
        if n >= PLUGIN_VERSION:
            return result("plugin", "Glass plugin", "Tessera itself", "ok", f"Loaded (version {n})")
        if install_mode() == "bundle":
            # (a bundle's plugin comes built: none is built here)
            return result("plugin", "Glass plugin", "Tessera itself", "warn",
                          f"An older build is loaded (version {n}): pointer and focus fixes need the new one",
                          "Run Software Update, then log out and in", page="update", steps=bundle_steps("glass plugin"))
        return result("plugin", "Glass plugin", "Tessera itself", "warn",
                      f"An older build is loaded (version {n}): pointer and focus fixes need the new one",
                      "Run Software Update, or rebuild it: Settings → Appearance → Glass → Rebuild glass; then log out and in",
                      page="appearance/glass", steps=["Open Glass and press Rebuild glass", "Log out and in again"])
    if look() == "material":
        # (the Material look draws no glass: not loaded is nothing to fix)
        return result("plugin", "Glass plugin", "Tessera itself", "off", "Not loaded: the Material look doesn't use it")
    if install_mode() == "bundle":
        return result("plugin", "Glass plugin", "Tessera itself", "fail", "Not loaded: glass falls back to frosted",
                      "Run Software Update, then log out and in", page="update", steps=bundle_steps("glass plugin"))
    return result("plugin", "Glass plugin", "Tessera itself", "fail", "Not loaded: glass falls back to frosted",
                  "Settings → Appearance → Glass → Build glass",
                  page="appearance/glass", steps=["Open Glass and press Build glass (or Rebuild glass)",
                                                  "If it says the build failed, Show log says why"])


def check_native(_):
    build = os.path.join(SHELL, "native", "build")
    have = os.path.isdir(os.path.join(build, "qml", "Tessera", "Native")) and os.path.exists(os.path.join(build, "glass-ipc"))
    if have:
        return result("native", "Native helpers", "Tessera itself", "ok", "Built")
    script = os.path.join(SHELL, "native", "build.sh")
    if install_mode() == "bundle":
        # (they come built in a bundle; one built into it would fail its check)
        return no_fix(result("native", "Native helpers", "Tessera itself", "warn", "Missing from this version: glass updates use a slower path",
                             "Run Software Update", page="update", steps=bundle_steps("native helpers")))
    if not os.path.isfile(script):
        return no_fix(result("native", "Native helpers", "Tessera itself", "warn", "Not built: glass updates use a slower path",
                             "tessera rebuild", steps=[TERMINAL + "tessera rebuild", RESTART]))
    return result("native", "Native helpers", "Tessera itself", "warn", "Not built: glass updates use a slower path",
                  f"bash {script}", steps=["Press Fix: it builds them (a minute or two; it needs cmake and qt6-declarative)", RESTART])


def check_quickshell(opts):
    exe = ""
    try:
        exe = os.readlink(f"/proc/{opts.shell_pid}/exe") if opts.shell_pid else ""
    except OSError:
        pass
    if os.path.basename(exe) not in ("qs", "quickshell"):
        bundled = [b for b in (os.path.expanduser("~/.local/share/tessera/quickshell/bin/qs"),) if os.access(b, os.X_OK)]
        exe = bundled[0] if bundled else (shutil.which("qs") or "qs")
    code, out = run([exe, "--version"])
    m = re.search(r"Quickshell (\d+\.\d+\.\d+)", out or "")
    qs = compat().get("quickshell", {})
    want, least = qs.get("bundled", ""), qs.get("min", "") or qs.get("bundled", "")
    if not m:
        return result("quickshell", "Quickshell", "Tessera itself", "warn", "Couldn't read its version", page="about/bugreport",
                      steps=[TERMINAL + f"{exe} --version", "If it doesn't answer, Report a Bug with what it says"])
    # (Software Update doesn't build Quickshell: the fix is the build script, by hand)
    script = os.path.join(source(), "tools", "build-quickshell.sh")
    build = script + (f" v{want}" if want else "")
    restart = ", then restart Tessera: " + main_key.restart_keys()
    have = m.group(1)
    if "/tessera/quickshell/" in exe:  # Tessera's own build
        if want and have != want:
            # (it builds into Tessera's data folder, outside any version: every
            # install can; without the script, Software Update's held Quickshell)
            return result("quickshell", "Quickshell", "Tessera itself", "warn", f"Tessera's own build is {have}; this Tessera expects {want}",
                          "Rebuild it: " + build + restart,
                          steps=[TERMINAL + build, RESTART] if os.path.isfile(script) else bundle_steps("Quickshell"),
                          page="" if os.path.isfile(script) else "update")
        return result("quickshell", "Quickshell", "Tessera itself", "ok", f"{have} (Tessera's own build)")
    if least and version_tuple(have) < version_tuple(least):
        return result("quickshell", "Quickshell", "Tessera itself", "warn", f"{have}, older than Tessera needs ({least})",
                      "Build Tessera its own: " + build + restart,
                      steps=[TERMINAL + build, RESTART] if os.path.isfile(script) else bundle_steps("Quickshell"),
                      page="" if os.path.isfile(script) else "update")
    return result("quickshell", "Quickshell", "Tessera itself", "ok", have)


def check_watchers(_):
    code, out = run([sys.executable, "-I", os.path.join(HERE, "process-identity.py"), "reap", "--dry-run"])
    lines = [l for l in (out or "").splitlines() if l.strip()]
    if code is None:
        return no_fix(result("watchers", "Background helpers", "Tessera itself", "warn", out, steps=[RESTART]))
    if not lines:
        return result("watchers", "Background helpers", "Tessera itself", "ok", "None left behind")
    return result("watchers", "Background helpers", "Tessera itself", "warn",
                  f"{len(lines)} left behind by an earlier shell (they use battery)",
                  f"Restart Tessera ({main_key.restart_keys()}): it ends them as it starts",
                  steps=["Press Fix: it ends them (only helpers whose shell is gone)", "Or " + RESTART + ": it ends them as it starts"])


CHECKS = [check_pipewire, check_wireplumber, check_networkmanager, check_wifidaemons, check_wifihardware, check_bluetooth, check_avahi, check_firewall,
          check_btpairing, check_goa, check_geoclue,
          check_upower, check_profiles, check_hypridle, check_portal, check_keyboard, check_notifications, check_polkit, check_clipboard,
          check_recorder, check_disk, check_hyprland, check_plugin, check_native, check_quickshell, check_watchers, check_login]


# (a check that failed or didn't answer: nothing is known about the service)
UNANSWERED = ["Press Check again", "If it says the same, Copy report and send it with Report a Bug"]


def check_all(opts):
    out = {}
    pool = concurrent.futures.ThreadPoolExecutor(max_workers=len(CHECKS))
    def guarded(c):
        # A service that didn't answer is hung rather than missing: say so
        # instead of the check's "not running"
        _local.hung = False
        r = c(opts)
        if _local.hung and r["status"] in ("fail", "warn"):
            r["status"] = "fail"
            r["detail"] = f"Didn't answer within {EACH:.0f} s: it may be hung"
        return r
    futures = {pool.submit(guarded, c): c for c in CHECKS}
    try:
        for f in concurrent.futures.as_completed(futures, timeout=TOTAL):
            try:
                r = f.result()
            except Exception as e:  # a check's own bug mustn't hide the others
                name = futures[f].__name__.removeprefix("check_")
                r = result(name, name, "Tessera itself", "warn", f"Check failed: {e}", page="about/bugreport", steps=UNANSWERED)
            out[futures[f]] = r
    except concurrent.futures.TimeoutError:
        pass
    pool.shutdown(wait=False, cancel_futures=True)
    rows = []
    for c in CHECKS:
        if c in out:
            rows.append(out[c])
        else:
            name = c.__name__.removeprefix("check_")
            rows.append(result(name, name, "Tessera itself", "warn", "Didn't answer in time", page="about/bugreport", steps=UNANSWERED))
    return rows


def as_text(rows):
    spec = importlib.util.spec_from_file_location("bug_report", os.path.join(HERE, "bug-report.py"))
    bug = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bug)
    bad = [r for r in rows if r["status"] in ("fail", "warn")]
    lines = ["Tessera system health: " + ("all good" if not bad else f"{len(bad)} need attention"), ""]
    for g in GROUPS:
        lines.append(g)
        for r in rows:
            if r["group"] == g:
                lines.append(f"  [{r['status']}] {r['name']}: {r['detail']}" + (f" (fix: {r['fix']})" if r["fix"] and r["status"] in ("fail", "warn") else ""))
        lines.append("")
    return bug.scrub("\n".join(lines), bug.personal_names())


def login_fix_error(stdout):
    """boot-check --repair prints its whole record as JSON: the first problem
    still there, in words (and what it undid), not a fragment of the JSON."""
    try:
        rec = json.loads((stdout or "").strip().splitlines()[-1])
    except (ValueError, IndexError):
        return ""
    if not isinstance(rec, dict):
        return ""
    left = [p.get("what") for p in rec.get("problems") or [] if isinstance(p, dict) and isinstance(p.get("what"), str)]
    did = [d for d in rec.get("did") or [] if isinstance(d, str)]
    if not left and not did:
        return ""
    out = ("Still a problem: " + left[0]) if left else ""
    if did:
        out += ("; " if out else "") + "Undone: " + "; ".join(did[:2])
    return out[:300]


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", nargs="?", default="check", choices=["check", "text", "fix"])
    ap.add_argument("id", nargs="?")
    ap.add_argument("--shell-pid", type=int, default=os.getppid())
    ap.add_argument("--polkit", choices=["yes", "no", "off"], default="no")
    ap.add_argument("--google", action="store_true")
    opts = ap.parse_args(argv)
    if opts.cmd == "fix":
        if opts.id == "native" and install_mode() == "bundle":
            # (nothing is built into a bundle's folder: its check would fail)
            print(json.dumps({"ok": False, "error": "This Tessera came as a bundle: Software Update brings its native helpers."}))
            return 1
        if opts.id in FIXES:
            cmd = FIXES[opts.id]
        elif opts.id in PASSWORD_FIXES:
            cmd = ["pkexec"] + PASSWORD_FIXES[opts.id]
        elif opts.id in ROOT_FIXES:
            cmd = ["pkexec"] + ROOT_FIXES[opts.id]
            if sharing.helper_installed():
                cmd = ["pkexec", sharing.HELPER, "fix", opts.id]
        else:
            print(json.dumps({"ok": False, "error": "There's no automatic fix for that; run the command shown."}))
            return 1
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=FIX_TIMEOUT.get(opts.id, 120))
            if opts.id in ROOT_FIXES and cmd[1:2] == [sharing.HELPER] and p.returncode == sharing.tessera_root.REFUSED_EXIT:
                # (an older helper without this fix: the command itself, with the password)
                cmd = ["pkexec"] + ROOT_FIXES[opts.id]
                p = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
            code, out = p.returncode, (p.stderr or p.stdout or "")
        except FileNotFoundError:
            code, out = None, f"{cmd[0]} isn't installed"
        except subprocess.TimeoutExpired:
            code, out = None, "It took too long; try the command in a terminal"
        if cmd[0] == "pkexec" and code in (126, 127):
            err = "Cancelled: no password was given" if code == 126 else "Not allowed: your account can't do this; try the command in a terminal"
        elif code != 0 and opts.id == "login" and login_fix_error(p.stdout if code is not None else ""):
            err = login_fix_error(p.stdout)
        else:
            err = "" if code == 0 else (out.strip()[:200] or "It didn't work; try the command in a terminal")
        print(json.dumps({"ok": code == 0, "error": err}))
        return 0 if code == 0 else 1
    rows = check_all(opts)
    print(as_text(rows) if opts.cmd == "text" else json.dumps(rows))
    return 0


if __name__ == "__main__":
    rc = main(sys.argv[1:])
    # (a check still waiting on a hung service mustn't keep the page's
    # spinner past the answer: its thread would be joined at exit)
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(rc)
