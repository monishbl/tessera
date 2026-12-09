"""Battery & Power helpers: the per-app energy grouping, the critical
battery guard's decision, and the hypridle config start-idle.sh writes from
the Settings timers."""
import shutil
import importlib.util
import os
import subprocess
import tempfile
import time
import unittest
import socket
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "shell/assets/scripts"


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, file)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


energy = load("app_energy", SCRIPTS / "app-energy.py")
OLD = load("migrate_names_power", SCRIPTS / "migrate-names.py")  # (Tessera's old name)
guard = load("battery_guard", SCRIPTS / "battery-guard.py")


class AppEnergy(unittest.TestCase):
    def test_scopes_name_the_app(self):
        self.assertEqual(energy.scope_app("app-com.microsoft.VSCode-1964782.scope"), "com.microsoft.VSCode")
        self.assertEqual(energy.scope_app("app-flatpak-org.gimp.GIMP-123.scope"), "org.gimp.GIMP")
        self.assertEqual(energy.scope_app("app-firefox@abc.service"), "firefox")
        self.assertIsNone(energy.scope_app("session-c3.scope"))

    def test_random_unit_suffixes_dont_split_an_app(self):
        # (launchers add hex ids, not only numbers: every launch was an app of its own)
        self.assertEqual(energy.scope_app("app-tessera-terminal-089e5e9f.scope"), "tessera-terminal")
        self.assertEqual(energy.scope_app("app-tessera-terminal-1a2b3c4d5e6f.scope"), "tessera-terminal")
        self.assertEqual(energy.scope_app("app-Hyprland-kitty@0123abcd4567ef89.service"), "Hyprland-kitty")
        self.assertEqual(energy.scope_app("app-org.example.Editor-6f1c2a9e-1b2c-4d3e-8f9a-0b1c2d3e4f5a.scope"), "org.example.Editor")
        self.assertEqual(energy.scope_app("app-flatpak-org.example.Viewer-89abcdef01.scope"), "org.example.Viewer")
        # a launch of the same app twice is one app
        a = energy.scope_app("app-tessera-terminal-089e5e9f.scope")
        b = energy.scope_app("app-tessera-terminal-77c01d2b.scope")
        self.assertEqual(a, b)

    def test_names_that_look_like_hex_stay_apart(self):
        # words made of a-f, short hex, and a name's own version stay part of the name
        self.assertEqual(energy.scope_app("app-org.example.cafe.scope"), "org.example.cafe")
        self.assertEqual(energy.scope_app("app-my-facade.scope"), "my-facade")
        self.assertEqual(energy.scope_app("app-tool-beef.scope"), "tool-beef")
        self.assertEqual(energy.scope_app("app-game-2d.scope"), "game-2d")  # (too short for an id)
        self.assertNotEqual(energy.scope_app("app-org.example.Mail-089e5e9f.scope"), energy.scope_app("app-org.example.Chat-089e5e9f.scope"))
        self.assertEqual(energy.scope_app("app-deadbeef-cafe-12.scope"), "deadbeef-cafe")

    def test_grouping_by_scope_window_and_top_process(self):
        # pid: (ppid, start, ticks, comm, cgroup)
        procs = {
            10: (1, 1, 0, "Hyprland", "session-c3.scope"),
            20: (10, 2, 0, "zen-bin", "session-c3.scope"),     # owns a window
            21: (20, 3, 0, "Isolated Web Co", "session-c3.scope"),
            30: (1, 4, 0, "code", "app-com.microsoft.VSCode-5.scope"),
            31: (30, 5, 0, "code", "app-com.microsoft.VSCode-5.scope"),
            40: (10, 6, 0, "qs", "session-c3.scope"),
        }
        keys = energy.group(procs, {20: "zen"})
        self.assertEqual(keys[20], "class:zen")
        self.assertEqual(keys[21], "class:zen")  # a helper of the browser counts as the browser
        self.assertEqual(keys[31], "app:com.microsoft.VSCode")
        self.assertEqual(keys[40], "proc:qs")      # below the session: its own
        self.assertEqual(keys[10], "proc:Hyprland")

    def test_deltas_count_growth_and_skip_a_reused_pid(self):
        boot = time.time() - float(open("/proc/uptime").read().split()[0])
        since = time.time() - 300
        tick = energy.TICK
        old_start = int((since - boot - 1000) * tick)  # long before the last look
        new_start = int((since - boot + 10) * tick)    # after it
        prev = {"5": [old_start, 100], "6": [old_start, 50]}
        procs = {
            5: (1, old_start, 160, "a", ""),   # same process: +60
            6: (1, new_start, 30, "b", ""),    # pid reused by a new process: all 30
            7: (1, old_start, 999, "c", ""),   # running before the first look, unseen: skipped
        }
        d = energy.deltas(prev, procs, {5: "app:a", 6: "app:b", 7: "app:c"}, since)
        self.assertEqual(d, {"app:a": 60, "app:b": 30})

    def test_top_keeps_an_hour_and_drops_trivia(self):
        now = 10_000.0
        tick = energy.TICK
        ring = [{"t": now - 4000, "apps": {"app:old": 999 * tick}},
                {"t": now - 600, "apps": {"app:a": 30 * tick, "app:b": 0.5 * tick}}]
        out = energy.top(ring, {"app:a": 10 * tick}, now)
        self.assertEqual(out, [{"key": "app:a", "seconds": 40.0, "share": 98.8}])  # (b's half second counts in the whole)

    def test_shares_are_of_all_the_cpu_time_counted(self):
        tick = energy.TICK
        out = energy.ranked({"app:a": 30 * tick, "app:b": 10 * tick, "proc:x": 0.5 * tick})
        self.assertEqual([o["key"] for o in out], ["app:a", "app:b"])
        self.assertAlmostEqual(out[0]["share"], 74.1, places=1)  # (the trivia counts in the whole)
        self.assertEqual(energy.ranked({}), [])

    def test_a_day_of_hours_and_a_week_of_days_are_kept(self):
        tick = energy.TICK
        now = time.mktime((2026, 12, 9, 12, 30, 0, 0, 0, -1))
        state = {}
        # nine days, a look a day at noon (each day's own date)
        for back in range(8, -1, -1):
            hours, days = energy.keep(state, {"app:a": 60 * tick}, now - back * energy.DAY)
            state = {"hours": hours, "days": days}
        self.assertEqual(len(state["days"]), energy.WEEK_DAYS)
        self.assertEqual(sorted(state["days"])[-1], "2026-12-09")
        self.assertEqual(sorted(state["days"])[0], "2026-12-03")
        self.assertEqual(list(state["hours"]), [str(energy.hour_of(now))])  # (older hours gone)
        # two more looks this hour add up; one an hour later starts its own
        hours, days = energy.keep(state, {"app:b": 30 * tick}, now + 60)
        hours, days = energy.keep({"hours": hours, "days": days}, {"app:a": 30 * tick}, now + energy.HOUR)
        state = {"hours": hours, "days": days}
        self.assertEqual(len(state["hours"]), 2)
        self.assertEqual(state["days"]["2026-12-09"], {"app:a": 90 * tick, "app:b": 30 * tick})

    def test_spans_report_the_day_and_the_week(self):
        tick = energy.TICK
        now = time.mktime((2026, 12, 9, 12, 30, 0, 0, 0, -1))
        state = {
            "hours": {str(energy.hour_of(now)): {"app:a": 60 * tick},
                      str(energy.hour_of(now - 2 * energy.DAY)): {"app:old": 999 * tick}},
            "days": {"2026-12-09": {"app:a": 60 * tick}, "2026-12-07": {"app:b": 180 * tick}},
        }
        out = energy.spans(state, {"app:a": 60 * tick}, now)
        self.assertEqual(out["day"], [{"key": "app:a", "seconds": 120.0, "share": 100.0}])
        self.assertEqual([o["key"] for o in out["week"]], ["app:b", "app:a"])
        self.assertEqual(out["week"][0]["share"], 60.0)
        self.assertEqual(out["dayHours"], 1)
        self.assertEqual(out["weekDays"], 2)


