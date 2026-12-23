#!/usr/bin/env python3
"""soak-test.py: a few minutes of hard use of one tessera-ui, in a hidden
sandbox arena (site/tools/arena.sh, as tools/release-builder/pretest.sh):
never a real screen, session, socket or radio.

  tools/soak-test.py <tessera-ui binary> [--minutes 4] [--seed N] [--arena 10]
                     [--out DIR] [--only step,step] [--list]

Panels opened and closed fast and over each other, island demos, bursts of
notifications, lock and unlock, every Settings page (tools/visual-scenes.txt),
typing into fields, outputs added and removed, scale changes, settings edits
and a broken config.json, music and timers, look switches, and the shell
killed so the watchdog (keep-shell.sh) starts it again.

After each step: the same process answers `ipc call shell ready` within 2 s,
no panic or error in its log and no crash report, nothing left on screen that
wasn't there before, and a real key and a real click reach a window. Memory,
threads, open files and child processes are read along the way, idle CPU over
20 s before and after.

The order and choices come from the seed, which is printed: 1 unless --seed says
another (timing still varies). Exit 0: all passed; 1: a check failed; 2: it could
not run, or the sandbox's compositor died. Not beside a build: it needs a calm
computer. OUT keeps steps.log (each command as it was sent), result.json and
the shell's logs.

It never presses Return outside the lock (whose sandbox password is "mock")
and never opens an app, a link, sharing, the microphone or a recorder.
"""
import argparse
import collections
import json
import os
import random
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.realpath(__file__))
ROOT = os.path.dirname(HERE)
TEST = "TESSERA-TEST"
RESTARTS = ("look", "kill", "kill_locked")


# ── Outside: the arena up, the test in it, the arena down ───────────────────

def radios():
    def out(*a):
        try:
            return subprocess.run(a, capture_output=True, text=True, timeout=10).stdout
        except (OSError, subprocess.TimeoutExpired):
            return ""
    bt = re.search(r"Powered: (\w+)", out("bluetoothctl", "show"))
    return "wifi=%s bt=%s" % (out("nmcli", "-t", "-f", "WIFI", "general").strip(), bt and bt[1])


def outer(a):
    binary = os.path.realpath(a.binary)
    if not os.access(binary, os.X_OK):
        sys.exit("soak: no program at " + binary)
    if not 10 <= a.arena <= 99:
        sys.exit("soak: --arena must be 10-99 (the lower ones are other tools')")
    if not os.environ.get("SOAK_SCOPE") and shutil.which("systemd-run"):
        os.environ["SOAK_SCOPE"] = "1"
        os.execvp("systemd-run", ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=6G", "-p", "CPUWeight=20",
                                  sys.executable, os.path.realpath(__file__), *sys.argv[1:]])
    # The arena draws on the computer's own GPU. 24 Dec: beside a full build its
    # compositor hung the GPU twice (i915 "GPU HANG"), which the person's
    # screen feels too, and nothing measured then says much
    load, cores = os.getloadavg()[0], os.cpu_count() or 4
    if load > cores / 2 and not a.busy:
        print("soak: the computer is busy (load %.1f on %d cores): try again when it isn't, or --busy" % (load, cores))
        return 2
    out = os.path.realpath(a.out or "/tmp/tessera-soak-%d-%s" % (os.getuid(), time.strftime("%m%d-%H%M%S")))
    os.makedirs(out, exist_ok=True)
    # The person's session stays out of the arena's environment: no display,
    # no bus, no TESSERA_* (a session's TESSERA_USER_DIR names the real
    # settings). The shims come first in PATH: dev.sh restarts the shell from
    # here, without the PATH inner.sh gives the compositor.
    drop = ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "HYPRLAND_INSTANCE_SIGNATURE", "HYPRLAND_CMD", "PULSE_SERVER")
    env = {k: v for k, v in os.environ.items() if k not in drop and not k.startswith("TESSERA_") and not k.endswith(("_API_KEY", "_AUTH_TOKEN"))}
    # …and what the shims leave out: nothing here needs these, and they reach
    # past the arena (the person's phone, power, backlight, browser).
    os.makedirs(out + "/bin", exist_ok=True)
    for name in ("adb", "systemctl", "loginctl", "brightnessctl", "ddcutil", "xdg-open", "gio", "pkexec", "hypridle"):
        with open(out + "/bin/" + name, "w") as f:
            f.write('#!/bin/sh\necho "${0##*/} $*" >>"${0%/*}/refused.log"\nexit 1\n')
        os.chmod(out + "/bin/" + name, 0o755)
    env.update(PATH=out + "/bin:" + ROOT + "/sandbox/shims:" + env["PATH"], TESSERA_ARENA=str(a.arena), TESSERA_NO_BOX="1")
    dev = [ROOT + "/dev.sh"]
    if "running" in subprocess.run(dev + ["status"], env=env, capture_output=True, text=True).stdout:
        sys.exit("soak: arena %d is in use" % a.arena)
    photos = ROOT + "/site/film/tessera/capture/seed/photos"
    wall = next((photos + "/" + f for f in sorted(os.listdir(photos)) if re.search(r"^wall.*\.(jpe?g|png)$", f, re.I)), "")
    seed = a.seed
    print("soak: seed %d, arena %d, about %g minutes, output in %s" % (seed, a.arena, a.minutes, out), flush=True)
    before = radios()
    began = time.time()
    code = 2

    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    try:
        with open(out + "/arena.log", "w") as log:
            up = subprocess.run([ROOT + "/site/tools/arena.sh", binary, out, "up", "glass", wall, "1", "dark"], env=env, stdout=log, stderr=log, timeout=180)
        if up.returncode:
            print("soak: the arena did not start (%s/arena.log)" % out)
        else:
            cmd = dev + ["run", "env", "TESSERA_SANDBOX=1", "TESSERA_ROOT=" + ROOT, "python3", os.path.realpath(__file__), binary,
                         "--inner", "--seed", str(seed), "--minutes", str(a.minutes), "--began", str(began), "--out", out, "--arena", str(a.arena)]
            if a.only:
                cmd += ["--only", a.only]
            code = subprocess.run(cmd, env=env, timeout=a.minutes * 60 + 300).returncode
    except subprocess.TimeoutExpired as e:
        print("FAIL  the run hung (%d s): the last lines of %s/steps.log say where" % (e.timeout, out))
        code = 1
    except KeyboardInterrupt:
        print("soak: stopped")
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        subprocess.run(dev + ["down"], env=env, capture_output=True, timeout=60)
    try:
        kernel = subprocess.run(["journalctl", "-k", "-q", "--no-pager", "--since", "@%d" % began], capture_output=True, text=True, timeout=20).stdout
    except (OSError, subprocess.TimeoutExpired):
        kernel = ""
    for line in kernel.splitlines():
        if "GPU HANG" in line:
            print("note: the GPU hung during the run (in the process named, this arena's or another's): " + line.split("kernel: ")[-1])
    after = radios()
    if before != after:
        print("FAIL  the computer's radios changed (%s, then %s)" % (before, after))
        code = 1
    print("soak: %s in %d s, seed %d" % ({0: "passed", 1: "FAILED"}.get(code, "did not run"), time.time() - began, seed))
    return code if code in (0, 1) else 2


