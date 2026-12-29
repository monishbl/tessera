#!/usr/bin/env python3
"""Puts the computer to sleep when the battery is about to run out.

Settings → Battery & Power → Critical battery. The shell warns at 10% and
5% (with Sleep now); this guard is what makes sure the computer sleeps at
3% on battery even if the shell has crashed or isn't running, and even with
Caffeine on (that only holds off idle sleep, not this). Sleep, never
hibernate. It counts down 30 seconds where you can see it first, so plugging
in, or being at the keyboard after a wake, always comes before the sleep.

It runs as a systemd user service (tessera-battery-guard.service, installed by
battery-guard-install.sh) and only reacts: UPower tells it when the battery
changes (PropertiesChanged on its display device), so it costs nothing in
between. From the level down, on battery, it looks every 5 seconds and keeps
asking logind, a minute apart, until it's plugged in: after a wake too,
whatever the percent (22 Dec: it asked once per percent, woke by itself at the
last one, and stayed awake until the battery was dead).

With a charger that can't keep up (plugged in, still draining) it says so,
and sleeps only when the level has fallen further since: once a percent, never
every minute (24 Dec).

A program that blocks sleep (an inhibitor in block mode) refuses this too:
only an administrator may sleep past one (logind's suspend-ignore-inhibit).
So the warning names the program, and it's asked again every minute. UPower's
own critical action (as root, once, at its own lower level) isn't held off.

  battery-guard.py [--sleep-at 3]
  battery-guard.py --check <percent> <state>    (the decision only, for tests)
"""
import argparse
import sys
import time
from pathlib import Path

UPOWER = "org.freedesktop.UPower"
DISPLAY = "/org/freedesktop/UPower/devices/DisplayDevice"
DEVICE = "org.freedesktop.UPower.Device"
DISCHARGING = 2  # UPower's state for "on battery, draining"
BATTERY = 2  # UPower's type for one (1: line power, 3: a UPS, 0: not said)
EMPTY = 3  # (5 is "pending charge": plugged in, never a reason to sleep)
WARN_S = 30  # the countdown you see before a sleep
AGAIN_S = 60  # between two tries (a clock that stands still while asleep)
TICK_S = 5
SETTLE_S = 20  # a charger just plugged in may take this long to show as charging


def should_sleep(percent, state, sleep_at):
    """On battery (draining or empty) and at or under the level."""
    return state in (DISCHARGING, EMPTY) and 0 <= percent <= sleep_at


def decide(percent, state, sleep_at, now, due, woke=False):
    """(what to do, when the next sleep is due). `now` and `due` are on the
    monotonic clock; due is None until the level is reached. What to do:
    "idle" (plugged in, or above the level), "wait", "warn" (the countdown
    shows) or "sleep". `woke`: it slept since the last look, so a countdown
    from before that sleep starts over."""
    if not should_sleep(percent, state, sleep_at):
        return "idle", None
    if due is None:
        due = now + WARN_S
    elif woke:
        due = max(due, now + WARN_S)
    if now >= due:
        return "sleep", now + AGAIN_S
    return ("warn" if due - now <= WARN_S else "wait"), due


class WeakCharger:
    """What to do while a charger is in and the battery drains all the same,
    at or under the level: "wait" (just plugged in), "weak" (said, no sleep),
    "warn" (the countdown) or "sleep". It sleeps only once the level has
    really fallen since it was plugged in, or since its last sleep."""

    def __init__(self):
        self.since = self.level = self.due = None

    def look(self, percent, now, woke=False):
        if self.since is None:
            # (from 0 it can't fall: it counts as fallen, so it still sleeps once)
            self.since, self.level = now, max(percent, 1)
        if now - self.since < SETTLE_S:
            return "wait"
        fell = self.level - percent
        # (a percent; under two, half of what was left)
        if fell <= 0 or fell < min(1, self.level / 2):
            self.due = None
            return "weak"
        if self.due is None or woke:
            self.due = now + WARN_S
        if now < self.due:
            return "warn"
        self.level, self.due = percent, None
        return "sleep"


def plugged_in(folder="/sys/class/power_supply"):
    """A charger is in, whatever the battery does (as idle-action.sh on_ac)"""
    for d in Path(folder).glob("*"):
        try:
            if (d / "type").read_text().strip().startswith(("Mains", "USB", "Wireless")) and (d / "online").read_text().strip() == "1":
                return True
        except OSError:
            continue
    return False


def charging(folder="/sys/class/power_supply"):
    """The kernel says the computer's battery charges or is full: UPower can
    still have the reading from before a sleep (23 Dec: plugged in, woke, and
    slept again at once)."""
    for d in Path(folder).glob("*"):
        try:
            if (d / "type").read_text().strip() != "Battery":
                continue
            scope = d / "scope"  # (a mouse's or headphones' battery: Device)
            if scope.exists() and scope.read_text().strip() == "Device":
                continue
            if (d / "status").read_text().strip() in ("Charging", "Full"):
                return True
        except OSError:
            continue
    return False