class BatteryGuard(unittest.TestCase):
    def test_sleeps_only_on_battery_at_three_percent(self):
        self.assertTrue(guard.should_sleep(3, guard.DISCHARGING, 3))
        self.assertTrue(guard.should_sleep(1, guard.EMPTY, 3))
        self.assertFalse(guard.should_sleep(4, guard.DISCHARGING, 3))
        self.assertFalse(guard.should_sleep(2, 1, 3))  # charging

    def test_guard_acts_again_after_a_wake_on_an_empty_battery(self):
        D = guard.DISCHARGING
        now, at = guard.decide(3, D, 3, None)
        self.assertTrue(now)
        self.assertEqual(guard.decide(3, D, 3, None), (True, None))  # (the sleep failed: tried again)
        at = 3  # (it slept at 3%)
        self.assertEqual(guard.decide(3, D, 3, at), (False, 3))  # (same level: once)
        now, at = guard.decide(2, D, 3, at)  # (woken, still draining)
        self.assertTrue(now)
        self.assertEqual(guard.decide(5, 1, 3, 2), (False, None))  # (charging resets)
        self.assertEqual(guard.decide(4, D, 3, None), (False, None))


SHIPPED_HYPRIDLE = """# @OLD@ idle behaviour: lock at 5 min, screen off at 10, sleep at 30.
# Locking goes through the shell's own lock screen.

# lock_cmd and before_sleep_cmd are added by shell/assets/scripts/start-idle.sh
# when it starts hypridle: they name this shell (its own qs and folder), which
# a fixed file can't.
general {
    after_sleep_cmd = hyprctl dispatch 'hl.dsp.dpms({ action = "enable" })'
    inhibit_sleep = 3
    ignore_dbus_inhibit = false
}

listener {
    timeout = 300
    on-timeout = loginctl lock-session
}

listener {
    timeout = 600
    on-timeout = hyprctl dispatch 'hl.dsp.dpms({ action = "disable" })'
    on-resume = hyprctl dispatch 'hl.dsp.dpms({ action = "enable" })'
}

listener {
    timeout = 1800
    on-timeout = systemctl suspend
}
""".replace("@OLD@", OLD.OLD_DISPLAY_NAME)


