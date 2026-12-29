"""System health (shell/assets/scripts/health-check.py) against fake services.

Every command the checks use is a stand-in on PATH whose answer the test
chooses: FAKE_MODE=ok answers like a healthy system, fail like a broken one,
and FAKE_SLOW names one command that hangs. Nothing real is asked.
"""
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "shell/assets/scripts/health-check.py"

# One stand-in for every command: what a healthy system prints, by name and
# arguments. In fail mode each exits 1 with nothing useful.
FAKE = r'''#!/usr/bin/env python3
import os, sys, time
name = os.path.basename(sys.argv[0]); args = " ".join(sys.argv[1:])
log = os.environ.get("FAKE_LOG")
if log:
    open(log, "a").write(name + " " + args + "\n")
if os.environ.get("FAKE_SLOW") == name:
    time.sleep(10)
if os.environ.get("FAKE_MODE") == "fail":
    sys.exit(1)
# FAKE_DOWN: "name" or "name:words in its arguments" that fail, comma-separated
for down in filter(None, os.environ.get("FAKE_DOWN", "").split(",")):
    n, _, words = down.partition(":")
    if n == name and words in args:
        sys.exit(1)
answers = {
    "pactl": "Server String: /run/pulse\nServer Name: PulseAudio (on PipeWire 1.6)\n",
    "pw-cli": '\tid: 0\n\ttype: PipeWire:Interface:Core/4\n\tversion: "1.6.0"\n\tname: "pipewire-0"\n*\tproperties:\n*\t\tcore.version = "1.5.9"\n',
    "nmcli": "running:connected\n",
    "pgrep": "1234\n",
    "cliphist": "",
    "gpu-screen-recorder": "",
}
if name == "systemctl" and "FAKE_UNITS" in os.environ and ("is-active" in args or "is-enabled" in args):
    # only the units named in FAKE_UNITS are on
    if sys.argv[-1] not in os.environ["FAKE_UNITS"].split(","):
        print("inactive" if "is-active" in args else "disabled"); sys.exit(3)
    print("active" if "is-active" in args else "enabled")
elif name == "systemctl":
    print("active")
elif name == "busctl":
    if "tree" in args: print("/\n/org\n/org/bluez\n" + os.environ.get("FAKE_ADAPTERS", "/org/bluez/hci0\n/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"))
    elif "Powered" in args: print("b true" if os.environ.get("FAKE_POWERED", "/org/bluez/hci") in args else "b false")
    elif "GetVersionString" in args: print('s "avahi 0.9"')
    elif "FileChooser" in args: print("u 4")
    elif "--activatable" in args: print("org.freedesktop.impl.portal.desktop.hyprland\norg.gnome.OnlineAccounts\norg.freedesktop.GeoClue2")
    elif "DaemonVersion" in args: print('s "1.91"')
    elif "ActiveProfile" in args: print('s "balanced"')
    elif "GetConnectionUnixProcessID" in args: print("u " + os.environ.get("FAKE_SHELL_PID", "1"))
    else: sys.exit(1)
elif name == "hyprctl":
    if "tessera-glass" in args: print("tessera-glass " + os.environ.get("FAKE_PLUGIN", "6"))
    elif "version" in args: print('{"tag": "' + os.environ.get("FAKE_HYPR", "v0.56.2") + '"}')
elif name == "NetworkManager":
    # (every unit reads active here: iwd beside NetworkManager, as its backend)
    sys.stdout.write(os.environ.get("FAKE_NMCONF", "[main]\nplugins=keyfile\n\n[device]\nwifi.backend=iwd\n"))
elif name == "qs":
    print("Quickshell " + os.environ.get("FAKE_QS", "0.3.2") + " (revision x)")
else:
    sys.stdout.write(answers.get(name, ""))
'''
COMMANDS = ["pkexec", "pactl", "pw-cli", "systemctl", "nmcli", "NetworkManager", "busctl", "pgrep", "hyprctl", "qs", "cliphist", "gpu-screen-recorder", "wf-recorder",
            "hypridle", "setsid", "wl-paste"]
SCHEMA = {"id": str, "name": str, "group": str, "status": str, "detail": str, "fix": str, "canFix": bool, "fixRoot": bool, "fixCommand": str,
          "page": str, "target": str, "steps": list}
SETTINGS = ROOT / "native/tessera-ui/surfaces/settings/src"


