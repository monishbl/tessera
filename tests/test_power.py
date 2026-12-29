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
        self.assertFalse(guard.should_sleep(2, 5, 3))  # pending charge: plugged in

    def test_a_countdown_comes_before_every_sleep(self):
        D = guard.DISCHARGING
        what, due = guard.decide(3, D, 3, 100, None)
        self.assertEqual((what, due), ("warn", 100 + guard.WARN_S))
        self.assertEqual(guard.decide(3, D, 3, due - 1, due), ("warn", due))
        self.assertEqual(guard.decide(3, D, 3, due, due), ("sleep", due + guard.AGAIN_S))
        self.assertEqual(guard.decide(4, D, 3, 100, None), ("idle", None))

    def test_it_keeps_asking_at_the_same_percent(self):
        # (22 Dec: once per percent, so at 1% it stayed awake until it was dead)
        D, now, due, slept = guard.DISCHARGING, 0, None, []
        while now <= 300:
            what, due = guard.decide(1, D, 3, now, due)
            if what == "sleep":
                slept.append(now)
            now += guard.TICK_S
        self.assertEqual(slept, [30, 90, 150, 210, 270])

    def test_a_wake_starts_the_countdown_over(self):
        D = guard.DISCHARGING
        # (slept by the lid 2 s before the end: not 2 s after the wake)
        self.assertEqual(guard.decide(2, D, 3, 100, 102, woke=True), ("warn", 130))
        self.assertEqual(guard.decide(2, D, 3, 100, 90, woke=True), ("warn", 130))
        # (after its own sleep: the later time stands)
        self.assertEqual(guard.decide(2, D, 3, 100, 155, woke=True), ("wait", 155))

    def test_plugging_in_ends_it(self):
        self.assertEqual(guard.decide(1, 1, 3, 100, 90), ("idle", None))
        self.assertEqual(guard.decide(1, 5, 3, 100, 90), ("idle", None))

    def test_the_kernel_knows_it_charges_first(self):
        with tempfile.TemporaryDirectory() as t:
            def supply(name, **files):
                (Path(t) / name).mkdir(exist_ok=True)
                for k, v in files.items():
                    (Path(t) / name / k).write_text(v + "\n")
            self.assertFalse(guard.charging(t))
            supply("AC", type="Mains", online="1")
            supply("BAT0", type="Battery", status="Discharging")
            supply("hid-mouse", type="Battery", scope="Device", status="Charging")
            self.assertFalse(guard.charging(t))  # (a weak charger, a mouse: still draining)
            supply("BAT0", type="Battery", status="Charging")
            self.assertTrue(guard.charging(t))

    def test_a_charger_that_cant_keep_up(self):
        # (24 Dec: it slept again a minute after every wake, and said "Plug in")
        with tempfile.TemporaryDirectory() as t:
            for kind, online, there in (("Mains", "0", False), ("Mains", "1", True), ("USB", "1", True), ("Battery", "1", False)):
                (Path(t) / "x").mkdir(exist_ok=True)
                (Path(t) / "x/type").write_text(kind + "\n")
                (Path(t) / "x/online").write_text(online + "\n")
                self.assertEqual(guard.plugged_in(t), there)

        def run(level):
            weak, did = guard.WeakCharger(), []
            for now in range(0, 3600, guard.TICK_S):
                what = weak.look(level(now), now)
                if not did or did[-1][1] != what:
                    did.append((now, what))
            return did
        # just plugged in, it may not show as charging yet; then said, no sleep
        self.assertEqual(run(lambda now: 3), [(0, "wait"), (guard.SETTLE_S, "weak")])
        # a percent every 20 minutes: one sleep for each, a countdown first
        self.assertEqual(run(lambda now: 3 - now // 1200), [
            (0, "wait"), (20, "weak"), (1200, "warn"), (1230, "sleep"), (1235, "weak"), (2400, "warn"), (2430, "sleep"), (2435, "weak")])
        # hovering between two levels isn't falling
        self.assertEqual([w for _, w in run(lambda now: 3 - now // 600 % 2)].count("sleep"), 1)
        # already at 0 it can't fall any more: it still sleeps once, no loop
        self.assertEqual(run(lambda now: 0), [(0, "wait"), (20, "warn"), (50, "sleep"), (55, "weak")])
        # it wakes in the countdown (the lid): a whole one again
        weak = guard.WeakCharger()
        weak.look(3, 0), weak.look(2, 100)
        self.assertEqual(weak.look(2, 200, woke=True), "warn")
        self.assertEqual(weak.look(2, 230), "sleep")
        for left, held in ((30, []), (0, []), (0, ["Backup"])):
            said = guard.words(2, left, held, weak=True)
            self.assertIn("too weak", said)
            self.assertNotIn("lug in", said)
            self.assertEqual("leeping" in said, left > 0)

    def test_a_ups_doesnt_hide_the_battery_nor_stand_for_one(self):
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)

        def supply(name, **files):
            (d / name).mkdir()
            for k, v in files.items():
                (d / name / k).write_text(v + "\n")
        own = lambda: guard.own_battery(d)
        ups, bat = 3, 2
        supply("hidpp_battery_0", type="Battery", scope="Device", status="Discharging", capacity="2")
        supply("ups0", type="UPS", status="Discharging", capacity="3")
        # a desktop on its UPS, at 3%: no battery, no sleep
        self.assertIsNone(guard.reading(ups, 3.0, 2, True, own))
        self.assertIsNone(guard.reading(0, 0.0, 0, False, own))
        # a laptop on a UPS: its own battery, by the kernel (an empty bay left out)
        supply("BAT0", type="Battery", status="Discharging", capacity="4", charge_now="100000", charge_full="4000000", present="1")
        supply("BAT1", type="Battery", status="Unknown", capacity="0", present="0")
        self.assertEqual(guard.reading(ups, 100.0, 4, True, own), (2.5, 2))
        (d / "BAT0/status").write_text("Charging\n")
        self.assertEqual(guard.reading(ups, 100.0, 4, True, own)[1], 1)
        # as before: UPower's own word on its battery
        self.assertEqual(guard.reading(bat, 41.0, 2, True, own), (41.0, 2))
        self.assertIsNone(guard.reading(bat, 41.0, 2, False, own))
        self.assertIsNone(guard.reading(bat, None, 2, True, own))

    def test_no_countdown_to_a_sleep_that_cant_come(self):
        said = guard.cant_sleep(3)
        self.assertIn("can't sleep", said)
        self.assertNotIn("leeping in", said)

    def test_who_blocks_sleep(self):
        rows = [("sleep", "NetworkManager", "x", "delay", 0, 1), ("idle", "Tessera", "Caffeine", "block", 1000, 2),
                ("shutdown:sleep", "Backup", "x", "block", 1000, 3), ("sleep", "Backup", "y", "block", 1000, 3)]
        self.assertEqual(guard.blockers(rows), ["Backup"])
        self.assertIn("Backup keeps it awake", guard.words(2, 30, ["Backup"]))
        self.assertIn("sleeping in 30 seconds", guard.words(2, 30, []))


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
        # (24 Dec: through idle-action.sh, no longer the bare lock call: with the
        # shell down or restarting the bare call failed and it slept unlocked)
        self.assertIn("before_sleep_cmd = " + str(SCRIPTS / "idle-action.sh") + " before-sleep\n", conf)
        self.assertEqual(grace, "0")

    def fallback(self, locked, shell=False, action=("any", "lock"), hyprlock="exit 0"):
        """idle-action.sh with a lock command that never works, a Hyprland
        that says `locked`, and a shell of this session running or not: what
        ran, and whether the mark is there"""
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d, ignore_errors=True)
        (d / "bin").mkdir()
        for name, body in {"hyprctl": f"echo {locked}", "sleep": "exit 0", "pgrep": "exit 1", "hyprlock": f"echo hyprlock >> {d}/ran; {hyprlock}"}.items():
            (d / "bin" / name).write_text(f"#!/bin/sh\n{body}\n")
            (d / "bin" / name).chmod(0o755)
        (d / "idle").mkdir()
        (d / "idle/lock-command").write_text(f"echo asked >> {d}/ran; exit 1\n")
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(d / "idle"),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        if shell:
            p = subprocess.Popen(["bash", "-c", "read -r x", "tessera-ui", "--standalone"], env=env, stdin=subprocess.PIPE)
            self.addCleanup(p.wait)
            self.addCleanup(p.stdin.close)
            (d / "bin/pgrep").write_text(f'#!/bin/sh\n[ "$2" = tessera-ui ] && echo {p.pid} && exit 0\nexit 1\n')
        subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), *action], env=env, timeout=40)
        time.sleep(0.5)  # (hyprlock runs in the background)
        return (d / "ran").read_text().split(), (d / "tessera-locked-sig1").exists()

    def test_sleep_with_no_shell_locks_with_hyprlock(self):
        ran, _ = self.fallback("false", action=("before-sleep",))
        self.assertEqual(ran.count("hyprlock"), 1)

    def before_sleep(self, locked, shell, delay="t 5000000", ask="exec sleep 30"):
        """Seconds until hyprlock came up before a sleep, with real waits and
        logind's `delay`; None when it didn't (looked at for 6 s)"""
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d, ignore_errors=True)
        (d / "bin").mkdir()
        for name, body in {"hyprctl": f"echo {locked}", "pgrep": "exit 1", "busctl": f"echo {delay}",
                           "hyprlock": f"touch {d}/up; exec sleep 8"}.items():
            (d / "bin" / name).write_text(f"#!/bin/sh\n{body}\n")
            (d / "bin" / name).chmod(0o755)
        (d / "idle").mkdir()
        (d / "idle/lock-command").write_text(ask + "\n")
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(d / "idle"),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        if shell:
            p = subprocess.Popen(["bash", "-c", "read -r x", "tessera-ui", "--standalone"], env=env, stdin=subprocess.PIPE)
            self.addCleanup(p.wait)
            self.addCleanup(p.stdin.close)
            (d / "bin/pgrep").write_text(f'#!/bin/sh\n[ "$2" = tessera-ui ] && echo {p.pid} && exit 0\nexit 1\n')
        t = time.monotonic()
        run = subprocess.Popen(["bash", str(SCRIPTS / "idle-action.sh"), "before-sleep"], env=env, start_new_session=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            while time.monotonic() - t < 6:
                if (d / "up").exists():
                    return time.monotonic() - t
                time.sleep(0.05)
            return None
        finally:
            try:
                os.killpg(run.pid, 9)
            except ProcessLookupError:
                pass
            run.wait()

    def test_hyprlock_is_up_before_logind_stops_waiting(self):
        # (24 Dec: logind holds a sleep up for 5 s; hyprlock came after 8 s
        # with no shell and 25 s with a hung one, so it slept unlocked)
        none = self.before_sleep("false", shell=False, ask="exit 1")
        self.assertIsNotNone(none)
        self.assertLess(none, 3)
        hung = self.before_sleep("false", shell=True)
        self.assertIsNotNone(hung)
        self.assertLess(hung, 4.5)
        self.assertGreater(hung, 2)  # (a shell gets its chance first)
        # a shorter limit set in logind.conf is read
        self.assertLess(self.before_sleep("false", shell=True, delay="t 3000000") or 99, 2.5)

    def test_before_sleep_a_lock_a_shell_holds_gets_no_second_locker(self):
        self.assertIsNone(self.before_sleep("true", shell=True))
        self.assertIsNone(self.before_sleep("", shell=True))  # (Hyprland says nothing: it may hold one)

    def test_a_hyprlock_that_dies_while_locked_is_started_once_more(self):
        # (or nothing is left to type the password into)
        self.assertEqual(self.fallback("true", hyprlock="exit 1")[0].count("hyprlock"), 2)

    def test_a_lock_a_shell_holds_never_gets_a_second_locker(self):
        ran, mark = self.fallback("true", shell=True)
        self.assertNotIn("hyprlock", ran)
        self.assertGreater(ran.count("asked"), 17)  # (a shell that runs or starts is asked for longer)
        self.assertTrue(mark)
        # Hyprland says nothing: it may hold one
        self.assertNotIn("hyprlock", self.fallback("", shell=True)[0])

    def test_a_hung_shell_without_a_lock_gets_hyprlock(self):
        self.assertIn("hyprlock", self.fallback("false", shell=True)[0])

    def test_unlocking_hyprlock_takes_the_mark_back(self):
        # (or the next shell to start locked again, for nothing)
        self.assertFalse(self.fallback("false")[1])
        # it crashed: still locked, and the next shell takes it over
        self.assertTrue(self.fallback("false", hyprlock="exit 1")[1])

    def screens(self, lid, steps):
        """What hyprctl was asked by `steps`, with a laptop's own screen dark
        and an external one on"""
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "bin").mkdir()
        (d / "idle").mkdir()
        (d / "lid/LID0").mkdir(parents=True)
        (d / "lid/LID0/state").write_text(f"state:      {lid}\n")
        (d / "bin/hyprctl").write_text(f"""#!/bin/sh
if [ "$1" = monitors ]; then
    printf 'Monitor eDP-1 (ID 0):\\n\\tdpmsStatus: 0\\nMonitor DP-2 (ID 1):\\n\\tdpmsStatus: 1\\n'
else
    echo "$2" >> {d}/ran
fi
""")
        (d / "bin/hyprctl").chmod(0o755)
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(d / "idle"), TESSERA_LID_DIR=str(d / "lid"),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        for s in steps:
            subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), *s], env=env, check=True, timeout=10)
        self.assertFalse((d / "idle/lid-dark").exists())
        return (d / "ran").read_text().splitlines()

    def test_a_wake_leaves_the_screen_under_a_shut_lid_dark(self):
        every, off = 'hl.dsp.dpms({ action = "enable" })', 'hl.dsp.dpms({ action = "disable" })'
        one = 'hl.dsp.dpms({ action = "enable", monitor = "DP-2" })'
        self.assertEqual(self.screens("closed", [("any", "off"), ("any", "on")]), [off, one])
        self.assertEqual(self.screens("closed", [("after-sleep",)]), [one])
        self.assertEqual(self.screens("open", [("any", "off"), ("any", "on")]), [off, every])
        self.assertEqual(self.screens("open", [("after-sleep",)]), [every])

    def test_the_idle_dim_reaches_other_displays_through_the_shell(self):
        # (24 Dec: only a laptop's own screen dimmed)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "bin").mkdir()
        (d / "tessera").mkdir()
        for name in ("brightnessctl", "tessera-ui"):
            (d / "bin" / name).write_text('#!/bin/sh\necho "%s $*" >> "%s/ran"\n' % (name, d))
            (d / "bin" / name).chmod(0o755)
        idle = d / "idle"
        idle.mkdir()
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(idle),
                   XDG_RUNTIME_DIR=str(d), XDG_DATA_HOME=str(d / "none"), TESSERA_UI=str(d / "bin/tessera-ui"))

        def step(what):
            (d / "ran").write_text("")
            subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), "any", what], env=env, timeout=10)
            time.sleep(0.3)
            return (d / "ran").read_text()
        # no Rust shell answering: nothing asked
        self.assertNotIn("tessera-ui", step("dim"))
        sock = socket.socket(socket.AF_UNIX)
        self.addCleanup(sock.close)
        sock.bind(str(d / "tessera/ipc.sock"))
        self.assertIn("tessera-ui ipc call brightness dim", step("dim"))
        self.assertIn("tessera-ui ipc call brightness undim", step("undim"))

    def test_no_shell_to_lock_still_locks(self):
        # (audit #60: no shell answering meant sleeping unlocked)
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "bin").mkdir()
        # (24 Dec: the mark is looked at while hyprlock runs; unlocking it takes the mark back)
        (d / "bin/hyprlock").write_text("#!/bin/sh\nls %s/tessera-locked-sig1 > %s/mark\necho hyprlock \"$@\" >> %s/ran\n" % (d, d, d))
        (d / "bin/hyprlock").chmod(0o755)
        (d / "bin/sleep").write_text("#!/bin/sh\nexit 0\n")  # (no real waits)
        (d / "bin/sleep").chmod(0o755)
        idle = d / "idle"
        idle.mkdir()
        (idle / "lock-command").write_text("exit 1\n")
        env = dict(os.environ, PATH=f"{d}/bin:{os.environ['PATH']}", TESSERA_IDLE_DIR=str(idle),
                   XDG_RUNTIME_DIR=str(d), HYPRLAND_INSTANCE_SIGNATURE="sig1")
        subprocess.run(["bash", str(SCRIPTS / "idle-action.sh"), "any", "lock"], env=env, timeout=30)
        for _ in range(50):
            if (d / "ran").exists():
                break
            time.sleep(0.1)
        self.assertIn("tessera-locked-sig1", (d / "mark").read_text(), "the mark a restarted shell locks with")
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
        time.sleep(0.5)  # (hyprlock runs in the background)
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
        # (audit #97: an older shell's grace line; the lock still comes first.
        # 24 Dec: this wanted the bare lock call and no "before-sleep", which
        # was the way a grace used to skip the lock. before-sleep has always
        # locked since, and only it locks when no shell answers: now it's wanted)
        conf, grace = self.run_idle("ac lock 300\ngrace 60\n")
        self.assertEqual(grace, "60")
        self.assertIn("before_sleep_cmd = " + str(SCRIPTS / "idle-action.sh") + " before-sleep\n", conf)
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
        # (both a plug and USB-C, charging over USB-C)
        self.assertTrue(self.on_ac({"ADP1": {"type": "Mains", "online": "0"}, "ucsi-source-psy-1": {"type": "USB", "online": "1"}, "CMB0": bat}))
        # (a phone's or a mouse's own charger isn't the computer's)
        self.assertFalse(self.on_ac({"AC": {"type": "Mains", "online": "0"}, "mouse": {"type": "USB", "scope": "Device", "online": "1"}, "BAT0": bat}))
        self.assertTrue(self.on_ac({}))  # (a desktop)
        self.assertTrue(self.on_ac({"ups0": {"type": "UPS", "status": "Discharging"}}))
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