class IdleConfig(unittest.TestCase):
    def run_idle(self, listeners, own=None):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d)
            (p / "bin").mkdir()
            (p / "config/tessera").mkdir(parents=True)
            (p / "config/tessera/idle-listeners").write_text(listeners)
            if own is not None:
                (p / "config/hypr").mkdir(parents=True)
                (p / "config/hypr/hypridle.conf").write_text(own)
            stub = p / "bin/hypridle"
            stub.write_text('#!/bin/sh\ncat "$2" > "$IDLE_CAPTURE"\n')
            stub.chmod(0o755)
            env = dict(os.environ, PATH=str(p / "bin") + ":" + os.environ["PATH"], TESSERA_SANDBOX="1", TESSERA_TTY="1",
                       XDG_RUNTIME_DIR=d, XDG_CONFIG_HOME=str(p / "config"), HYPRLAND_INSTANCE_SIGNATURE="fixture",
                       IDLE_CAPTURE=str(p / "captured"))
            subprocess.run(["bash", str(SCRIPTS / "start-idle.sh"), "qs"], env=env, check=True, timeout=5)
            return (p / "captured").read_text(), (p / "tessera-idle-fixture/grace").read_text().strip()

    def test_settings_timers_become_listeners(self):
        conf, grace = self.run_idle("battery dim 120\nac off 600\nbattery sleep 900\nnonsense line\nac lock x\ngrace 0\n")
        self.assertIn("timeout = 120\n    on-timeout = " + str(SCRIPTS / "idle-action.sh") + " battery dim", conf)
        self.assertIn("on-resume = " + str(SCRIPTS / "idle-action.sh") + " any undim", conf)
        self.assertIn("ac off\n    on-resume = " + str(SCRIPTS / "idle-action.sh") + " any on", conf)
        self.assertIn("battery sleep", conf)
        self.assertNotIn("nonsense", conf)
        self.assertNotIn("ac lock x", conf)
        self.assertIn("before_sleep_cmd = QS=qs " + str(SCRIPTS / "shell-ipc.sh") + " call lock lock", conf)  # no grace: locked before sleeping
        self.assertEqual(grace, "0")

    def test_no_shell_to_lock_still_locks(self):
        # (audit #60: no shell answering meant sleeping unlocked)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "bin").mkdir()
        (d / "bin/hyprlock").write_text("#!/bin/sh\necho hyprlock \"$@\" >> %s/ran\n" % d)
        (d / "bin/hyprlock").chmod(0o755)
        (d / "bin/sleep").write_text("#!/bin/sh\nexit 0\n")  # (no real waits)
        (d / "bin/sleep").chmod(0o755)
        idle = d / "idle"
        idle.mkdir()
        (idle / "lock-command").write_text("exit 1\n")
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(idle),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), "any", "lock"], env=env, timeout=30)
        self.assertTrue((d / "tessera-locked-sig1").exists(), "the mark a restarted shell locks with")
        self.assertIn("hyprlock --immediate", (d / "ran").read_text())

    def test_a_lock_command_the_shell_doesnt_know_still_locks_at_once(self):
        # (audit #563: exit 3, the shell answered but has no such command; it
        # used to look like success. No retries, no restart mark: hyprlock)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "bin").mkdir()
        (d / "bin/hyprlock").write_text("#!/bin/sh\necho hyprlock \"$@\" >> %s/ran\n" % d)
        (d / "bin/hyprlock").chmod(0o755)
        (d / "bin/sleep").write_text("#!/bin/sh\necho sleep >> %s/ran\n" % d)
        (d / "bin/sleep").chmod(0o755)
        idle = d / "idle"
        idle.mkdir()
        (idle / "lock-command").write_text("echo asked >> %s/ran; exit 3\n" % d)
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(idle),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), "any", "lock"], env=env, timeout=30)
        ran = (d / "ran").read_text().split("\n")
        self.assertEqual(ran.count("asked"), 1)
        self.assertIn("hyprlock --immediate", ran)
        self.assertFalse((d / "tessera-locked-sig1").exists())

    def test_shell_ipc_passes_on_and_says_an_unknown_command(self):
        # (tessera-ui ipc call exits 3 for a target or function the shell
        # doesn't have: shell-ipc.sh exits 3 too, never tries the QML shell
        # as it does for 1, and says so in a notification)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        run = d / "run"
        (run / "tessera").mkdir(parents=True)
        sock = socket.socket(socket.AF_UNIX)
        sock.bind(str(run / "tessera/ipc.sock"))
        self.addCleanup(sock.close)
        ui = d / "tessera-ui"
        ui.write_text("#!/bin/sh\necho \"tessera-ui ipc: the shell has no such command: $3 $4\" >&2\nexit 3\n")
        ui.chmod(0o755)
        (d / "bin").mkdir()
        (d / "bin/notify-send").write_text("#!/bin/sh\nprintf '%%s\\n' \"$@\" >> %s/notified\n" % d)
        (d / "bin/notify-send").chmod(0o755)
        (d / "bin/qs").write_text("#!/bin/sh\necho qs >> %s/qs\n" % d)
        (d / "bin/qs").chmod(0o755)
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", XDG_RUNTIME_DIR=str(run), TESSERA_UI=str(ui),
                   TESSERA_STANDALONE="1", QS="qs")
        r = subprocess.run(["bash", str(SCRIPTS / "shell-ipc.sh"), "call", "lokc", "lock"], env=env, timeout=20,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn("no such command: lokc lock", r.stderr)
        self.assertIn("lokc lock", (d / "notified").read_text())
        self.assertFalse((d / "qs").exists())

    def test_a_grace_no_longer_skips_the_lock_before_sleep(self):
        # (audit #97: an older shell's grace line; the lock still comes first)
        conf, grace = self.run_idle("ac lock 300\ngrace 60\n")
        self.assertEqual(grace, "60")
        self.assertIn("before_sleep_cmd = QS=qs " + str(SCRIPTS / "shell-ipc.sh") + " call lock lock", conf)
        self.assertNotIn("before-sleep", conf)
        self.assertIn("after_sleep_cmd = " + str(SCRIPTS / "idle-action.sh") + " after-sleep", conf)

    def test_before_sleep_from_an_older_config_locks(self):
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        idle = d / "idle"
        idle.mkdir()
        (idle / "grace").write_text("300\n")
        (idle / "lock-command").write_text("echo locked >> %s/ran\n" % d)
        env = dict(os.environ, TESSERA_IDLE_DIR=str(idle), XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), "before-sleep"], env=env, timeout=10)
        self.assertEqual((d / "ran").read_text().strip(), "locked")

    def test_a_shell_folder_with_a_space_is_quoted(self):
        # (audit #793: hypridle runs the line through sh -c)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        shell = d / "my shell"
        shutil.copytree(SCRIPTS, shell / "assets/scripts")
        (d / "bin").mkdir()
        (d / "bin/hypridle").write_text('#!/bin/sh\ncat "$2" > "$IDLE_CAPTURE"\n')
        (d / "bin/hypridle").chmod(0o755)
        (d / "config/tessera").mkdir(parents=True)
        (d / "config/tessera/idle-listeners").write_text("battery dim 120\n")
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_SANDBOX="1", TESSERA_TTY="1",
                   XDG_RUNTIME_DIR=str(d), XDG_CONFIG_HOME=str(d / "config"), HYPRLAND_INSTANCE_SIGNATURE="fixture",
                   IDLE_CAPTURE=str(d / "captured"))
        subprocess.run(["bash", str(shell / "assets/scripts/start-idle.sh"), "qs"], env=env, check=True, timeout=5)
        conf = (d / "captured").read_text()
        quoted = str(shell / "assets/scripts/idle-action.sh").replace(" ", "\\ ")
        self.assertIn("on-timeout = " + quoted + " battery dim", conf)
        self.assertIn("after_sleep_cmd = " + quoted + " after-sleep", conf)

    def on_ac(self, supplies):
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        for name, files in supplies.items():
            (d / name).mkdir()
            for k, v in files.items():
                (d / name / k).write_text(v + "\n")
        script = ('source <(sed -n "/^on_ac()/,/^}/p" %s); on_ac' % (SCRIPTS / "idle-action.sh"))
        r = subprocess.run(["bash", "-c", script], env=dict(os.environ, TESSERA_POWER_SUPPLY_DIR=str(d)), timeout=10)
        return r.returncode == 0

    def test_usb_c_only_laptops_know_when_on_battery(self):
        bat = {"type": "Battery", "status": "Discharging"}
        self.assertFalse(self.on_ac({"ucsi-source-psy-1": {"type": "USB", "online": "0"}, "BAT0": bat}))
        self.assertTrue(self.on_ac({"ucsi-source-psy-1": {"type": "USB", "online": "1"}, "BAT0": bat}))
        self.assertTrue(self.on_ac({"BAT0": {"type": "Battery", "status": "Charging"}}))
        self.assertFalse(self.on_ac({"AC": {"type": "Mains", "online": "0"}, "BAT0": bat}))
        self.assertTrue(self.on_ac({"AC": {"type": "Mains", "online": "1"}, "BAT0": bat}))
        self.assertTrue(self.on_ac({}))  # (a desktop)
        # (a mouse's battery isn't the computer's)
        self.assertTrue(self.on_ac({"hidpp_battery_0": {"type": "Battery", "scope": "Device", "status": "Discharging"}}))

    def test_your_own_hypridle_conf_still_wins(self):
        conf, _ = self.run_idle("ac sleep 60\n", own="listener {\n timeout = 1234\n}\n")
        self.assertIn("timeout = 1234", conf)
        self.assertNotIn("ac sleep", conf)

    def test_the_copy_an_old_installer_put_there_isnt_yours(self):
        # (the last hypr/hypridle.conf shipped under Tessera's old name, which install.sh copied in)
        conf, _ = self.run_idle("ac sleep 60\n", own=SHIPPED_HYPRIDLE)
        self.assertIn("ac sleep", conf)
        self.assertNotIn("loginctl lock-session", conf)
        # one line changed: it's yours
        conf, _ = self.run_idle("ac sleep 60\n", own=SHIPPED_HYPRIDLE.replace("timeout = 300", "timeout = 301"))
        self.assertIn("timeout = 301", conf)
        self.assertNotIn("ac sleep", conf)


if __name__ == "__main__":
    unittest.main()