# ── Inside the arena ────────────────────────────────────────────────────────

HARD = re.compile(r"panicked at|ended on an error|protocol error|stays off|can't draw|locking again|error|fatal", re.I)
# Not faults: there is no system bus in an arena, and what a step causes itself
ALLOW = re.compile(r"system_bus_socket|system bus|bluetooth|bluez|NetworkManager|UPower|logind", re.I)

PANELS = ("spotlight controlCenter notificationCenter missionControl sidebar wallpaper session cheatsheet overlay keyboard clipboard "
          "launchpad quickNote screenTools overview emoji nowPlaying wifiMenu bluetoothMenu soundMenu batteryMenu systemMenu resourcesMenu").split()
DEMOS = ("device usb display audio charging battery wifi vpn temperature notification music download connect linked parts lowbuds connected "
         "layout update cooldown screentime quickshare recording conflict automation saver cloud digest phone burst output pictures "
         "live-call live-transfer live-screenShare live-sysupdate").split()
FIELDS = "spotlight launchpad overview emoji clipboard quickNote sidebar".split()
CORE = {"tessera:background", "tessera:bar", "tessera:dock"}


class Soak:
    def __init__(self, a):
        rt = os.environ.get("XDG_RUNTIME_DIR", "")
        if rt != "/tmp/tessera-rt-%d" % a.arena or os.environ.get("TESSERA_SANDBOX") != "1" or "/.sandbox/arena-%d/" % a.arena not in os.environ["HOME"] + "/":
            sys.exit("soak: only inside its arena")
        self.a, self.rt, self.out = a, rt, a.out
        self.rng = random.Random(a.seed)
        self.ui = os.environ["XDG_DATA_HOME"] + "/tessera/bin/tessera-ui"
        self.state = os.environ["XDG_STATE_HOME"] + "/tessera"
        self.cfg = os.environ["XDG_CONFIG_HOME"] + "/tessera/config.json"
        self.log = self.state + "/tessera-ui.log"
        self.steps = open(self.out + "/steps.log", "w", buffering=1)
        self.t0 = time.time()
        self.fails, self.results, self.samples, self.latency = [], [], [], []
        self.pid = None
        self.log_at, self.quiet = 0, set()
        self.crashes = set(self.crash_files())
        self.outputs = 0
        self.probe_file = rt + "/soak-probe"
        self.step_name = "start"
        self.expect_log = None

    # Commands, each written down first
    def note(self, text):
        self.steps.write("%7.2f [%s] %s\n" % (time.time() - self.t0, self.step_name, text))

    def run(self, *cmd, timeout=20, quiet=False):
        if not quiet:
            self.note(" ".join(cmd).replace(self.ui, "tessera-ui").replace(ROOT, "$ROOT"))
        try:
            return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return subprocess.CompletedProcess(cmd, 124, "", "timed out")

    def ipc(self, *args, **kw):
        return self.run(self.ui, "ipc", "call", *args, **kw).stdout.strip()

    def ipc_together(self, calls):
        """Several at once (the server takes 32; 12 here)"""
        ps = []
        for c in calls[:12]:
            self.note("(together) tessera-ui ipc call " + " ".join(c))
            ps.append(subprocess.Popen([self.ui, "ipc", "call", *c], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        for p in ps:
            try:
                p.wait(15)
            except subprocess.TimeoutExpired:
                p.kill()

    def hy(self, *args, **kw):
        return self.run("hyprctl", *args, **kw).stdout

    def hyj(self, what):
        try:
            return json.loads(self.hy("-j", what, quiet=True))
        except ValueError:
            return {}

    def keys(self, *args):
        self.run(ROOT + "/.sandbox/bin/vkbd", *args)

    def pointer(self, *args):
        self.run(ROOT + "/.sandbox/bin/vptr", "-o", TEST, *args)

    def qa(self, *args):
        self.run(ROOT + "/tools/visual-fixtures/qa.sh", *args)

    def pause(self, lo, hi=None):
        time.sleep(lo if hi is None else self.rng.uniform(lo, hi))

    def fail(self, what):
        self.note("FAIL " + what)
        self.fails.append((self.step_name, what))

    # The shell's process
    def ours(self, pid):
        """This arena's standalone shell, in sandbox mode: the only thing ever killed"""
        try:
            env = open("/proc/%d/environ" % pid).read().split("\0")
            return (open("/proc/%d/comm" % pid).read().strip() == "tessera-ui" and "--standalone" in open("/proc/%d/cmdline" % pid).read().split("\0")
                    and "XDG_RUNTIME_DIR=" + self.rt in env and "TESSERA_SANDBOX=1" in env)
        except OSError:
            return False

    def answering(self):
        """The pid that listens on the shell's socket"""
        try:
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(2)
                s.connect(self.rt + "/tessera/ipc.sock")
                pid = struct.unpack("3i", s.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]
                s.sendall(b'["call","shell","ready"]\n')
                s.recv(16)
                return pid
        except OSError:
            return None

    def adopt(self, seconds=30):
        """The shell after a start: its pid, in sandbox mode or the run ends here"""
        end = time.time() + seconds
        while time.time() < end:
            if self.ipc("shell", "ready", quiet=True, timeout=2) == "yes":
                pid = self.answering()
                if pid:
                    if not self.ours(pid):
                        print("soak: the shell that came up isn't this arena's sandbox shell: stopping")
                        sys.exit(2)
                    self.pid, self.log_at = pid, 0
                    self.note("shell is pid %d" % pid)
                    return True
            time.sleep(0.2)
        return False

    def compositor(self):
        """The arena's own Hyprland"""
        for d in os.listdir("/proc"):
            if d.isdigit():
                try:
                    if open("/proc/%s/comm" % d).read().strip() == "Hyprland" and "XDG_RUNTIME_DIR=" + self.rt in open("/proc/%s/environ" % d).read().split("\0"):
                        return int(d)
                except (OSError, UnicodeDecodeError):
                    pass
        return None

    def same_compositor(self):
        """The shell ends with its compositor, rightly: that isn't the shell's fault, and the run is over"""
        if self.compositor() != self.hypr:
            self.check_log()
            self.save_logs("unexpected")
            self.note("the compositor (pid %s) is gone" % self.hypr)
            print("soak: the sandbox's Hyprland itself died in `%s`, so this run says nothing more about the shell.\n"
                  "      See `coredumpctl info %s` and `journalctl -k` (a GPU hang?)." % (self.step_name, self.hypr), flush=True)
            raise SystemExit(2)

    def crash_files(self):
        d = self.state + "/crashes"
        return [f for f in os.listdir(d)] if os.path.isdir(d) else []

    def read_log(self):
        """New lines since last time"""
        try:
            with open(self.log, "rb") as f:
                f.seek(self.log_at)
                data = f.read()
        except OSError:
            return []
        cut = data.rfind(b"\n") + 1
        self.log_at += cut
        return data[:cut].decode("utf-8", "replace").splitlines()

    def check_log(self):
        bad = []
        for line in self.read_log():
            if "panicked" in line:
                bad.append(line[:300])
            elif HARD.search(line) and not ALLOW.search(line) and re.sub(r"\d+", "#", line) not in self.quiet:
                if self.expect_log and re.search(self.expect_log, line):
                    continue
                bad.append(line[:300])
        for line in dict.fromkeys(bad):
            self.fail("log: " + line)
        new = set(self.crash_files()) - self.crashes
        self.crashes |= new
        for f in sorted(new):
            self.fail("crash report " + f)

    # What is on screen
    def layers(self):
        c = collections.Counter()
        for mon, v in self.hyj("layers").items():
            for xs in v["levels"].values():
                for x in xs:
                    if x["namespace"].startswith("tessera"):
                        c[(mon, x["namespace"])] += 1
        return c

    def windows(self):
        return [w for w in (self.hyj("clients") or []) if w.get("title") != "soak-probe"]

    def close_windows(self):
        for w in self.windows():
            self.hy("dispatch", 'hl.dsp.window.close({ window = "address:%s" })' % w["address"])

    def settled(self, seconds):
        """Back to what was on screen at the start, within so long; else what differs"""
        end = time.time() + seconds
        while True:
            now, wins = self.layers(), self.windows()
            more, less = now - self.base, self.base - now
            if not more and not less and not wins:
                return ""
            if time.time() > end:
                say = lambda c: ", ".join("%s on %s" % (n, m) for m, n in sorted(c))
                return "; ".join(x for x in (more and "still up after %g s: %s" % (seconds, say(more)), less and "missing: " + say(less),
                                             wins and "windows still open: " + ", ".join(w["class"] or w["title"] for w in wins)) if x)
            time.sleep(0.15)

    # A window that writes down what reaches it
    def start_probe(self):
        open(self.probe_file, "w").close()
        subprocess.Popen(["kitty", "-o", "cursor_blink_interval=0", "-o", "confirm_os_window_close=0", "--title", "soak-probe", "bash", "-c",
                          "stty raw -echo; printf '\\033[?1000h\\033[?1006h'; exec cat >>'%s'" % self.probe_file],
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        time.sleep(2)

    def check_input(self):
        self.hy("dispatch", 'hl.dsp.focus({ window = "title:soak-probe" })')
        for tries in range(3):
            open(self.probe_file, "w").close()
            self.keys("type", "qz")
            self.pointer("move", "960", "560", "sleep", "30", "click")
            time.sleep(0.15 + 0.5 * tries)
            got = open(self.probe_file, errors="replace").read()
            key, click = "qz" in got, "\x1b[<0;" in got
            if key and click:
                return
        self.fail("input held: a window under the pointer got %s" % ("no key" if click else "no click" if key else "neither key nor click"))

    # After every step
    def check(self, seconds=4):
        self.same_compositor()
        t = time.time()
        r = self.run(self.ui, "ipc", "call", "shell", "ready", timeout=2)
        took = time.time() - t
        self.latency.append(took)
        if r.returncode or r.stdout.strip() != "yes":
            self.fail("`ipc call shell ready` within 2 s: %s (load %.1f)" % (r.stderr.strip() or repr(r.stdout.strip()), os.getloadavg()[0]))
        if not self.ours(self.pid) or self.answering() != self.pid:
            self.fail("the shell is not the same process (pid %d %s)" % (self.pid, "still there" if self.ours(self.pid) else "gone"))
            self.check_log()  # (its last words, before a new one moves the log)
            self.save_logs("unexpected")
            if not self.answering() and not self.watchdog():
                print("soak: the shell did not come back: stopping")
                raise SystemExit(1)
            self.adopt()
            time.sleep(3)
        self.check_log()
        left = self.settled(seconds)
        if left:
            self.fail(left)
            self.reset()
            stuck = self.settled(6)
            if stuck:
                self.note("after a reset too: " + stuck)
                self.base = self.layers()  # (said once, not after every step)
        state = self.ipc("lock", "state", quiet=True)
        if state != "unlocked":
            self.fail("the lock says %r" % state)
            self.ipc("lock", "unlock")
            time.sleep(1.5)
        self.check_input()

    def reset(self):
        self.qa("restore")
        for c in (["panels", "close"], ["panels", "close", "keyboard"], ["lock", "demo", "off"], ["lock", "unlock"], ["emoji", "close"], ["island", "demo", "live-end"]):
            self.ipc(*c)
        self.close_windows()

    def save_logs(self, tag):
        for f in (self.log, self.log + ".1"):
            if os.path.exists(f):
                shutil.copy(f, "%s/%s-%s" % (self.out, tag, os.path.basename(f)))

    # Numbers
    def family(self):
        """Every process under the shell: [(pid, name)]"""
        kids = collections.defaultdict(list)
        for d in os.listdir("/proc"):
            if d.isdigit():
                try:
                    s = open("/proc/%s/stat" % d).read()
                    kids[int(s.rsplit(")", 1)[1].split()[1])].append((int(d), s[s.index("(") + 1:s.rindex(")")]))
                except (OSError, ValueError):
                    pass
        out, todo = [], [self.pid]
        while todo:
            for k in kids[todo.pop()]:
                out.append(k)
                todo.append(k[0])
        return out

    def helpers(self):
        """The shell's own processes now: {(pid, start time): command}"""
        out = {}
        for pid, _ in self.family():
            try:
                out[(pid, open("/proc/%d/stat" % pid).read().rsplit(")", 1)[1].split()[19])] = open("/proc/%d/cmdline" % pid).read().replace("\0", " ").replace(ROOT, "$ROOT").strip()[:110]
            except OSError:
                pass
        return out

    def outlived(self, helpers):
        """Those still running"""
        left = []
        for (pid, start), cmd in helpers.items():
            try:
                f = open("/proc/%d/stat" % pid).read().rsplit(")", 1)[1].split()
                if f[19] == start and f[0] != "Z":
                    left.append(cmd)
            except OSError:
                pass
        return left

    def sample(self, label):
        roll = open("/proc/%d/smaps_rollup" % self.pid).read()
        mb = lambda k: int(re.search(k + r":\s+(\d+)", roll)[1]) / 1024
        fam = self.family()
        s = {"when": label, "pid": self.pid, "at": round(time.time() - self.t0), "rss": mb("Rss"), "pss": mb("Pss"), "anon": mb("Anonymous"),
             "threads": len(os.listdir("/proc/%d/task" % self.pid)), "files": len(os.listdir("/proc/%d/fd" % self.pid)),
             "children": len(fam), "child_names": collections.Counter(n for _, n in fam), "cpu": None}
        self.samples.append(s)
        self.note("sample " + json.dumps(s))
        return s

    def cpu_ticks(self, pids):
        n = 0
        for p in pids:
            try:
                f = open("/proc/%d/stat" % p).read().rsplit(")", 1)[1].split()
                n += int(f[11]) + int(f[12])
            except OSError:
                pass
        return n

    def idle_cpu(self, s):
        kids = [p for p, _ in self.family()]
        a, b, t = self.cpu_ticks([self.pid]), self.cpu_ticks(kids), time.time()
        time.sleep(20)
        hz = os.sysconf("SC_CLK_TCK") * (time.time() - t) / 100
        s["cpu"], s["cpu_children"] = (self.cpu_ticks([self.pid]) - a) / hz, (self.cpu_ticks(kids) - b) / hz
        self.note("idle cpu %.2f %% (children %.2f %%)" % (s["cpu"], s["cpu_children"]))

    # ── The steps ───────────────────────────────────────────────────────────
    def panels(self):
        order = PANELS[:]
        self.rng.shuffle(order)
        for p in order:
            self.ipc("panels", "open", p, TEST)
            self.pause(0.02, 0.35)
            if p == "keyboard":
                self.ipc("panels", "close", "keyboard")
            elif self.rng.random() < 0.3:
                self.keys("tap", "Escape")
                self.pause(0.1)
                self.ipc("panels", "close")
            else:
                self.ipc("panels", "close")
            self.pause(0, 0.1)

    def overlap(self):
        for _ in range(4):
            some = self.rng.sample(PANELS, 8)
            self.ipc_together([["panels", self.rng.choice(["open", "toggle"]), p, TEST] for p in some])
            self.pause(0.05, 0.4)
        for p in self.rng.sample(PANELS, 10):  # (one straight over the other)
            self.ipc("panels", "open", p, TEST)
            self.pause(0, 0.08)
        self.pause(0.2)
        self.ipc("panels", "close")
        self.ipc("panels", "close", "keyboard")

    def island(self):
        order = DEMOS[:]
        self.rng.shuffle(order)
        for d in order:
            self.ipc("island", "demo", d)
            self.pause(0, 0.15)
            if self.rng.random() < 0.15:
                self.pointer("move", "960", "300", "glide", "960", "14", "120")
            if self.rng.random() < 0.2:
                self.ipc("island", self.rng.choice(["next", "previous", "dismissNewest"]))
        self.ipc("island", "demo", "live-end")
        self.pointer("move", "960", "560")
        for _ in range(24):
            if not self.ipc("island", "timeLeft"):
                break
            self.ipc("island", "dismissNewest")
        else:
            self.fail("island alerts left after 24 dismissals: %d" % len(self.ipc("island", "timeLeft").splitlines()))
        self.ipc("island", "clearHistory")

    def notes(self):
        ids = []
        for burst in range(3):
            ps = []
            for i in range(15):
                cmd = ["notify-send", "-p", "-a", self.rng.choice(["Messages", "Parcel", "Calendar", "Mail"]), "-t", "2500",
                       "Test %d.%d" % (burst, i), "A line of text. " * self.rng.choice([1, 3, 20])]
                if ids and self.rng.random() < 0.3:
                    cmd[1:1] = ["-r", self.rng.choice(ids)]
                self.note("(together) " + " ".join(cmd)[:120])
                ps.append(subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True))
            for p in ps:
                try:
                    n = p.communicate(timeout=10)[0].strip()
                    if n.isdigit():
                        ids.append(n)
                except subprocess.TimeoutExpired:
                    p.kill()
                    self.fail("notify-send had no answer in 10 s")
            if burst == 1:
                self.ipc("panels", "open", "notificationCenter", TEST)
                self.pause(0.4)
        self.ipc("panels", "close")
        for n in dict.fromkeys(ids):
            self.run("gdbus", "call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications",
                     "--method", "org.freedesktop.Notifications.CloseNotification", n, quiet=True)

    def wait_lock(self, want, seconds=6):
        end = time.time() + seconds
        while time.time() < end:
            s = self.ipc("lock", "state", quiet=True)
            if s == want:
                return True
            time.sleep(0.1)
        self.fail("lock state %r, not %r, after %g s" % (s, want, seconds))
        return False

    def type_password(self):
        """Only where a sandbox lock (test PAM) is up"""
        if self.ours(self.pid) and self.ipc("lock", "state", quiet=True) == "locked":
            self.keys("type", "mock", "tap", "Return")

    def lock(self):
        for _ in range(3):
            self.ipc("lock", "lock")
            self.pause(0, 0.3)
            self.ipc("lock", "unlock")
            self.pause(0, 0.3)
        self.wait_lock("unlocked")
        self.ipc("panels", "open", self.rng.choice(["controlCenter", "launchpad", "notificationCenter", "spotlight"]), TEST)
        self.ipc("lock", "lock")
        if self.wait_lock("locked"):
            for d in self.rng.sample(["typing", "wrong", "standby", "face-reading"], 2):
                self.ipc("lock", "demo", d)
                self.pause(0.3)
            self.ipc("lock", "demo", "off")
            self.pause(0.3)
            self.type_password()
            if not self.wait_lock("unlocked", 8):
                self.ipc("lock", "unlock")
        self.pause(0.5)
        self.ipc("panels", "close")

    def settings(self):
        pages = []
        with open(ROOT + "/tools/visual-scenes.txt") as f:
            for line in f:
                m = re.match(r"settings-\S+ \| ipc panels settings ([\w/]+);", line)
                if m and m[1] not in pages:
                    pages.append(m[1])
        self.rng.shuffle(pages)
        for p in pages:
            self.ipc("panels", "settings", p)
            self.pause(0.08, 0.25)
        if not self.windows():
            self.fail("Settings has no window after %d pages" % len(pages))
        self.keys("down", "Control_L", "tap", "f", "up", "Control_L", "type", "wall", "sleep", "200")
        self.pause(0.3)
        self.close_windows()

    def typing(self):
        self.note("wl-copy https://example.org/field-notes")
        subprocess.run(["wl-copy", "https://example.org/field-notes"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)
        for p in self.rng.sample(FIELDS, len(FIELDS)):
            up = {n for _, n in self.layers()}
            if "tessera:session" in up or "tessera:polkit" in up:
                self.fail("the power or password window is up: not typing")
                return
            self.ipc("panels", "open", p, TEST)
            self.pause(0.25, 0.5)
            word = self.rng.choice(["calculator", "12*7+5", "smile", "terminal", "zzqxvj"])
            open(self.probe_file, "w").close()
            self.keys("type", word, "tap", "Down", "tap", "Down", "tap", "Up", *["tap", "BackSpace"] * self.rng.randrange(1, 12))
            if word in open(self.probe_file, errors="replace").read():
                self.fail("typed into %s, but the window behind it got the text" % p)
            self.pause(0.1, 0.4)
            self.keys("tap", "Escape", "tap", "Escape")
            self.ipc("panels", "close")
            self.pause(0.1)

    def add_output(self):
        self.outputs += 1
        name = "SOAK-%d" % self.outputs
        self.hy("output", "create", "headless", name)
        return name

    def screens(self):
        for i in range(3):
            if i == 1:
                self.ipc("panels", "open", self.rng.choice(PANELS[:4]), TEST)
            a = self.add_output()
            self.pause(0.05, 1.2)
            b = self.add_output() if i == 2 else None
            for p in self.rng.sample([p for p in PANELS if p != "keyboard"], 2):
                self.ipc("panels", "open", p, self.rng.choice([a, b or a]))
                self.pause(0.1, 0.5)
            if i == 2:
                self.ipc("lock", "lock")
                self.pause(0.1, 1)
            for n in (a, b):
                if n:
                    self.hy("output", "remove", n)
                    self.pause(0, 0.4)
            if i == 2:
                self.wait_lock("locked")
                self.ipc("lock", "unlock")
                self.wait_lock("unlocked")
            self.ipc("panels", "close")
        self.hy("dispatch", 'hl.dsp.focus({ monitor = "%s" })' % TEST)

    def set_scale(self, s):
        self.hy("eval", 'hl.monitor({ output = "%s", mode = "1920x1080@60", position = "20000x20000", scale = %s })' % (TEST, s))

    def scale(self):
        for s in self.rng.sample(["1.25", "1.5", "2"], 3) + ["1"]:
            self.ipc("panels", "open", self.rng.choice(["controlCenter", "launchpad", "overview", "notificationCenter", "session"]), TEST)
            self.pause(0.05, 0.4)
            self.set_scale(s)
            self.pause(0.4)
            now = next((m["scale"] for m in self.hyj("monitors") if m["name"] == TEST), None)
            if now != float(s):
                self.note("scale is %s, not %s" % (now, s))
            self.ipc("panels", "close")

    def edit(self, *pairs):
        self.run("python3", "-I", ROOT + "/tools/visual-fixtures/cfg.py", self.cfg, *pairs)

    def put_config(self, text):
        self.note("config.json: a good one")
        with open(self.cfg + ".soak", "w") as f:
            f.write(text)
        os.replace(self.cfg + ".soak", self.cfg)

    def config(self):
        first = open(self.cfg).read()
        look = json.loads(first)["appearance"]["look"]
        for _ in range(10):
            self.edit(self.rng.choice(['appearance.mode="light"', 'appearance.mode="dark"', 'appearance.accent="red"', 'appearance.accent="blue"',
                                       "appearance.reduceMotion=true", "appearance.reduceMotion=false", "menubar.resources=true", "island.pinned=true"]))
            self.pause(0, 0.25)
        self.edit("soak.mark=%d" % self.a.seed)
        good = open(self.cfg).read()
        self.pause(1)
        self.expect_log = r"couldn't be read|can't be read"
        for what, text in (("cut short", good[: len(good) // 2]), ("empty", ""), ("not JSON", "}{ nonsense"), ("wrong types", '{"appearance": 5, "island": [], "dock": "x"}')):
            self.put_config(good)
            self.pause(0.8)
            self.note("config.json: " + what)
            with open(self.cfg, "w") as f:
                f.write(text)
            self.pause(0.8)
            if what == "wrong types":
                break
            # (a change made in the shell now: what the person had must not be lost)
            self.ipc("island", "pin")
            self.pause(0.8)
            try:
                c = json.load(open(self.cfg))
                if c.get("soak", {}).get("mark") != self.a.seed or c.get("appearance", {}).get("look") != look:
                    self.fail("config.json %s: a change in the shell wrote a file without the earlier settings" % what)
            except (OSError, ValueError) as e:
                self.fail("config.json %s: still broken after the shell changed a setting (%s)" % (what, e))
        self.put_config(first)
        # (its notification about the broken file comes 4 s later)
        self.pause(5)
        self.expect_log = None

    def media(self):
        self.qa("live")
        self.qa("player", self.rng.choice(["dark", "bright"]))
        self.qa("streams")
        self.pause(1.5)
        for c in (["timer", "toggle"], ["timer", "stopwatch"]):
            self.ipc(*c)
            self.pause(0.3)
        self.pointer("move", "960", "400", "glide", "960", "14", "200", "sleep", "500")
        for _ in range(6):
            self.ipc("shortcut", self.rng.choice(["volumeUp", "volumeDown", "volumeMute"]))
            self.pause(0, 0.2)
        for p in ("nowPlaying", "soundMenu", "controlCenter"):
            self.ipc("panels", "open", p, TEST)
            self.pause(0.3)
        self.ipc("panels", "close")
        self.pointer("move", "960", "560")
        self.ipc("osd", "preview", self.rng.choice(["brightness", "mic"]))
        self.qa("restore")

    # The steps that change the process
    def restarted(self, before, what):
        """After a restart: the new shell drew the desktop, and nothing of the old one is left"""
        for t in range(40):
            if CORE <= {n for m, n in self.layers() if m == TEST}:
                break
            time.sleep(0.25)
        else:
            self.fail("%s: no wallpaper, bar and dock 10 s after it answered" % what)
        time.sleep(3)
        self.base = self.layers()
        for ns in {n for _, n in self.base} - {n for _, n in self.first_base}:
            self.fail("%s: %s is up that wasn't before" % (what, ns))
        end = time.time() + 5
        while self.outlived(before) and time.time() < end:
            time.sleep(0.5)
        for cmd in self.outlived(before):
            self.fail("%s: the old shell's helper is still running: %s" % (what, cmd))

    def watchdog(self):
        """keep-shell.sh as hypr/tessera/execs.lua runs it (the sandbox's
        Hyprland has no such timer), each 2 s instead of 5"""
        for _ in range(8):
            self.run(ROOT + "/shell/assets/scripts/keep-shell.sh", "-p", ROOT + "/shell")
            if self.answering():
                return True
            time.sleep(2)
        return False

    def kill_shell(self):
        # (launch-shell.sh counts starts that didn't last a minute, and the
        # third is the QML shell by design: not what is tested here)
        try:
            os.remove(self.state + "/standalone-starts")
        except OSError:
            pass
        if not self.ours(self.pid):
            self.fail("no shell to kill")
            return False
        self.check_log()
        self.save_logs("before-kill")
        self.note("kill -9 %d" % self.pid)
        os.kill(self.pid, signal.SIGKILL)
        time.sleep(0.3)
        return True

    def back(self, what):
        t = time.time()
        if not self.watchdog() or not self.adopt():
            self.save_logs(what)
            self.fail("the watchdog did not bring the shell back")
            print("soak: no shell to go on with")
            raise SystemExit(1)
        self.note("back after %.1f s" % (time.time() - t))

    def kill(self):
        before = self.helpers()
        self.ipc("panels", "open", self.rng.choice(PANELS[:4]), TEST)
        if self.kill_shell():
            self.back("kill")
            self.restarted(before, "killed")

    def kill_locked(self):
        before = self.helpers()
        self.ipc("lock", "lock")
        self.wait_lock("locked")
        if self.kill_shell():
            self.expect_log = "locking again"
            self.back("kill-locked")
            if self.wait_lock("locked", 5):
                self.pause(0.5)
                self.type_password()
            if not self.wait_lock("unlocked", 8):
                self.ipc("lock", "unlock")
                self.wait_lock("unlocked")
            self.restarted(before, "killed while locked")

    def look(self):
        for to in ("material", "glass"):
            before, old = self.helpers(), self.pid
            self.check_log()
            self.save_logs("before-" + to)
            self.edit('appearance.look="%s"' % to)
            r = self.run(ROOT + "/shell/assets/scripts/switch-look.sh", to, timeout=60)
            if r.returncode or not self.adopt():
                self.fail("no shell after switching to " + to)
                self.back("look")
            if self.pid == old:
                self.fail("the look switch did not restart the shell")
            self.restarted(before, "switched to " + to)
            if to == "material":
                for f in (self.overlap, self.island):
                    f()
                    self.check(12)

    # ── The run ─────────────────────────────────────────────────────────────
    def step(self, name):
        self.step_name = name
        n, t = len(self.fails), time.time()
        try:
            getattr(self, name)()
            self.check(20 if name in ("island", "notes", "config", "media") else 8 if name in RESTARTS else 4)
        except SystemExit:
            self.results.append((name, False, time.time() - t))
            raise
        ok = len(self.fails) == n
        self.expect_log = None
        self.results.append((name, ok, time.time() - t))
        print("%s  %-12s %5.1f s" % ("ok  " if ok else "FAIL", name, time.time() - t), flush=True)
        for _, w in self.fails[n:]:
            print("      " + w, flush=True)
        self.step_name = "between"

    def go(self):
        if not self.adopt():
            print("soak: the shell does not answer")
            return 2
        self.hypr = self.compositor()
        self.run("hyprctl", "eval", 'hl.monitor({ output = "WAYLAND-1", disabled = true })')
        self.edit("search.webResults=false")  # (nothing typed here goes to the web)
        self.start_probe()
        time.sleep(2)
        self.base = self.first_base = self.layers()
        if not CORE <= {n for _, n in self.base}:
            self.fail("the desktop isn't complete at the start: " + ", ".join(sorted(n for _, n in self.base)))
        self.check_input()
        s = self.sample("start")
        self.idle_cpu(s)
        # (what it says at rest, before anything was done, is not a step's fault)
        for line in self.read_log():
            if "panicked" not in line:
                self.quiet.add(re.sub(r"\d+", "#", line))
        names = self.a.only.split(",") if self.a.only else STEPS
        soft = [n for n in names if n not in RESTARTS]
        hard = [n for n in names if n in RESTARTS]
        # (kept for the restarts and the rest at the end)
        until = self.a.began + self.a.minutes * 60 - 45 - 15 * len(hard)
        rounds = 0
        while soft and (rounds == 0 or time.time() < until):
            rounds += 1
            for n in self.rng.sample(soft, len(soft)):
                if rounds > 1 and time.time() > until:
                    break
                self.step(n)
            time.sleep(1)
            self.sample("round %d" % rounds)
        # (at rest again, in the process that did all of it: before the
        # restarts, which would hide what the work left running)
        self.step_name = "rest"
        self.reset()
        time.sleep(8)
        s = self.sample("rested")
        self.idle_cpu(s)
        for n in self.rng.sample(hard, len(hard)):
            self.step(n)
        self.step_name = "end"
        self.reset()
        time.sleep(3)
        self.sample("end")
        self.check()
        self.judge()
        return 1 if self.fails else 0

    def judge(self):
        """Growth within one process, and rest after the work"""
        a = self.samples[0]
        z = next(s for s in self.samples if s["when"] == "rested")
        if z["pid"] != a["pid"]:
            print("(the shell was replaced on the way: growth and idle CPU not judged)")
            return
        b = z
        for k, most in (("threads", 12), ("files", 25), ("children", 4)):
            if b[k] - a[k] > most:
                self.fail("%s grew from %d to %d in one process%s" % (k, a[k], b[k], ": " + ", ".join("%s +%d" % x for x in (b["child_names"] - a["child_names"]).items()) if k == "children" else ""))
        # (memory: from the first round on, when everything has been opened once)
        r = [s for s in self.samples if s["when"].startswith("round") and s["pid"] == a["pid"]]
        if len(r) > 1 and r[-1]["anon"] - r[0]["anon"] > 25 * (len(r) - 1) + 25:
            self.fail("memory grew from %d to %d MB over %d rounds of the same work" % (r[0]["anon"], r[-1]["anon"], len(r) - 1))
        elif len(r) < 2:
            print("(memory growth not judged: it takes two rounds, --minutes 6 or more)")
        if z["cpu"] > max(2.0, a["cpu"] * 2 + 1):
            self.fail("at rest it uses %.1f %% CPU, %.1f %% before" % (z["cpu"], a["cpu"]))

    def report(self):
        self.save_logs("end")
        d = self.state + "/crashes"
        if os.path.isdir(d):
            shutil.copytree(d, self.out + "/crashes", dirs_exist_ok=True)
        print("\n%-10s %8s %6s %8s %8s %8s %8s %6s %9s %7s" % ("", "pid", "at", "RSS MB", "PSS MB", "anon MB", "threads", "files", "children", "idle %"))
        for s in self.samples:
            print("%-10s %8d %5ds %8.0f %8.0f %8.0f %8d %6d %9d %7s" % (s["when"], s["pid"], s["at"], s["rss"], s["pss"], s["anon"], s["threads"], s["files"], s["children"],
                                                                        "" if s["cpu"] is None else "%.2f" % s["cpu"]))
        if self.latency:
            print("shell ready answered in %.0f ms at most" % (max(self.latency) * 1000))
        print("%d of %d steps passed, %d faults" % (sum(ok for _, ok, _ in self.results), len(self.results), len(self.fails)))
        for step, what in self.fails:
            print("FAIL  %s: %s" % (step, what))
        json.dump({"seed": self.a.seed, "fails": self.fails, "steps": self.results, "samples": self.samples}, open(self.out + "/result.json", "w"), indent=1)


STEPS = ["panels", "overlap", "island", "notes", "lock", "settings", "typing", "screens", "scale", "config", "media", "look", "kill", "kill_locked"]


def inner(a):
    s = Soak(a)
    code = 1
    try:
        code = s.go()
    except SystemExit as e:
        code = e.code if isinstance(e.code, int) else 2
    finally:
        s.report()
        s.qa("restore")
    return code


def main():
    p = argparse.ArgumentParser(description="Hard use of a tessera-ui in a hidden sandbox arena.")
    p.add_argument("binary", nargs="?")
    p.add_argument("--minutes", type=float, default=4)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--arena", type=int, default=10)
    p.add_argument("--out")
    p.add_argument("--only", help="steps, by comma (--list)")
    p.add_argument("--busy", action="store_true", help="run even while the computer is busy")
    p.add_argument("--list", action="store_true", help="the steps' names")
    p.add_argument("--inner", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--began", type=float, default=0, help=argparse.SUPPRESS)
    a = p.parse_args()
    if a.list:
        print(" ".join(STEPS))
        return 0
    if not a.binary:
        p.error("which tessera-ui?")
    bad = [n for n in (a.only or "").split(",") if n and n not in STEPS]
    if bad:
        p.error("no step " + ", ".join(bad))
    return inner(a) if a.inner else outer(a)


if __name__ == "__main__":
    sys.exit(main())