def settings_pages():
    """The page ids Settings builds: map.rs's sections and the pages each
    group's mod.rs matches (sub-pages like appearance/glass)"""
    import re
    ids = set(re.findall(r's!\("([a-z/]+)"', (SETTINGS / "map.rs").read_text()))
    for mod in (SETTINGS / "pages").glob("*/mod.rs"):
        ids |= set(re.findall(r'^\s*"([a-z/]+)" =>', mod.read_text(), re.M))
    return ids
GROUPS = {"Sound", "Network & sharing", "Power", "Desktop", "Tessera itself"}


class HealthCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        self.bin = d / "bin"
        self.bin.mkdir()
        fake = self.bin / "fake"
        fake.write_text(FAKE)
        fake.chmod(0o755)
        for c in COMMANDS:
            (self.bin / c).symlink_to(fake)
        self.sysroot = d / "root"  # (/etc and /usr as the sharing checks see them)
        self.home = d / "home"
        (self.home / ".local/state").mkdir(parents=True)
        self.log = d / "calls"
        self.env = dict(os.environ, PATH=f"{self.bin}:/usr/bin:/bin", HOME=str(self.home), XDG_STATE_HOME=str(self.home / ".local/state"),
                        XDG_RUNTIME_DIR=str(d), TESSERA_SYSTEM_ROOT=str(d / "root"), FAKE_MODE="ok", FAKE_SHELL_PID="4242", FAKE_LOG=str(self.log))

    def tearDown(self):
        self.tmp.cleanup()

    def check(self, *args, **env):
        e = dict(self.env, **env)
        out = subprocess.run([sys.executable, "-I", str(SCRIPT), *args, "--shell-pid", "4242"], env=e, capture_output=True, text=True, timeout=20)
        return out

    def rows(self, *args, **env):
        out = self.check(*args, **env)
        self.assertEqual(out.returncode, 0, out.stderr)
        return {r["id"]: r for r in json.loads(out.stdout)}

    def test_healthy_system_is_all_ok_and_matches_the_schema(self):
        rows = self.rows("--polkit", "yes", "--google")
        for r in rows.values():
            for key, kind in SCHEMA.items():
                self.assertIsInstance(r[key], kind, (r["id"], key))
            self.assertIn(r["group"], GROUPS)
            self.assertIn(r["status"], ("ok", "warn", "fail", "off"))
        bad = {k: r for k, r in rows.items() if r["status"] not in ("ok", "off") and k not in ("native", "watchers", "disk")}
        self.assertEqual(bad, {})
        self.assertEqual(rows["notifications"]["status"], "ok")
        self.assertEqual(rows["polkit"]["status"], "ok")
        self.assertEqual(rows["goa"]["status"], "ok")

    def test_broken_services_fail_with_a_fix(self):
        rows = self.rows(FAKE_MODE="fail")
        for k in ("pipewire", "wireplumber", "networkmanager", "avahi", "upower", "profiles", "hypridle", "portal", "plugin"):
            self.assertEqual(rows[k]["status"], "fail", k)
            self.assertNotEqual(rows[k]["fix"], "", k)
        self.assertTrue(rows["pipewire"]["canFix"])
        self.assertTrue(rows["avahi"]["canFix"])
        self.assertTrue(rows["avahi"]["fixRoot"])  # needs the password: confirmed first
        self.assertEqual(rows["avahi"]["fixCommand"], "systemctl enable --now avahi-daemon")
        self.assertFalse(rows["pipewire"]["fixRoot"])
        self.assertIn("sudo systemctl enable --now avahi-daemon", rows["avahi"]["fix"])
        self.assertEqual(rows["polkit"]["status"], "fail")  # not registered
        self.assertEqual(rows["goa"]["status"], "off")      # Google not connected

    def test_pipewire_without_its_pulseaudio_part_is_a_warning(self):
        self.assertEqual(self.rows()["pipewire"]["detail"], "PipeWire 1.6.0")
        row = self.rows(FAKE_DOWN="pactl")["pipewire"]
        self.assertEqual(row["status"], "warn")
        self.assertIn("pipewire-pulse", row["detail"])
        self.assertTrue(row["canFix"])
        # no pw-cli: pactl alone, as before
        row = self.rows(FAKE_DOWN="pw-cli")["pipewire"]
        self.assertEqual((row["status"], row["detail"]), ("ok", "PulseAudio (on PipeWire 1.6)"))
        self.assertEqual(self.rows(FAKE_DOWN="pw-cli,pactl")["pipewire"]["status"], "fail")

    def test_bluetooth_adapters_are_found_whatever_their_number(self):
        row = self.rows(FAKE_ADAPTERS="/org/bluez/hci1", FAKE_POWERED="/org/bluez/hci1")["bluetooth"]
        self.assertEqual((row["status"], row["detail"]), ("ok", "On"))
        self.assertEqual(self.rows(FAKE_ADAPTERS="/org/bluez/hci0", FAKE_POWERED="none")["bluetooth"]["status"], "off")
        row = self.rows(FAKE_ADAPTERS="")["bluetooth"]
        self.assertEqual((row["status"], row["detail"]), ("off", "No Bluetooth adapter found"))
        # the service isn't there at all: BlueZ isn't installed, and that's the fix
        row = self.rows(FAKE_DOWN="busctl:org.bluez")["bluetooth"]
        self.assertEqual(row["status"], "fail")
        self.assertIn("pacman -S bluez bluez-utils", row["fix"])
        self.assertFalse(row["canFix"])
        (self.sysroot / "usr/lib/bluetooth").mkdir(parents=True)
        (self.sysroot / "usr/lib/bluetooth/bluetoothd").write_text("")
        row = self.rows(FAKE_DOWN="busctl:org.bluez")["bluetooth"]
        self.assertEqual(row["detail"], "The Bluetooth service isn't running")
        self.assertTrue(row["canFix"])

    def test_a_hung_service_is_reported_and_doesnt_hold_the_rest(self):
        start = time.monotonic()
        rows = self.rows(FAKE_SLOW="nmcli")
        self.assertLess(time.monotonic() - start, 6)
        self.assertEqual(rows["networkmanager"]["status"], "fail")
        self.assertIn("may be hung", rows["networkmanager"]["detail"])
        self.assertEqual(rows["pipewire"]["status"], "ok")

    def test_versions(self):
        rows = self.rows(FAKE_PLUGIN="2", FAKE_HYPR="v0.58.0")
        self.assertEqual(rows["plugin"]["status"], "warn")
        self.assertEqual(rows["hyprland"]["status"], "warn")
        self.assertEqual(self.rows(FAKE_HYPR="v0.56.9")["hyprland"]["status"], "ok")
        self.assertEqual(self.rows(FAKE_HYPR="v0.57.2")["hyprland"]["status"], "ok")

    def test_the_glass_plugin_agrees_with_doctor(self):
        # a current build: loaded
        self.assertEqual(self.rows(FAKE_PLUGIN="6 shadow blur turned")["plugin"]["detail"], "Loaded (version 6)")
        # current, but this Hyprland has no pointer function to hook (system1's
        # real answer, 24 Nov): loaded, pointer boundaries off, said as a warning
        row = self.rows(FAKE_PLUGIN="6 shadow blur turned nohook:notfound")["plugin"]
        self.assertEqual(row["status"], "warn", row)
        self.assertIn("pointer boundaries are off", row["detail"])
        # an old build is still a warning in the Glass look
        self.assertEqual(self.rows(FAKE_PLUGIN="3 shadow")["plugin"]["status"], "warn")
        # the Material look doesn't use it: not loaded is off, not a problem
        self.env["XDG_CONFIG_HOME"] = str(self.home / ".config")
        cfg = self.home / ".config/tessera"
        cfg.mkdir(parents=True)
        (cfg / "config.json").write_text(json.dumps({"appearance": {"look": "material"}}))
        self.assertEqual(self.rows(FAKE_DOWN="hyprctl:tessera-glass")["plugin"]["status"], "off")
        (cfg / "config.json").write_text(json.dumps({"appearance": {"look": "glass"}}))
        self.assertEqual(self.rows(FAKE_DOWN="hyprctl:tessera-glass")["plugin"]["status"], "fail")

    def test_quickshell_versions_and_a_fix_that_is_true(self):
        self.assertEqual(self.rows(FAKE_QS="0.3.3")["quickshell"]["status"], "ok")  # newer than the minimum
        old = self.rows(FAKE_QS="0.2.1")["quickshell"]
        self.assertEqual(old["status"], "warn")
        self.assertIn("older than Tessera needs", old["detail"])
        self.assertIn("tools/build-quickshell.sh", old["fix"])  # (Software Update doesn't build it)
        self.assertNotIn("Software Update", old["fix"])
        # Tessera's own build, out of step with this Tessera: rebuild it
        own = self.home / ".local/share/tessera/quickshell/bin/qs"
        own.parent.mkdir(parents=True)
        own.symlink_to(self.bin / "fake")
        r = self.rows(FAKE_QS="0.3.1")["quickshell"]
        self.assertEqual(r["status"], "warn")
        self.assertIn("Rebuild it", r["fix"])
        self.assertEqual(self.rows()["quickshell"]["detail"], "0.3.2 (Tessera's own build)")

    def test_a_hyprland_newer_than_tested_says_so(self):
        r = self.rows(FAKE_HYPR="v0.58.0")["hyprland"]
        self.assertEqual(r["status"], "warn")
        self.assertIn("newer than Tessera is tested with (0.57.x)", r["detail"])
        self.assertIn("older than", self.rows(FAKE_HYPR="v0.55.1")["hyprland"]["detail"])

    def test_a_current_plugin_without_its_pointer_hook_isnt_called_old(self):
        r = self.rows(FAKE_PLUGIN="6 shadow blur turned nohook:failed")["plugin"]
        self.assertEqual(r["status"], "warn")
        self.assertIn("pointer boundaries are off", r["detail"])
        self.assertNotIn("older build", r["detail"])
        self.assertEqual(self.rows(FAKE_PLUGIN="6 shadow blur turned")["plugin"]["status"], "ok")
        self.assertIn("older build", self.rows(FAKE_PLUGIN="2")["plugin"]["detail"])

    def test_an_installed_shell_reads_compat_from_the_recorded_source(self):
        # (an installed copy has no compat.json next to it: the installer's
        # record of where Tessera came from leads to it)
        shell = self.home / ".config/quickshell/tessera/assets/scripts"
        shell.mkdir(parents=True)
        for name in ("health-check.py", "sharing-check.py", "tessera-root.py", "bug-report.py", "migrate-names.py"):
            (shell / name).write_text((SCRIPT.parent / name).read_text())
        (self.home / ".local/share/tessera").mkdir(parents=True)
        (self.home / ".local/share/tessera/source").write_text(str(ROOT) + "\n")
        out = subprocess.run([sys.executable, "-I", str(shell / "health-check.py"), "--shell-pid", "4242"],
                             env=dict(self.env, FAKE_HYPR="v0.58.0"), capture_output=True, text=True, timeout=20)
        rows = {r["id"]: r for r in json.loads(out.stdout)}
        self.assertEqual(rows["hyprland"]["status"], "warn")

    def test_iwd_beside_networkmanagers_own_wifi_is_turned_off(self):
        # (9 Dec: iwd left on beside NetworkManager's wpa_supplicant, both on one card)
        w = self.rows(FAKE_UNITS="iwd,NetworkManager", FAKE_NMCONF="[main]\nplugins=keyfile\n")["wifidaemons"]
        self.assertEqual(w["status"], "warn")
        self.assertTrue(w["canFix"])
        self.assertTrue(w["fixRoot"])
        self.assertEqual(w["fixCommand"], "systemctl disable --now iwd")
        # NetworkManager set to use iwd: that's the one that works
        self.assertEqual(self.rows(FAKE_UNITS="iwd,NetworkManager")["wifidaemons"]["status"], "ok")
        # one of them only
        for units in ("NetworkManager", "iwd"):
            self.assertEqual(self.rows(FAKE_UNITS=units, FAKE_NMCONF="")["wifidaemons"]["status"], "ok")

    def test_another_network_or_power_manager_is_off_not_broken(self):
        rows = self.rows(FAKE_DOWN="nmcli,busctl:ActiveProfile", FAKE_UNITS="iwd,wireplumber")
        nm = rows["networkmanager"]
        self.assertEqual(nm["status"], "off")
        self.assertEqual(nm["detail"], "Network managed by iwd; Tessera's Wi-Fi menus need NetworkManager")
        self.assertFalse(nm["canFix"])
        self.assertEqual(rows["profiles"]["status"], "fail")  # nothing else manages power: broken
        # (ConnMan, or dhcpcd for one card: Fix would have started NetworkManager on their connection)
        for unit, name in (("connman", "connman"), ("dhcpcd@*", "dhcpcd"), ("netctl@*", "netctl")):
            nm = self.rows(FAKE_DOWN="nmcli", FAKE_UNITS=unit)["networkmanager"]
            self.assertEqual((nm["status"], nm["canFix"]), ("off", False), unit)
            self.assertIn(f"managed by {name};", nm["detail"])
        # NetworkManager turned on (over iwd) but not running: still broken, with its fix
        rows = self.rows(FAKE_DOWN="nmcli", FAKE_UNITS="iwd,NetworkManager")
        self.assertEqual(rows["networkmanager"]["status"], "fail")
        self.assertEqual(rows["networkmanager"]["fixCommand"], "systemctl enable --now NetworkManager")
        # TLP installed: energy modes are its job
        (self.sysroot / "usr/bin").mkdir(parents=True)
        (self.sysroot / "usr/bin/tlp").write_text("")
        prof = self.rows(FAKE_DOWN="busctl:ActiveProfile")["profiles"]
        self.assertEqual((prof["status"], prof["detail"], prof["fix"], prof["canFix"]), ("off", "Managed by TLP", "", False))
        (self.sysroot / "usr/bin/tlp").unlink()
        prof = self.rows(FAKE_DOWN="busctl:ActiveProfile", FAKE_UNITS="auto-cpufreq,wireplumber")["profiles"]
        self.assertEqual((prof["status"], prof["detail"]), ("off", "Managed by auto-cpufreq"))

    def test_notifications_owned_by_another_program_is_a_warning(self):
        rows = self.rows(FAKE_SHELL_PID=str(os.getpid()))  # this test runner, not a Quickshell
        self.assertEqual(rows["notifications"]["status"], "warn")

    def test_a_console_in_another_layout_than_the_desktop(self):
        (self.sysroot / "etc").mkdir(parents=True)
        maps = self.sysroot / "usr/share/systemd"
        maps.mkdir(parents=True)
        (maps / "kbd-model-map").write_text("de-latin1\t\tde\tpc105\t-\t-\t-\nus\t\tus\tpc105\t-\t-\t-\n")
        conf = self.sysroot / "etc/vconsole.conf"
        cfg = self.home / ".config"
        for keymap, want in (("de-latin1", "warn"), ("us", "ok"), ("no-such", "ok")):
            conf.write_text(f"KEYMAP={keymap}\n")
            r = self.rows(XDG_CONFIG_HOME=str(cfg))["keyboard"]
            self.assertEqual(r["status"], want, keymap)
        # chosen once, by the system or here: nothing to say
        conf.write_text("KEYMAP=de-latin1\nXKBLAYOUT=us\n")
        self.assertEqual(self.rows(XDG_CONFIG_HOME=str(cfg))["keyboard"]["status"], "ok")
        conf.write_text("KEYMAP=de-latin1\n")
        (cfg / "hypr/tessera").mkdir(parents=True)
        (cfg / "tessera").mkdir(exist_ok=True)
        (cfg / "tessera/keyboard-layouts.lua").write_text("\n")
        self.assertEqual(self.rows(XDG_CONFIG_HOME=str(cfg))["keyboard"]["status"], "ok")

    def test_no_passkeys_row(self):
        # (Passkeys were removed, Nov 2026)
        self.assertNotIn("passkeys", self.rows())

    def test_fix_runs_only_known_user_level_commands(self):
        out = self.check("fix", "pipewire")
        self.assertEqual(json.loads(out.stdout)["ok"], True)
        calls = self.log.read_text()
        self.assertIn("systemctl --user restart pipewire pipewire-pulse wireplumber", calls)
        # system services only through pkexec, from the fixed list
        out = self.check("fix", "avahi")
        self.assertEqual(json.loads(out.stdout)["ok"], True)
        self.assertIn("pkexec systemctl enable --now avahi-daemon", self.log.read_text())
        out = self.check("fix", "rm -rf /")
        self.assertEqual(json.loads(out.stdout)["ok"], False)
        self.assertNotIn("rm", self.log.read_text())

    def test_firewall_and_pairing(self):
        rows = self.rows()
        self.assertEqual(rows["firewall"]["status"], "ok")  # no firewall here
        self.assertEqual(rows["btpairing"]["status"], "ok")
        (self.sysroot / "etc/ufw").mkdir(parents=True)
        (self.sysroot / "etc/ufw/ufw.conf").write_text("ENABLED=yes\n")
        (self.sysroot / "etc/bluetooth").mkdir(parents=True)
        (self.sysroot / "etc/bluetooth/main.conf").write_text("[General]\nExperimental = true\n")
        rows = self.rows()
        # ufw on, and no root helper to open sharing's ports yet: only an update helps
        self.assertEqual(rows["firewall"]["status"], "warn")
        self.assertIn("isn't installed", rows["firewall"]["detail"])
        self.assertEqual((rows["firewall"]["canFix"], rows["firewall"]["fixRoot"]), (False, False))
        self.assertEqual(rows["firewall"]["fix"], "Run Software Update once")
        self.assertEqual(rows["btpairing"]["status"], "warn")
        self.assertIn("--noplugin=rap,vcp,micp,mcp,bass", rows["btpairing"]["fixCommand"])
        # The helper installed: the shell opens them while you're visible
        helper = self.sysroot / "usr/lib/tessera/tessera-root"
        helper.parent.mkdir(parents=True)
        helper.write_text("#!/bin/sh\n")
        helper.chmod(0o755)
        sharing = ROOT / "shell/assets/scripts/sharing-check.py"
        ports = lambda *a, **env: subprocess.run([sys.executable, "-I", str(sharing), "ports", *a], env=dict(self.env, **env),
                                                 capture_output=True, text=True, timeout=20)
        self.assertEqual(ports("mdns,quickshare", "visible to Everyone").returncode, 0)
        self.assertIn(f"pkexec {helper} sharing-ports open mdns quickshare", self.log.read_text())
        self.assertEqual(self.rows()["firewall"]["detail"], "ufw: open now (visible to Everyone)")
        self.assertEqual(ports("none").returncode, 0)
        self.assertEqual(self.rows()["firewall"]["detail"], "ufw: opened while you're visible to others; closed now")
        # Refused: a warning, and the Fix button asks again
        self.assertEqual(ports("localsend", "visible to Everyone", FAKE_DOWN="pkexec").returncode, 1)
        row = self.rows()["firewall"]
        self.assertEqual((row["status"], row["canFix"]), ("warn", True))
        self.assertIn("didn't open", row["detail"])
        out = self.check("fix", "firewall")
        self.assertTrue(json.loads(out.stdout)["ok"], out.stdout)
        self.assertTrue(self.log.read_text().rstrip().endswith(f"pkexec {helper} sharing-ports open localsend"))
        self.assertEqual(self.rows()["firewall"]["status"], "ok")
        (self.sysroot / "etc/systemd/system/bluetooth.service.d").mkdir(parents=True)
        dropin = self.sysroot / "etc/systemd/system/bluetooth.service.d/tessera-no-rap.conf"
        # the first version left out only rap: phones still asked to pair
        dropin.write_text("[Service]\nExecStart=\nExecStart=/usr/lib/bluetooth/bluetoothd --noplugin=rap\n")
        self.assertEqual(self.rows()["btpairing"]["status"], "warn")
        dropin.write_text("[Service]\nExecStart=\nExecStart=/usr/lib/bluetooth/bluetoothd --noplugin=rap,vcp,micp,mcp,bass\n")
        self.assertEqual(self.rows()["btpairing"]["status"], "ok")

    def test_root_fixes_go_through_the_installed_helper(self):
        rows = self.rows(FAKE_MODE="fail")
        self.assertTrue(rows["avahi"]["fixPassword"])  # not installed yet: the password
        helper = self.sysroot / "usr/lib/tessera/tessera-root"
        helper.parent.mkdir(parents=True)
        # (the installed helper is this folder's, as Software Update leaves it)
        helper.write_bytes((ROOT / "shell/assets/scripts/tessera-root.py").read_bytes())
        helper.chmod(0o755)
        rows = self.rows(FAKE_MODE="fail")
        self.assertTrue(rows["avahi"]["fixRoot"])  # (still confirmed first)
        self.assertFalse(rows["avahi"]["fixPassword"])
        out = self.check("fix", "avahi")
        self.assertTrue(json.loads(out.stdout)["ok"], out.stdout)
        self.assertIn(f"pkexec {helper} fix avahi", self.log.read_text())
        self.assertNotIn("pkexec systemctl", self.log.read_text())
        # Settings → Sharing's fixes too (its "pairing" is the helper's "btpairing")
        sharing = ROOT / "shell/assets/scripts/sharing-check.py"
        p = subprocess.run([sys.executable, "-I", str(sharing), "fix", "pairing"], env=self.env, capture_output=True, text=True, timeout=20)
        self.assertTrue(json.loads(p.stdout)["ok"], p.stdout)
        self.assertIn(f"pkexec {helper} fix btpairing", self.log.read_text())
        p = subprocess.run([sys.executable, "-I", str(sharing), "status"], env=self.env, capture_output=True, text=True, timeout=20)
        self.assertTrue(json.loads(p.stdout)["passwordless"])
        # An older installed helper has older fixes (its firewall fix added
        # none of the newer rules): this folder's script, with the password
        helper.write_text("#!/bin/sh\n# an older helper\n")
        p = subprocess.run([sys.executable, "-I", str(sharing), "fix", "pairing"], env=self.env, capture_output=True, text=True, timeout=20)
        self.assertTrue(json.loads(p.stdout)["ok"], p.stdout)
        self.assertEqual(self.log.read_text().count(f"pkexec {helper} fix btpairing"), 1)
        p = subprocess.run([sys.executable, "-I", str(sharing), "status"], env=self.env, capture_output=True, text=True, timeout=20)
        self.assertFalse(json.loads(p.stdout)["passwordless"])

    def test_a_refused_password_says_so(self):
        out = self.check("fix", "avahi", FAKE_MODE="fail")
        self.assertEqual(json.loads(out.stdout)["ok"], False)
        self.assertIn("didn't work", json.loads(out.stdout)["error"])

    def runs(self):
        """Every check's rows over a set of broken systems"""
        (self.sysroot / "etc/ufw").mkdir(parents=True, exist_ok=True)
        (self.sysroot / "etc/ufw/ufw.conf").write_text("ENABLED=yes\n")
        (self.sysroot / "etc/bluetooth").mkdir(parents=True, exist_ok=True)
        (self.sysroot / "etc/bluetooth/main.conf").write_text("[General]\nExperimental = true\n")
        configs = [dict(FAKE_MODE="fail"), dict(FAKE_DOWN="pactl"), dict(FAKE_DOWN="pw-cli,pactl"), dict(FAKE_DOWN="busctl:org.bluez"),
                   dict(FAKE_ADAPTERS="/org/bluez/hci0", FAKE_POWERED="none"), dict(FAKE_PLUGIN="2", FAKE_HYPR="v0.58.0"),
                   dict(FAKE_PLUGIN="6 shadow nohook:notfound"), dict(FAKE_PLUGIN="6 nohook:failed"), dict(FAKE_HYPR="v0.55.1"),
                   dict(FAKE_QS="0.2.1"), dict(FAKE_SHELL_PID=str(os.getpid())), dict(FAKE_DOWN="busctl:FileChooser"),
                   dict(FAKE_DOWN="busctl:--activatable"), dict(FAKE_DOWN="nmcli,busctl:ActiveProfile", FAKE_UNITS="iwd,NetworkManager"),
                   dict(FAKE_DOWN="pgrep"), dict(FAKE_SLOW="nmcli"), dict(FAKE_SLOW="busctl")]
        yield {"google": True}, self.rows("--google", FAKE_MODE="fail").values()  # (Google connected: Online Accounts checked)
        for env in configs:
            yield env, self.rows(**env).values()

    def test_every_problem_has_a_remedy(self):
        seen = set()
        for env, rows in self.runs():
            for r in rows:
                for key, kind in SCHEMA.items():
                    self.assertIsInstance(r[key], kind, (r["id"], key))
                if r["status"] in ("warn", "fail"):
                    seen.add(r["id"])
                    self.assertTrue(r["canFix"] or r["page"] or r["steps"], (env, r["id"], r["detail"]))
                    self.assertTrue(all(isinstance(s, str) and s for s in r["steps"]), r["id"])
        # (the runs reach most checks' problems)
        self.assertGreaterEqual(len(seen), 18, seen)

    def test_remedy_pages_are_settings_pages(self):
        import re
        pages = settings_pages()
        self.assertIn("appearance/glass", pages)
        self.assertIn("sound", pages)
        named = set()
        for m in re.finditer(r'page="([^"]+)"(?: if \w+ else "([^"]+)")?', SCRIPT.read_text()):
            named |= {x for x in m.groups() if x}
        for env in (dict(FAKE_MODE="fail"), dict(FAKE_PLUGIN="6 nohook:failed")):
            named |= {r["page"] for r in self.rows(**env).values() if r["page"]}
        self.assertGreaterEqual(len(named), 8, named)
        for page in named:
            self.assertIn(page, pages, page)

    def test_the_pointer_hook_and_old_plugin_point_at_glass(self):
        r = self.rows(FAKE_PLUGIN="6 nohook:failed")["plugin"]
        self.assertEqual((r["status"], r["page"]), ("warn", "appearance/glass"))
        self.assertIn("log out and in", r["steps"][0])
        self.assertEqual(self.rows(FAKE_PLUGIN="2")["plugin"]["page"], "appearance/glass")
        self.assertEqual(self.rows(FAKE_MODE="fail")["plugin"]["page"], "appearance/glass")

    def test_remedies_fit_each_install_mode(self):
        # A bundle: nothing is built here; Software Update brings its plugin and helpers
        for mode in ("bundle", "git", "dev"):
            rows = self.rows(FAKE_MODE="fail", TESSERA_UPDATE_MODE=mode)
            plugin, old = rows["plugin"], self.rows(FAKE_PLUGIN="2", TESSERA_UPDATE_MODE=mode)["plugin"]
            hook = self.rows(FAKE_PLUGIN="6 nohook:failed", TESSERA_UPDATE_MODE=mode)["plugin"]
            self.assertEqual(hook["page"], "appearance/glass", mode)  # (the same in every mode: log out and in)
            if mode == "bundle":
                for r in (plugin, old):
                    self.assertEqual(r["page"], "update")
                    self.assertTrue(any("Software Update" in s for s in r["steps"]))
                    self.assertNotIn("rebuild", r["fix"].lower())
                    self.assertTrue(any("tessera-bundle.py" in s and " ensure" in s for s in r["steps"]))
            else:
                self.assertEqual((plugin["page"], old["page"]), ("appearance/glass", "appearance/glass"), mode)
                self.assertNotIn("tessera rebuild plugin", plugin["fix"] + old["fix"])  # (not a real command)
        # (the native helpers: built here, but never into a bundle's folder)
        native = self.rows(TESSERA_UPDATE_MODE="bundle")["native"]
        if native["status"] == "warn":
            self.assertFalse(native["canFix"])
            self.assertEqual(native["page"], "update")
        out = self.check("fix", "native", TESSERA_UPDATE_MODE="bundle")
        self.assertFalse(json.loads(out.stdout)["ok"])
        self.assertNotIn("build.sh", self.log.read_text() if self.log.exists() else "")

    def test_session_programs_start_again_only_when_none_runs(self):
        rows = self.rows(FAKE_DOWN="pgrep")
        self.assertTrue(rows["clipboard"]["canFix"])
        self.assertTrue(rows["hypridle"]["canFix"])
        out = self.check("fix", "clipboard", FAKE_DOWN="pgrep")
        self.assertTrue(json.loads(out.stdout)["ok"], out.stdout)
        self.assertRegex(self.log.read_text(), r"setsid -f \S*/clipboard-watch\.sh")
        # (24 Dec: the real pgrep found the fix's own sh, so it never
        # started anything. The words swapped: yours may be running)
        spec = importlib.util.spec_from_file_location("health_check_words", SCRIPT)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        text = mod.FIXES["clipboard"][2].replace("cliphist", "nobodyrunsthis").replace("setsid -f", "echo started; :").replace(">/dev/null 2>&1", "")
        found = subprocess.run(["sh", "-c", text], capture_output=True, text=True)
        self.assertEqual(found.stdout.strip(), "started")
        self.log.write_text("")
        self.check("fix", "clipboard")  # (one runs: nothing started)
        self.assertNotIn("setsid", self.log.read_text())
        self.check("fix", "hypridle", FAKE_DOWN="pgrep")
        self.assertIn("start-idle.sh", self.log.read_text())
        # (hypridle not installed: installing isn't a fix. Only the stand-ins
        # and Python on PATH, so the system's own hypridle isn't found)
        (self.bin / "hypridle").unlink()
        py = Path(self.tmp.name) / "py"
        py.mkdir()
        (py / "python3").symlink_to(sys.executable)
        r = self.rows(FAKE_DOWN="pgrep", PATH=f"{self.bin}:{py}")["hypridle"]
        self.assertFalse(r["canFix"])
        self.assertIn("pacman -S hypridle", r["steps"][0])

    def test_text_report_is_scrubbed(self):
        out = self.check("text", FAKE_MODE="fail")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertIn("need attention", out.stdout)
        self.assertNotIn(str(self.home), out.stdout)


class LoginFixError(unittest.TestCase):
    """The login Fix's error: words from boot-check's record, not its JSON (audit #788)"""
    def test_words_not_json(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("health_check_fix", SCRIPT)
        hc = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(hc)
        rec = {"ok": False, "problems": [{"id": "pam:greetd", "what": "greetd's PAM file has no password path"}],
               "found": [], "did": ["took out the fingerprint line"]}
        self.assertEqual(hc.login_fix_error(json.dumps(rec)),
                         "Still a problem: greetd's PAM file has no password path; Undone: took out the fingerprint line")
        self.assertEqual(hc.login_fix_error("not json"), "")
        self.assertEqual(hc.login_fix_error(""), "")
        self.assertEqual(hc.login_fix_error(json.dumps({"ok": False, "problems": [], "did": []})), "")
        self.assertNotIn("asks for your password)", " ".join(hc.LOGIN_STEPS))


if __name__ == "__main__":
    unittest.main()