def own_battery(folder="/sys/class/power_supply"):
    """(percent, UPower's state) of the computer's own batteries as the kernel
    has them, or None without one (as power_supply.rs summary and state)"""
    bats = []
    for d in Path(folder).glob("*"):
        def text(name):
            try:
                return (d / name).read_text().strip()
            except OSError:
                return ""
        if text("type") != "Battery" or text("scope") == "Device" or text("present") == "0":
            continue
        try:
            level = float(text("capacity"))
        except ValueError:
            continue
        for kind in ("energy", "charge"):
            try:
                now, full = float(text(kind + "_now")), float(text(kind + "_full"))
                break
            except ValueError:
                now = full = 0
        bats.append((level, now, full, text("status")))
    if not bats:
        return None
    if all(full > 0 for _, _, full, _ in bats):
        percent = 100 * sum(b[1] for b in bats) / sum(b[2] for b in bats)
    else:
        percent = sum(b[0] for b in bats) / len(bats)
    said = [b[3] for b in bats]
    state = 1 if "Charging" in said else DISCHARGING if "Discharging" in said else 4 if set(said) == {"Full"} else 0
    return min(percent, 100), state


def reading(kind, percent, state, present, own=own_battery):
    """(percent, state) to go by, or None: no battery of the computer's. With
    a UPS on USB, UPower's display device is the UPS and the batteries are
    left out of it (up-daemon.c): the kernel's own are read then, and a
    desktop's UPS is never a reason to sleep (29 Dec)"""
    if kind is not None and kind != BATTERY:
        return own()
    if percent is None or state is None or present is False:
        return None
    return percent, state


def blockers(inhibitors):
    """Who blocks sleep, from logind's ListInhibitors: names, no doubles"""
    names = [who for what, who, _why, mode, _uid, _pid in inhibitors
             if mode.startswith("block") and "sleep" in what.split(":")]
    return list(dict.fromkeys(n or "a program" for n in names))


def words(percent, left, held_by, weak=False):
    """The countdown's line (left: seconds, 0: no sleep coming; held_by: who
    refused the last try; weak: a charger is in, but it can't keep up)"""
    if weak:
        if left:
            return f"{percent:.0f}% left · the charger is too weak to keep up. Sleeping in {left} seconds"
        if held_by:
            return f"{percent:.0f}% left · the charger is too weak, and {', '.join(held_by[:2])} keeps it awake. Quit it or use a stronger charger"
        return f"{percent:.0f}% left and falling · the charger is too weak to keep up. Use a stronger one, or close what you don't need"
    if held_by:
        return f"{percent:.0f}% left · {', '.join(held_by[:2])} keeps it awake. Quit it or plug in now"
    return f"{percent:.0f}% left · sleeping in {left} seconds. Plug in to stay awake"


def cant_sleep(percent):
    """The line where logind says there's no sleep (CanSuspend "na" or "no")"""
    return f"{percent:.0f}% left · this computer can't sleep. Plug in, or save your work and shut it down"


def slept_for():
    """Seconds this computer has been asleep since it started"""
    return time.clock_gettime(time.CLOCK_BOOTTIME) - time.clock_gettime(time.CLOCK_MONOTONIC)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--sleep-at", type=float, default=3)
    ap.add_argument("--check", nargs=2, type=float, metavar=("PERCENT", "STATE"))
    args = ap.parse_args()
    if args.check:
        print("sleep" if should_sleep(args.check[0], int(args.check[1]), args.sleep_at) else "wait")
        return 0

    try:
        import gi
        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
    except (ImportError, ValueError, AttributeError) as e:
        print(f"battery-guard needs python-gobject ({e})", file=sys.stderr)
        return 1

    bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
    device = Gio.DBusProxy.new_sync(bus, Gio.DBusProxyFlags.NONE, None, UPOWER, DISPLAY, DEVICE)
    st = {"due": None, "asleep": slept_for(), "timer": 0, "shown": None, "id": 0, "held_by": [], "weak": None}
    try:
        session = Gio.bus_get_sync(Gio.BusType.SESSION)
    except GLib.Error:
        session = None

    def notes(method, args, done=None):
        # Never waited for: a frozen notification server, or none at all, must
        # not stop the sleep (audit #96)
        if session is not None:
            session.call("org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications",
                         method, args, None, Gio.DBusCallFlags.NONE, 5000, None, done)

    def told(conn, res):
        try:
            st["id"] = conn.call_finish(res).unpack()[0]
        except GLib.Error:
            pass

    def say(body):
        # (the shell's own "Battery empty" says the same: power_policy.rs
        # battery_alert; while this guard runs, it's the only one that does;
        # one live entry with the shell's battery alerts: x-tessera-key, live.rs)
        if body == st["shown"]:
            return
        st["shown"] = body
        hints = {"urgency": GLib.Variant("y", 2), "x-tessera-key": GLib.Variant("s", "battery"), "x-tessera-severity": GLib.Variant("i", 3)}
        notes("Notify", GLib.Variant("(susssasa{sv}i)", ("Tessera", st["id"], "battery-caution", "Battery empty", body, [], hints, 0)), told)

    def unsay():
        # (closed, so the next countdown pops up again instead of a quiet change)
        if st["id"]:
            notes("CloseNotification", GLib.Variant("(u)", (st["id"],)))
        st["id"], st["shown"] = 0, None

    login = ("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")

    def sleeps():
        """logind can put it to sleep (not answered: a try will tell)"""
        try:
            return bus.call_sync(*login, "CanSuspend", None, None, Gio.DBusCallFlags.NONE, 5000, None).unpack()[0] not in ("na", "no")
        except GLib.Error:
            return True

    def blocked_by():
        """Who blocks sleep now (None: logind didn't say)"""
        try:
            return blockers(bus.call_sync(*login, "ListInhibitors", None, None, Gio.DBusCallFlags.NONE, 5000, None).unpack()[0])
        except GLib.Error:
            return None

    def suspend():
        try:
            bus.call_sync(*login, "Suspend", GLib.Variant("(b)", (False,)), None, Gio.DBusCallFlags.NONE, 10000, None)
            st["held_by"] = []
        except GLib.Error as e:
            print(f"couldn't sleep: {e.message}", file=sys.stderr, flush=True)
            st["held_by"] = []
            if "BlockedByInhibitorLock" in e.message:
                st["held_by"] = blocked_by() or ["A program"]

    def look():
        """One look; True while it's at or under the level on battery"""
        said = [device.get_cached_property(n) for n in ("Type", "Percentage", "State", "IsPresent")]
        now_at = reading(*(v if v is None else v.unpack() for v in said))
        if now_at is None:
            return False
        p, s = now_at
        if should_sleep(p, s, args.sleep_at) and charging():
            s = 1
        if should_sleep(p, s, args.sleep_at) and not st["sleeps"]:
            # (said once a percent; it counted down to a sleep that never
            # came, every minute. 30 Dec)
            if plugged_in():
                unsay()
            else:
                say(cant_sleep(p))
            return True
        asleep = slept_for()
        woke, st["asleep"] = asleep - st["asleep"] > 1, asleep
        now = time.monotonic()
        if should_sleep(p, s, args.sleep_at) and plugged_in():
            if st["weak"] is None:
                st["weak"], st["due"], st["held_by"] = WeakCharger(), None, []
                unsay()  # (you plugged it in: no countdown)
            weak = st["weak"]
            what = weak.look(p, now, woke)
            if what == "sleep":
                suspend()
                unsay()
            elif what == "warn":
                say(words(p, (round(weak.due - now) + 9) // 10 * 10, [], weak=True))
            elif what == "weak":
                if st["held_by"] and blocked_by() == []:
                    # (nothing holds it up any more: the sleep it refused is due)
                    st["held_by"], weak.level = [], p + 1
                say(words(p, 0, st["held_by"], weak=True))
            return True
        if st["weak"] is not None:
            # (unplugged, or it charges after all)
            st["weak"], st["held_by"] = None, []
            unsay()
        was = st["due"]
        what, st["due"] = decide(p, s, args.sleep_at, now, was, woke)
        if what == "idle":
            if was is not None or not st["sleeps"]:
                unsay()
                st["held_by"] = []
            return False
        if woke:
            st["held_by"] = []
        if st["held_by"] and blocked_by() == []:
            # (that program has quit: a whole countdown before the sleep)
            st["held_by"] = []
            what, st["due"] = "warn", now + WARN_S
            unsay()
        if woke or (what == "wait" and not st["held_by"]):
            unsay()
        if what == "warn":
            left = round(st["due"] - now)
            say(words(p, (left + 9) // 10 * 10, st["held_by"]))
        elif what == "sleep":
            suspend()
            if st["held_by"]:
                unsay()
                say(words(p, 0, st["held_by"]))
        return True

    def tick():
        if look():
            return True
        st["timer"] = 0
        return False

    def changed(*_):
        if look() and not st["timer"]:
            st["timer"] = GLib.timeout_add_seconds(TICK_S, tick)

    def behind_a_ups():
        # (UPower's display device only speaks for the UPS then: looked at
        # once a minute, a file or two)
        kind = device.get_cached_property("Type")
        if kind is not None and kind.unpack() != BATTERY:
            changed()
        return True

    st["sleeps"] = sleeps()
    device.connect("g-properties-changed", changed)
    GLib.timeout_add_seconds(60, behind_a_ups)
    changed()
    GLib.MainLoop().run()
    return 0


if __name__ == "__main__":
    sys.exit(main())
