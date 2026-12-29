#!/usr/bin/env python3
"""The system part of Software Update's one Update button, without a
terminal: a snapshot, pacman -Syu, Tessera's missing packages, removing the
ones it dropped, then AUR updates with yay or paru. The Tessera part follows,
started by the shell once this is done (services/SoftwareUpdate.qml).

    sysupdate.py run [--fake] [--system] [--snapshot snapper|timeshift]
                     [--ignore a,b] [--install a,b] [--remove a,b] [--aur]
                     [--aur-install a,b]
--aur-install: these packages from the AUR (and their dependencies, from the
repositories too), in the AUR step instead of updates: drivers Settings
offers (a fingerprint reader's). Same single password.
    sysupdate.py run … --features a,b [--face-camera P] [--fprintd-wait]
                     [--login-look J] [--shell D]
--features: Tessera's features (features.py: "Set up the rest of Tessera"),
once the packages are in: the root helper's part over the same channel
as the AUR step's pacman ({"features": true}), then the parts done as you
(features.py apply-user). Same single password. Each feature's result is
in status.json's "features" ({id: {"ok", "error"}}); one that fails never
stops the others.
    sysupdate.py run … --lock FILE
--lock: a Tessera version's package lock (a bundle's manifest, or its
"packages"; tools/tessera-bundle.py): the root helper holds the Hyprland
family and Quickshell at the tested versions (moving them there first, from
the repositories or Arch's archive) and leaves the rest to --system. The
Tessera update runs this from the version it's installing, before swapping
it in (tools/tessera-update.py), so its own root helper is the one used.
    sysupdate.py run --undo [--snapshot …]
                                go back to before the last update: the
                                package versions it replaced, from pacman's
                                cache (or Arch's archive), one password
    sysupdate.py undo-check     JSON: what going back would do (Settings)
    sysupdate.py undo --terminal
                                the same in a terminal, asking first
                                (tessera undo-update, the recovery screen)
    sysupdate.py cancel         stop it while it's still waiting for the password
    sysupdate.py helper-status  exit 0 when Tessera's root helper is installed
                                and the same as this folder's; JSON on
                                stdout: {"current", "login": the login
                                screen's tessera-ui is behind yours}

Everything that needs root is one pkexec (one password, asked at the
start, never in the middle): Tessera's root helper (tessera-root.py update),
with the steps in order: snapshot → its own files when they changed
(setup: /usr/lib/tessera, the polkit action and rule) → pacman -Syu [--ignore
held] → pacman -S --needed <missing> → pacman -Rns <dropped>. It stops at the
first failure. The installed copy (/usr/lib/tessera/tessera-root) runs when it's
up to date; otherwise this folder's, which installs itself (setup).
AUR updates run after it as you, while the root part waits: yay/paru get
--sudo tessera-sudo, which hands each pacman command to this job over a
socket only it can use (sudo.sock, 0600, with a secret for this run), and
this job to the root part over its stdin (a socket pair). The root part
runs pacman alone, its arguments checked, and ends when this job closes
its end. No second password.

Everything goes to $XDG_RUNTIME_DIR/tessera-sysupdate/:
    status.json  what's happening, rewritten whole on each change (the shell
                 reads it: Updates.qml); survives shell restarts
    log          the full output, as a terminal would show it
    root.log     what the root part writes (a file, not a pipe: pacman never
                 depends on this job being alive, so it can't be cut off by a
                 broken pipe mid-transaction); this job follows it into log
    lock         held (flock) for the whole run: one update at a time; a
                 status that says "running" with the lock free was interrupted
    auth.pid     the pkexec waiting for the password
    sudo.sock    tessera-sudo's way in, during the AUR step only

Root comes from pkexec, so the password is asked by Tessera's own dialog (its
polkit agent). The job must run in the login session (setsid from the shell,
not systemd-run --user): polkit finds the agent through the session.
Cancel only works while pkexec waits for the password. The root part's first
line is a marker ("@@authenticated"); from then on Cancel is ignored: pacman
runs as root, can't be signalled by us, and stopping a transaction midway
would break the system anyway. Cancel signals only the job holding the lock,
checked by its start time (a stale pid may belong to anything by now).

--fake (or TESSERA_FAKE_SYSUPDATE=1, and always in the dev sandbox) replays a
canned pacman run with delays: the whole UI, nothing installed.
"""
import fcntl
import hashlib
import hmac
import importlib.util
import json
import os
import re
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import sys
import threading
import time

# (the shell's own RUST_BACKTRACE, inherited: paru, written in Rust, then
# put a stack trace in its error, and Software Update showed "8: <unknown> …
# __libc_start_main" instead of what went wrong)
os.environ.pop("RUST_BACKTRACE", None)
os.environ.pop("RUST_LIB_BACKTRACE", None)

RUN = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
DIR = os.path.join(RUN, "tessera-sysupdate")
STATUS = os.path.join(DIR, "status.json")
LOG = os.path.join(DIR, "log")
LOCK = os.path.join(DIR, "lock")
AUTH = os.path.join(DIR, "auth.pid")
ROOTLOG = os.path.join(DIR, "root.log")
SUDO_SOCKET = os.path.join(DIR, "sudo.sock")
HERE = os.path.dirname(os.path.realpath(__file__))  # (the real folder, from the Material look's links too)
SHELL = os.path.dirname(os.path.dirname(HERE))  # (where the root helper's setup reads from)
SHIM = os.path.join(HERE, "tessera-sudo")
SOURCE = os.path.join(HERE, "tessera-root.py")  # the root helper, as installed by setup
SYSTEM = os.environ.get("TESSERA_SYSTEM_ROOT", "/")  # (tests)
INSTALLED = os.path.join(SYSTEM, "usr/lib/tessera/tessera-root")
DBLOCK = "/var/lib/pacman/db.lck"
# Updated packages that want a restart of the computer to take effect: the
# kernel (any flavour: linux-zen, linux-cachyos-lts), its firmware and
# microcode, graphics drivers (mesa, NVIDIA, Vulkan drivers, X drivers),
# systemd, glibc and D-Bus. A kernel's headers or docs don't.
RESTART = re.compile(r"^(linux(-[a-z0-9]+)*|linux-firmware.*|systemd|systemd-libs|systemd-sysvcompat|glibc|lib32-glibc|"
                     r"mesa|lib32-mesa|vulkan-(radeon|intel|nouveau|swrast|virtio)|lib32-vulkan-(radeon|intel)|"
                     r"nvidia.*|lib32-nvidia.*|xf86-video-.*|amd-ucode|intel-ucode|dbus|dbus-broker.*)$")
NOT_RESTART = re.compile(r"^linux(-[a-z0-9]+)*-(headers|docs)$|^linux-api-headers$|^linux-tools.*$")


def needs_restart(pkg):
    """Does updating PKG need the computer restarted to take effect?"""
    return bool(RESTART.match(pkg)) and not NOT_RESTART.match(pkg)

state = {
    "state": "running",   # running | done | error | cancelled
    "phase": "starting",  # starting | auth | sync | download | install | hooks | aur | build | done
    "steps": [],          # the planned steps: snapshot, system, packages, remove, aur
    "step": "",           # the one running
    "text": "Starting",
    "done": 0, "total": 0, "percent": 0,
    "package": "",
    "upgraded": [],
    "restart": False,
    "aur": False,
    "features": {},       # (--features) {id: {"ok", "error"}}
    # "glass": set when the glass plugin was built again (glass_step)
    "error": "",
    "started": time.time(), "finished": 0,
    "pid": os.getpid(),
    "pidStart": "",  # the job's start time (/proc/<pid>/stat field 22): cancel checks it
}
log = None
cancel_asked = False
authed = False   # the root part has started: no more cancelling
asking = None    # the pkexec waiting for the password
root_done = False  # the root part's pacman steps finished (it waits for the AUR step)
root_proc = None   # the root part, kept until the AUR step is over


def start_time(pid):
    """A process's start time (clock ticks since boot), "" if it's gone."""
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return ""


def save():
    tmp = STATUS + ".new"
    with open(tmp, "w") as f:
        json.dump(state, f)
    os.replace(tmp, STATUS)


def set_(**kw):
    state.update(kw)
    save()


def out(line):
    log.write(line + "\n")
    log.flush()


# ── Reading pacman (and yay/paru) output ────────────────────────────────
# The run is split into weighted parts so one percentage covers it all:
# pacman 0–90 (sync 0–5, download 5–45, install 45–85, hooks 85–90), AUR 90–100
# (or pacman 0–100 when there's nothing from the AUR).
span = (0, 100)


def at(lo, hi, frac):
    a, b = span
    p = a + (b - a) * (lo + (hi - lo) * max(0.0, min(1.0, frac))) / 100
    return int(max(state["percent"], min(99, p)))


WEIGHT = {"snapshot": 6, "setup": 1, "hold": 1, "system": 64, "lock": 20, "packages": 12, "remove": 4, "aur": 14, "undo": 60, "features": 10}


def begin(step):
    """A step starts: its share of the percentage, and its name."""
    global span
    steps = state["steps"] or [step]
    total = sum(WEIGHT.get(x, 10) for x in steps)
    before = sum(WEIGHT.get(x, 10) for x in steps[:steps.index(step)]) if step in steps else 0
    span = (100 * before / total, 100 * (before + WEIGHT.get(step, 10)) / total)
    text = {"snapshot": "Taking a snapshot", "setup": "Setting up Tessera's system helper", "system": "Checking for updates", "packages": "Installing Tessera's packages",
            "hold": "Holding the tested packages", "lock": "Moving the held packages to their tested versions",
            "remove": "Removing unused packages", "aur": "Updating from the AUR",
            "undo": "Going back to the earlier versions", "features": "Setting up features"}.get(step, step)
    set_(step=step, phase=step if step != "system" else "sync", text=text, done=0, total=0, percent=at(0, 0, 0))


def feature_line(s):
    """The root helper's "@@feature <id> start|ok|failed <why>": its result
    into the status. Returns whether it was one."""
    m = re.match(r"^@@feature ([a-z]+) (start|ok|failed)\s*(.*)$", s)
    if not m:
        return False
    if m.group(2) == "start":
        set_(text="Setting up " + FEATURE_WORDS.get(m.group(1), m.group(1)))
    else:
        f = dict(state["features"])
        f[m.group(1)] = {"ok": m.group(2) == "ok", "error": m.group(3).strip()}
        set_(features=f)
    return True


# What the status says while a feature is set up
FEATURE_WORDS = {"fingerprint": "the fingerprint reader", "face": "face unlock", "bluetooth": "Bluetooth",
                 "power": "energy modes", "quickshare": "Quick Share", "login": "the login screen",
                 "bootsplash": "the boot animation", "look": "the desktop look", "captions": "live captions", "autorotate": "screen rotation",
                 "battery": "the battery guard", "monitors": "external monitor brightness", "printers": "printers",
                 "phonefiles": "files on your phone"}


def parse(line, aur=False):
    s = line.strip()
    if not s:
        return
    if s.startswith("@@step "):
        begin(s[7:].strip())
        return
    if feature_line(s):
        return
    if s.startswith(":: Synchronizing package databases"):
        set_(phase="sync", text="Checking for updates", percent=at(0, 5, 0))
        return
    m = re.match(r"^Packages \((\d+)\)\s*(.*)$", s)
    if m:
        set_(total=int(m.group(1)), done=0)
        return
    if s.startswith(":: Retrieving packages"):
        set_(phase="download", text="Downloading", done=0, percent=at(5, 45, 0))
        return
    # non-tty pacman: "<pkg> downloading..." per file
    m = re.match(r"^(\S+) downloading\.\.\.$", s)
    if m and state["phase"] == "download":
        d = state["done"] + 1
        t = max(state["total"], d)
        set_(done=d, package=m.group(1), text=f"Downloading {d} of {t}", percent=at(5, 45, d / t))
        return
    if s.startswith(":: Processing package changes") or s.startswith("(1/") and "checking keys" in s:
        set_(phase="install", text="Installing", done=0, percent=at(45, 85, 0))
        return
    m = re.match(r"^\(\s*(\d+)/(\d+)\)\s+(upgrading|installing|reinstalling|downgrading|removing)\s+(\S+)", s)
    if m:
        d, t, verb, pkg = int(m.group(1)), int(m.group(2)), m.group(3), m.group(4)
        up = state["upgraded"] + ([pkg] if verb != "removing" and pkg not in state["upgraded"] else [])
        word = "Removing" if verb == "removing" else "Installing"
        set_(phase="install", done=d, total=t, package=pkg, upgraded=up,
             restart=state["restart"] or needs_restart(pkg),
             text=f"{word} {d} of {t}", percent=at(45, 85, d / t))
        return
    if s.startswith(":: Running post-transaction hooks"):
        set_(phase="hooks", text="Finishing up", percent=at(85, 100, 0))
        return
    # yay / paru building an AUR package
    m = re.match(r"^==> Making package: (\S+)", s)
    if m:
        set_(phase="build", package=m.group(1), text=f"Building {m.group(1)}", percent=at(10, 80, 0.2))
        return


def feed(line, aur):
    global authed, root_done
    line = line.rstrip("\n").split("\r")[-1]  # (\r progress bars, just in case)
    if line == "@@authenticated":
        authed = True
        if state["phase"] == "auth":
            set_(phase="sync", text="Checking for updates")
        return
    if line == "@@root-done":
        root_done = True
        return
    out(line)
    parse(line, aur)


def stream(cmd, aur=False, env=None):
    """Runs cmd as you (the AUR helper), logging and parsing each line.
    Returns the exit code."""
    out("$ " + " ".join(cmd))
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                         env=env, text=True, errors="replace", bufsize=1)
    for line in p.stdout:
        feed(line, aur)
    return p.wait()


def stream_root(cmd, env=None, stdin=subprocess.DEVNULL):
    """Runs the pkexec'd root part. Its output goes to a file this job opened
    (handed over as its stdout, so nothing is opened by path as root), and
    this job follows the file: if the job dies, root carries on unharmed.
    Returns its exit code, or 0 once it says "@@root-done" (it then waits
    for the AUR step's pacman commands, on stdin: root_proc)."""
    global asking, root_proc
    out("$ " + " ".join(cmd[:3]) + " …")
    with open(ROOTLOG, "w") as w:
        asking = subprocess.Popen(cmd, stdout=w, stderr=subprocess.STDOUT, stdin=stdin, env=env)
    root_proc = asking
    with open(AUTH, "w") as f:
        f.write(f"{asking.pid} {start_time(asking.pid)}")
    set_(phase="auth", text="Waiting for your password")
    pos = 0
    rest = ""
    with open(ROOTLOG, errors="replace") as r:
        while True:
            done = asking.poll() is not None or root_done
            r.seek(pos)
            chunk = r.read()
            pos = r.tell()
            rest += chunk
            *lines, rest = rest.split("\n")
            for line in lines:
                feed(line, False)
            if done:
                if rest and not root_done:
                    feed(rest, False)
                break
            time.sleep(0.2)
    code = 0 if root_done else asking.returncode
    asking = None
    try:
        os.unlink(AUTH)
    except FileNotFoundError:
        pass
    return code


# A program's stack trace in the log ("stack backtrace:", "  8: <unknown>",
# "      at src/main.rs:12"): never what went wrong, so never in the error shown
BACKTRACE = re.compile(r"^\s*(stack backtrace:|\d+: |at \S+:\d+|note: run with `RUST_BACKTRACE)")


def glass_source(shell=None, data=None):
    """Tessera's folder with the glass plugin's sources and its build script
    (the checkout this runs from, else the one it was installed from, else
    the sources the installer kept); "" for a bundle (its plugin comes built,
    for the Hyprland it holds) or when there's none"""
    data = data or os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "tessera")
    try:
        with open(os.path.join(data, "source")) as f:
            source = f.read().strip()
    except OSError:
        source = ""
    for d in (os.path.dirname(shell or SHELL), source, os.path.join(data, "src")):
        if not d:
            continue
        if os.path.isfile(os.path.join(d, "bundle.json")):
            return ""
        if all(os.path.isfile(os.path.join(d, "tools", n)) for n in ("build-plugin.sh", "glass-abi.py")):
            return d
    return ""


def glass_step(source=None):
    """The last step of an update, as you: Hyprland or a library it's built
    with changed, so the glass plugin is built again now, not after the next
    login has refused it (22 Dec: hyprgraphics alone; glass was gone, and
    nothing said why). It's never loaded here: the Hyprland that runs is still
    the old one. status.json's "glass": {"built", "error", "login", "why"}"""
    if HEALTH_FAKE["on"] or not authed or "glass" in state:
        return
    # (a made-up system root, the tests': its update changed nothing here, and
    # the plugin it would look at is your real one)
    if source is None and os.path.realpath(SYSTEM) != "/":
        return
    source = glass_source() if source is None else source
    abi = os.path.join(source, "tools", "glass-abi.py")
    if not source or subprocess.run([sys.executable, "-I", abi, "stale"], stdin=subprocess.DEVNULL, capture_output=True, timeout=60).returncode != 0:
        return
    set_(glass={"built": False, "error": "", "login": False, "why": ""}, phase="glass", package="",
         text="Rebuilding glass for the updated Hyprland", percent=max(state["percent"], 99))
    env = {k: v for k, v in os.environ.items() if k not in ("TESSERA_PLUGIN_DEST", "TESSERA_PLUGIN_INNER")}
    try:
        r = subprocess.run(["bash", os.path.join(source, "tools", "build-plugin.sh"), "--if-stale"], stdin=subprocess.DEVNULL,
                           capture_output=True, text=True, errors="replace", env=env, timeout=1800)
        text, ok = (r.stdout or "") + (r.stderr or ""), r.returncode == 0
    except subprocess.TimeoutExpired:
        text, ok = "error: the build took too long", False
    out(text.rstrip())
    why = next((x.strip()[7:] for x in text.splitlines() if x.strip().startswith("error: ")), "" if ok else "its log says why")
    asked = subprocess.run([sys.executable, "-I", abi, "login"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
    set_(glass={"built": ok, "error": why, "login": asked.returncode == 0, "why": asked.stdout.strip()})


def finish(st, text, error=""):
    if st in ("done", "error"):
        # (an update that stopped partway may have changed Hyprland already)
        try:
            glass_step()
        except (OSError, subprocess.SubprocessError) as e:
            out(f"sysupdate: the glass plugin wasn't checked ({e})")
    set_(state=st, phase="done", text=text, error=error, finished=time.time(),
         percent=100 if st == "done" else state["percent"])
    # (Settings → Health: a system update's end, worked or failed; failed
    # twice in a row is an alert. Not the fake run's, nor an install's)
    if state.get("kind") == "update" and not HEALTH_FAKE["on"] and st in ("done", "error"):
        health_record(st == "done", text + (": " + error if error else ""))


HEALTH_FAKE = {"on": False}  # (this run is the fake one: nothing recorded)
# The root part's boot check, at its end (tessera-root.py boot_check_and_repair)
BOOT_CHECK = os.path.join(SYSTEM, "var/lib/tessera/boot-check.json")


def boot_check_notice(path=None, notify=None):
    """After the root part: whether the next login will work (the root
    helper checked as its last step, and undid its own part in anything
    wrong). Anything found goes in status.json's "bootCheck" and is said
    loudly, in Software Update and as a notification, before anyone logs out
    or restarts. Returns the record read, or None."""
    try:
        with open(path or BOOT_CHECK) as f:
            rec = json.load(f)
    except (OSError, ValueError):
        return None
    if not isinstance(rec, dict) or not isinstance(rec.get("time"), (int, float)) or rec["time"] < state["started"] - 5:
        return None  # (an older helper, or an older check: nothing about this update)
    problems = [p.get("what", "") for p in rec.get("problems") or [] if isinstance(p, dict)]
    did = [d for d in rec.get("did") or [] if isinstance(d, str)]
    set_(bootCheck={"ok": bool(rec.get("ok")), "problems": problems, "did": did})
    if rec.get("ok") and not did:
        return rec
    if problems:
        title = "Don't log out or restart yet"
        body = ("The login screen may not start: " + "; ".join(problems[:3])
                + ". Open Settings → Health → Login screen, or see docs/RECOVERY.md.")
    else:
        title = "The login screen was repaired"
        body = "Tessera undid its own change that would have stopped the login screen: " + "; ".join(did[:3]) + \
            ". Settings → Health shows what, and how to put it back once fixed."
    set_(text=(state.get("text") or "Updated") + (" — the login screen needs attention" if problems else " — the login screen was repaired"),
         error=((state.get("error") or "") + " " + title + ": " + body).strip())
    out(f"sysupdate: {title}: {body}")
    try:
        (notify or subprocess.run)(["notify-send", "-u", "critical", "-a", "Software Update", "-i", "dialog-warning", title, body],
                                   stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        pass
    return rec


def health_record(ok, why):
    """The update's end in the health record (health_event.py, beside this)"""
    try:
        spec = importlib.util.spec_from_file_location("health_event", os.path.join(HERE, "health_event.py"))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        mod.update("system", ok, "" if ok else why, "system")
    except Exception:  # (never the update's failure)
        pass


def tail(n=6):
    try:
        with open(LOG, errors="replace") as f:
            lines = [l.rstrip() for l in f if l.strip() and not l.startswith("$ ") and not BACKTRACE.match(l)]
        return "\n".join(lines[-n:])
    except OSError:
        return ""


def aur_helper():
    for h in ("yay", "paru"):
        if shutil.which(h):
            return h
    return ""


def repo_has(package):
    """In the distribution's own repositories (CachyOS, EndeavourOS, Garuda
    and chaotic-aur carry yay and paru; Arch itself doesn't)."""
    try:
        return subprocess.run(["pacman", "-Si", "--", package], capture_output=True, timeout=20).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def aur_setup():
    """How the AUR step is done on this system: (helper, repo packages the
    root step installs first, whether yay is built first). yay or paru when
    there; pamac on Manjaro; else yay or paru from the repositories; else
    yay-bin built from the AUR with makepkg (base-devel and git first)."""
    h = aur_helper()
    if h:
        return h, [], False
    if shutil.which("pamac"):
        return "pamac", [], False
    for cand in ("yay", "paru"):
        if repo_has(cand):
            return cand, [cand], False
    return "yay", [p for p in ("base-devel", "git") if not installed(p)], True


AUR_GIT = "https://aur.archlinux.org"
AUR_MIRROR = "https://github.com/archlinux/aur.git"  # Arch's own mirror of the AUR (tools/pac.sh: aur_clone)


def aur_answers():
    try:
        return subprocess.run(["curl", "-fsI", "--connect-timeout", "5", "--max-time", "8", "-o", "/dev/null", AUR_GIT + "/"],
                              timeout=15).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def pac_sh():
    """tools/pac.sh of the Tessera this shell came from: next to this shell
    folder (a checkout's shell/), else the source the installer wrote down."""
    cand = [os.path.join(os.path.dirname(SHELL), "tools", "pac.sh")]
    data = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    try:
        with open(os.path.join(data, "tessera", "source")) as f:
            cand.append(os.path.join(f.read().strip(), "tools", "pac.sh"))
    except OSError:
        pass
    return next((c for c in cand if os.path.isfile(c)), None)


def stale_mirrors():
    """The mirror lists that are behind (tools/pac.sh mirrors-stale: under
    10 s, nothing changed), for the root part to re-rank before pacman -Syu."""
    script = pac_sh()
    if not script:
        return []
    try:
        r = subprocess.run(["bash", script, "mirrors-stale"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return []
    lists = []
    for line in r.stdout.splitlines():
        path, _, why = line.partition("\t")
        if path:
            out(f"Mirrors: {path}: {why}; re-ranking them first")
            lists.append(path)
    return lists


def bootstrap_yay(env):
    """yay-bin from the AUR, built as you (makepkg), installed through the
    root part (tessera-sudo pacman -U). Returns 0 when yay is there."""
    work = tempfile.mkdtemp(prefix="tessera-yay-")
    try:
        out("==> Getting yay (an AUR helper) first")
        quiet = dict(env, GIT_TERMINAL_PROMPT="0")
        code = stream(["git", "clone", "--depth", "1", AUR_GIT + "/yay-bin.git", os.path.join(work, "yay-bin")], aur=True, env=quiet) \
            if aur_answers() else 1
        if code != 0:
            # (the AUR down: Arch's GitHub mirror of it, a branch per package)
            out("==> The AUR isn't answering: getting yay-bin from Arch's GitHub mirror of the AUR")
            shutil.rmtree(os.path.join(work, "yay-bin"), ignore_errors=True)
            code = stream(["git", "clone", "--depth", "1", "--branch", "yay-bin", "--single-branch", AUR_MIRROR,
                           os.path.join(work, "yay-bin")], aur=True, env=quiet)
        if code != 0:
            return code
        code = stream(["sh", "-c", 'cd "$1" && makepkg --noconfirm', "sh", os.path.join(work, "yay-bin")], aur=True, env=env)
        if code != 0:
            return code
        # (where makepkg put it: PKGDEST and PKGEXT can be set in makepkg.conf)
        try:
            listed = subprocess.run(["makepkg", "--packagelist"], cwd=os.path.join(work, "yay-bin"), capture_output=True,
                                    text=True, timeout=60, env=env).stdout.split()
        except (OSError, subprocess.SubprocessError):
            listed = []
        built = [f for f in listed if os.path.isfile(f) and "-debug-" not in os.path.basename(f)]
        if not built:
            out("Building yay didn't leave a package to install.")
            return 1
        return stream([SHIM, "pacman", "-U", "--noconfirm", built[0]], aur=True, env=env)
    finally:
        shutil.rmtree(work, ignore_errors=True)


# ── The fake run (sandbox / testing) ────────────────────────────────────
FAKE = [
    (0.6, ":: Synchronizing package databases..."),
    (0.4, " core downloading..."), (0.3, " extra downloading..."), (0.3, " multilib downloading..."),
    (0.5, ":: Starting full system upgrade..."),
    (0.3, "resolving dependencies..."), (0.2, "looking for conflicting packages..."),
    (0.3, ""), (0.1, "Packages (5) firefox-133.0-1  linux-6.12.1.arch1-1  mesa-1:24.3.1-1  python-3.13.1-1  vim-9.1.0900-1"),
    (0.2, ""), (0.2, "Total Download Size:   312.40 MiB"), (0.1, "Total Installed Size:  980.12 MiB"),
    (0.1, "Net Upgrade Size:       12.30 MiB"), (0.4, ":: Proceed with installation? [Y/n] "),
    (0.2, ":: Retrieving packages..."),
    (1.0, " firefox-133.0-1-x86_64 downloading..."), (1.4, " linux-6.12.1.arch1-1-x86_64 downloading..."),
    (0.8, " mesa-1:24.3.1-1-x86_64 downloading..."), (0.5, " python-3.13.1-1-x86_64 downloading..."),
    (0.3, " vim-9.1.0900-1-x86_64 downloading..."),
    (0.5, "(5/5) checking keys in keyring"), (0.4, "(5/5) checking package integrity"),
    (0.3, "(5/5) loading package files"), (0.3, "(5/5) checking for file conflicts"),
    (0.3, "(5/5) checking available disk space"), (0.3, ":: Processing package changes..."),
    (0.9, "(1/5) upgrading firefox"), (1.2, "(2/5) upgrading linux"), (0.7, "(3/5) upgrading mesa"),
    (0.6, "(4/5) upgrading python"), (0.3, "(5/5) upgrading vim"),
    (0.3, ":: Running post-transaction hooks..."),
    (0.6, "(1/3) Updating module dependencies..."), (0.9, "(2/3) Updating linux initcpios..."),
    (0.3, "(3/3) Arming ConditionNeedsUpdate..."),
]


FAKE_STEP = {
    "undo": [(0.4, "loading packages..."), (0.3, "warning: downgrading package mesa (25.2.1-1 => 25.1.6-1)"),
             (0.3, ":: Processing package changes..."), (0.6, "(1/2) downgrading mesa"), (0.6, "(2/2) downgrading lib32-mesa")],
    "snapshot": [(0.8, "Creating snapshot: Before Tessera update"), (0.6, "Snapshot 412 created")],
    "packages": [(0.4, "resolving dependencies..."), (0.3, ":: Processing package changes..."),
                 (0.8, "(1/1) installing gpu-screen-recorder")],
    "remove": [(0.4, "checking dependencies..."), (0.6, "(1/1) removing mactahoe-gtk-theme")],
    "aur": [(0.6, ":: Searching AUR for updates..."), (0.8, "==> Making package: apple_cursor 2.0.1-1"),
            (1.5, "==> Finished making: apple_cursor 2.0.1-1"), (0.6, "(1/1) upgrading apple_cursor")],
}


def fake_run(plan):
    global authed
    set_(phase="auth", text="Waiting for your password")
    for _ in range(15):
        time.sleep(0.1)
        if cancel_asked:
            return finish("cancelled", "Update cancelled")
    authed = True  # (as if "@@authenticated" arrived: no cancelling from here)
    set_(phase="sync", text="Checking for updates")
    out("(simulated: nothing is installed)")
    for step in plan["steps"]:
        out(f"@@step {step}")
        parse(f"@@step {step}")
        for delay, line in (FAKE if step == "system" else FAKE_STEP.get(step, [])):
            time.sleep(delay)
            out(line)
            parse(line)
        if step == "features":
            # (the sandbox's: each set up but the first with a root part,
            # so Settings shows both kinds of result)
            first = next((x for x in plan["features"] if x in ROOT_FEATURES), "")
            for x in plan["features"]:
                time.sleep(0.3)
                line = f"@@feature {x} failed simulated: nothing is set up in the sandbox" if x == first else f"@@feature {x} ok"
                out(line)
                parse(line)
    if plan.get("features"):
        failed = [k for k, v in state["features"].items() if not v["ok"]]
        return finish("done", "Set up" if not failed else f"Set up, {len(failed)} didn't finish")
    finish("done", "Updated")


# ── Going back (Settings → Software Update, the recovery screen) ────────
# Each run that changed packages is written down: which versions it
# replaced (pacman -Q before and after), the last few kept. Going back puts
# the replaced versions back with pacman -U, from pacman's cache (or yay's
# and paru's, for AUR packages; else Arch's own archive): your files and
# settings aren't touched, packages the update added stay. A version you
# went back from is then skipped by Software Update until a newer one comes.
_state = os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")
STATE_DIR = os.path.join(_state, "tessera")
HISTORY = os.path.join(STATE_DIR, "updates.json")
KEEP = 5
ARCHIVE = "https://archive.archlinux.org/packages"
PKGFILE = re.compile(r"^(?P<name>.+)-(?P<ver>[^-/]+-[^-/]+)-(?P<arch>[^-/]+)\.pkg\.tar\.(zst|xz|gz|bz2)$")


def query():
    """{name: version} of everything installed, None if pacman can't say."""
    try:
        r = subprocess.run(["pacman", "-Q"], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return None
    if r.returncode != 0:
        return None
    return dict(l.split(None, 1) for l in r.stdout.splitlines() if len(l.split()) == 2)


def history():
    try:
        with open(HISTORY) as f:
            h = json.load(f)
        if isinstance(h, dict):
            h.setdefault("updates", [])
            h.setdefault("skip", {})
            return h
    except (OSError, ValueError):
        pass
    return {"updates": [], "skip": {}}


def save_history(h):
    os.makedirs(STATE_DIR, exist_ok=True)
    tmp = HISTORY + ".new"
    with open(tmp, "w") as f:
        json.dump(h, f)
    os.replace(tmp, HISTORY)


def record(before, after, kind, at=None):
    """Writes down what a run changed: [name, from, to] (None: not there)."""
    if before is None or after is None:
        return None
    changes = [[n, before.get(n), after.get(n)] for n in sorted(set(before) | set(after)) if before.get(n) != after.get(n)]
    if not changes:
        return None
    h = history()
    entry = {"at": at or time.time(), "kind": kind, "changes": changes}
    h["updates"] = (h["updates"] + [entry])[-KEEP:]
    # (a skipped package that changed since: no longer skipped)
    for n, _, _ in changes:
        h["skip"].pop(n, None)
    save_history(h)
    return entry


def last_update(h):
    """The latest update, when it's the latest run and not gone back from."""
    ups = [u for u in h["updates"] if u.get("kind") in ("update", "undo")]
    if not ups or ups[-1].get("kind") != "update" or ups[-1].get("undone"):
        return None
    return ups[-1]


def cache_dirs():
    dirs = []
    try:
        r = subprocess.run(["pacman-conf", "CacheDir"], capture_output=True, text=True, timeout=10)
        dirs = [l.strip() for l in r.stdout.splitlines() if l.strip()]
    except (OSError, subprocess.SubprocessError):
        pass
    home = os.path.expanduser("~")
    # (yay and paru keep the AUR packages they built in each one's folder)
    return (dirs or ["/var/cache/pacman/pkg/"]) + [os.path.join(home, ".cache/yay"), os.path.join(home, ".cache/paru/clone")]


def foreign_packages():
    """pacman -Qmq: the packages not from a repository (the AUR's)"""
    try:
        r = subprocess.run(["pacman", "-Qmq"], capture_output=True, text=True, timeout=30, env=dict(os.environ, LANG="C", LC_ALL="C"))
        return set(r.stdout.split())
    except (OSError, subprocess.SubprocessError):
        return set()


def package_files(dirs):
    """(name, version) -> path, for every package file in these folders
    (and one level down: yay's and paru's per-package folders)."""
    found = {}
    for d in dirs:
        try:
            top = list(os.scandir(d))
        except OSError:
            continue
        for e in top:
            entries = [e]
            if e.is_dir(follow_symlinks=False):
                try:
                    entries = list(os.scandir(e.path))
                except OSError:
                    continue
            for f in entries:
                m = PKGFILE.match(f.name)
                if m and f.is_file():
                    found.setdefault((m["name"], m["ver"]), f.path)
    return found


def in_archive(name, ver, opener=None):
    """Arch's archive of every package version it shipped: the URL, or ""."""
    import urllib.request
    opener = opener or urllib.request.urlopen
    for arch in ("x86_64", "any"):
        for ext in ("zst", "xz"):
            url = f"{ARCHIVE}/{name[0]}/{name}/{name}-{ver}-{arch}.pkg.tar.{ext}"
            try:
                with opener(urllib.request.Request(url, method="HEAD", headers={"User-Agent": "Tessera"}), timeout=10) as r:
                    if r.status == 200:
                        return url
            except Exception:  # noqa: BLE001 (404, offline: not there)
                pass
    return ""


def held_packages(path=None):
    """The packages Tessera holds at its tested versions (IgnorePkg in
    /etc/pacman.d/tessera-hold.conf, tessera-root update --lock)"""
    try:
        with open(path or os.environ.get("TESSERA_HOLD_CONF") or "/etc/pacman.d/tessera-hold.conf") as f:
            text = f.read()
    except OSError:
        return set()
    out = set()
    for line in text.splitlines():
        k, _, v = line.partition("=")
        if k.strip() == "IgnorePkg":
            out |= set(v.split())
    return out


def undo_plan(h=None, installed=None, files=None, archive=in_archive, held=None):
    """What going back would do: {"at", "packages": [{name, from, to}],
    "files", "missing", "kept": [{name, why}]}; {} when there's nothing to
    go back from. Never a package Tessera holds, nor one a later Tessera
    update moved again (its package lock): its tested version stays."""
    h = h or history()
    u = last_update(h)
    if not u:
        return {}
    held = held_packages() if held is None else set(held)
    later = set()
    for e in h["updates"][h["updates"].index(u) + 1:]:
        if e.get("kind") in ("lock", "install"):
            later |= {c[0] for c in e.get("changes") or [] if c}
    installed = installed if installed is not None else (query() or {})
    files = files if files is not None else package_files(cache_dirs())
    # (a repository package's file never from your own folders: the root
    # helper refuses it, audit #74; pacman's cache or Arch's archive instead)
    home = os.path.expanduser("~").rstrip("/") + "/"
    foreign = foreign_packages() if any(str(v).startswith(home) for v in files.values()) else set()
    out = {"at": u["at"], "packages": [], "files": [], "missing": [], "kept": []}
    for name, frm, to in u["changes"]:
        if frm is None or installed.get(name) == frm:
            continue  # (added by the update: stays; or already back)
        if name in held or name in later:
            out["kept"].append({"name": name, "why": "held by Tessera at its tested version" if name in held else
                                "moved again by a Tessera update since"})
            continue
        out["packages"].append({"name": name, "from": frm, "to": to})
        path = files.get((name, frm))
        if path and path.startswith(home) and name not in foreign:
            path = None
        path = path or archive(name, frm)
        if path:
            out["files"].append(path)
        else:
            out["missing"].append(f"{name} {frm}")
    return out


def gone_back(u_at, packages):
    """After going back: the update is marked, and the versions you left are
    skipped until newer ones come."""
    h = history()
    for u in h["updates"]:
        if u.get("at") == u_at:
            u["undone"] = True
    for p in packages:
        if p.get("to"):
            h["skip"][p["name"]] = p["to"]
    save_history(h)


FAKE_UNDO = {"at": time.time() - 3 * 3600, "packages": [{"name": "mesa", "from": "25.1.6-1", "to": "25.2.1-1"},
                                                     {"name": "lib32-mesa", "from": "25.1.6-1", "to": "25.2.1-1"}],
             "files": ["/var/cache/pacman/pkg/mesa-25.1.6-1-x86_64.pkg.tar.zst"], "missing": []}


def undo_terminal():
    """tessera undo-update: the same, in a terminal (the desktop may not be
    there), asking first. pkexec asks for the password right there."""
    plan = undo_plan()
    if not plan:
        print("There's no update to go back from.")
        return 1
    when = time.strftime("%A %d %B, %H:%M", time.localtime(plan["at"]))
    n = len(plan["packages"])
    print(f"The update on {when} changed {n} package{'' if n == 1 else 's'}.")
    if plan["missing"]:
        print("These earlier versions aren't on this computer any more, so it can't go back:")
        for m in plan["missing"]:
            print("  " + m)
        return 1
    if not plan["packages"]:
        print("They're already back as they were." if not plan.get("kept") else
              "Nothing to go back: the packages it changed are held at Tessera's tested versions.")
        return 0
    for p in plan["packages"][:20]:
        print(f"  {p['name']}: {p['to'] or '(removed)'} -> {p['from']}")
    if len(plan["packages"]) > 20:
        print(f"  … and {len(plan['packages']) - 20} more")
    for k in plan.get("kept", [])[:20]:
        print(f"  {k['name']}: stays ({k['why']})")
    try:
        if input("Go back to the earlier versions? [y/N] ").strip().lower() not in ("y", "yes"):
            return 1
    except EOFError:
        return 1
    root = [INSTALLED] if os.access(INSTALLED, os.X_OK) else [sys.executable, "-I", SOURCE]
    code = subprocess.run(["pkexec"] + root + ["update", "--downgrade", ",".join(plan["files"])]).returncode
    if code == 0:
        gone_back(plan["at"], plan["packages"])
        print("Done. Restart the computer to use the earlier versions everywhere.")
    else:
        print("Going back didn't finish; nothing was changed.")
    return code


# ── The root helper ─────────────────────────────────────────────────────
# The system part runs before the Tessera part downloads the new version: its
# setup step would install this (older) folder's helper, which then stayed
# one update behind (a fix in the new version, like the firewall's DHCP
# rule, did nothing until the next update). With --incoming REF it installs
# the helper files as the version about to be installed has them.
REF = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._/@~^-]{0,200}$")


def stage_incoming(ref):
    """The files the helper's setup installs, from git REF (the version the
    Tessera part installs next), in the run folder: its path, or None."""
    if not REF.match(ref or ""):
        return None
    repo = os.path.dirname(SHELL)
    out = os.path.join(DIR, "incoming")
    shutil.rmtree(out, ignore_errors=True)
    helper = root_helper()
    optional = getattr(helper, "OPTIONAL_FILES", [])
    for rel, _dest, _mode in helper.FILES + optional:
        try:
            r = subprocess.run(["git", "-C", repo, "show", f"{ref}:shell/{rel}"], capture_output=True, timeout=30)
        except (OSError, subprocess.SubprocessError):
            return None
        if r.returncode != 0:
            if (rel, _dest, _mode) in optional:
                continue  # (a version without it)
            return None
        path = os.path.join(out, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(r.stdout)
    stage_login_tree(repo, ref, out)
    return out


LOGIN_COPY = "/usr/share/tessera/shell"  # the login screen's (./install.sh --greeter)


def stage_login_tree(repo, ref, out, copy=LOGIN_COPY):
    """Where the login screen has its own copy of Tessera, the whole of the
    incoming version too (<out>/tree: shell, material and greeter.lua), for
    the helper's setup to refresh it from. Without it, the copy stays."""
    if not os.path.isdir(copy):
        return
    tree = os.path.join(out, "tree")
    for paths in (["shell", "material", "hypr/greeter.lua"], ["shell", "hypr/greeter.lua"]):
        shutil.rmtree(tree, ignore_errors=True)
        try:
            a = subprocess.run(["git", "-C", repo, "archive", "--format=tar", ref, "--", *paths], capture_output=True, timeout=120)
            if a.returncode != 0:
                continue  # (an older version without material/)
            os.makedirs(tree)
            subprocess.run(["tar", "-x", "-C", tree], input=a.stdout, capture_output=True, timeout=120, check=True)
            return
        except (OSError, subprocess.SubprocessError):
            break
    shutil.rmtree(tree, ignore_errors=True)


def root_helper():
    spec = importlib.util.spec_from_file_location("tessera_root", SOURCE)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def helper_current(folder=None):
    """Whether everything the root helper's setup installs is there and the
    same as in this folder, or `folder` (the incoming version's: else the
    update's root part installs it). An installed file only root may read
    (/etc/polkit-1/rules.d is 0700) can't be compared: it counts as current,
    or the update would offer the helper again every time, for nothing.
    ananicy-cpp's rule counts where ananicy-cpp is, unless it was turned off
    (the helper's marker)."""
    helper = root_helper()
    rule = getattr(helper, "ANANICY_RULE", "")
    if rule and os.path.isdir(os.path.join(SYSTEM, os.path.dirname(rule).lstrip("/"))) \
            and not os.path.exists(os.path.join(SYSTEM, helper.PRIORITY_OFF.lstrip("/"))):
        try:
            with open(os.path.join(SYSTEM, rule.lstrip("/")), "rb") as f:
                if f.read() != helper.ANANICY_TEXT:
                    return False
        except PermissionError:
            pass
        except OSError:
            return False
    wanted = helper.FILES + getattr(helper, "OPTIONAL_FILES", [])
    for rel, dest, mode in wanted:
        try:
            with open(os.path.join(folder or SHELL, rel), "rb") as a:
                mine = a.read()
        except OSError:
            return False
        try:
            with open(os.path.join(SYSTEM, dest.lstrip("/")), "rb") as b:
                if mine != b.read():
                    return False
        except PermissionError:
            continue
        except OSError:
            return False
    return True


LOGIN_UI = "/usr/share/tessera/bin"  # (the login screen's tessera-ui, where the switch put one)
LOGIN_UI_TRUST = "/var/lib/tessera/login-ui-trust.json"  # (root's record of builds trusted for it: tessera-root.py)


def _sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def login_ui_stale(home=None):
    """The login screen has a tessera-ui of its own (or had one: its bin/
    folder), and yours, the installed one, is a different program the root
    helper would accept (tessera-root.py login_ui_vouched: a ready-made
    build its signed manifest names, or a build of yours its record
    matches; the signature itself is root's to check). Then the update's
    root step refreshes it (setup's refresh_login), the one password the
    update asks for anyway. Only ever the installed program: one an update
    has staged, not swapped in yet, waits for the next root step."""
    share = os.path.join(SYSTEM, LOGIN_UI.lstrip("/"))
    if not os.path.isdir(share) or os.path.islink(share):
        return False
    # (the same place root takes it from: tessera-root.py LOGIN_UI_FROM)
    mine = os.path.join(home or os.path.expanduser("~"), ".local/share/tessera/bin/tessera-ui")
    try:
        with open(mine + ".json") as f:
            rec = json.load(f)
        sha = _sha256(mine)
    except (OSError, ValueError):
        return False
    if not isinstance(rec, dict):
        return False
    if rec.get("source") in ("built", "built-tuned", "bundle-built"):
        # (root takes a build of yours once its own record lists it: this
        # update's root step records it, login_ui_build, before it refreshes)
        if rec.get("sha256") != sha:
            return False
    elif rec.get("source") in ("ready-made", "bundle"):
        try:
            m = json.loads(rec.get("manifest") or "")
            variants = m.get("variants") or {}
            key = (lambda v: ((v.get("files") or {}).get("bin/tessera-ui") or {}).get("sha256")) if rec["source"] == "bundle" else \
                (lambda v: ((v.get("programs") or {}).get("tessera-ui") or {}).get("sha256"))
            if not rec.get("minisig") or sha not in {key(v) for v in variants.values() if isinstance(v, dict)}:
                return False
        except (ValueError, AttributeError):
            return False
    else:
        return False
    try:
        return _sha256(os.path.join(share, "tessera-ui")) != sha
    except FileNotFoundError:
        return True
    except OSError:
        return False


def login_ui_build(home=None):
    """The sha256 of your installed tessera-ui when it was built on this
    computer (an update with --how build, ./install.sh's build) and root's
    own record (tessera-root.py LOGIN_UI_TRUST) doesn't list it yet: the
    update's root step then records it (update --trust-built), the admin's
    password for the update being the consent; root checks the program
    itself is that build. "" otherwise (signed, none, changed since)."""
    mine = os.path.join(home or os.path.expanduser("~"), ".local/share/tessera/bin/tessera-ui")
    try:
        with open(mine + ".json") as f:
            rec = json.load(f)
        sha = _sha256(mine)
    except (OSError, ValueError):
        return ""
    if not isinstance(rec, dict) or rec.get("source") not in ("built", "built-tuned", "bundle-built") or rec.get("sha256") != sha:
        return ""
    try:
        with open(os.path.join(SYSTEM, LOGIN_UI_TRUST.lstrip("/"))) as f:
            trusted = json.load(f).get("built")
        if isinstance(trusted, list) and sha in trusted:
            return ""
    except (OSError, ValueError, AttributeError):
        pass  # (none yet, or unreadable: root decides)
    return sha


def root_command(plan, broker):
    """pkexec's arguments for the root part: the installed helper, or this
    folder's (by path, run by Python) when it's missing or out of date."""
    cmd = [INSTALLED] if not plan["setup"] and os.access(INSTALLED, os.X_OK) else [sys.executable, "-I", SOURCE]
    cmd.append("update")
    if plan["snapshot"]:
        cmd += ["--snapshot", plan["snapshot"]]
    if plan["system"]:
        cmd.append("--system")
    for k in ("ignore", "install", "remove", "downgrade", "mirrors"):
        if plan.get(k):
            cmd += ["--" + k, ",".join(plan[k])]
    if plan["setup"]:
        cmd += ["--setup", plan.get("setup_dir") or SHELL]
        # (this folder's helper only, which knows it: see login_ui_build)
        if plan.get("trust_built"):
            cmd += ["--trust-built", plan["trust_built"]]
    if plan.get("lock"):
        cmd += ["--lock", plan["lock"]]
    # (only the features with a part of root's: the rest are packages, or done as you)
    root_ids = [x for x in plan.get("features") or [] if x in ROOT_FEATURES]
    if root_ids:
        cmd += ["--features", ",".join(root_ids)] + plan.get("feature_args", [])
    if broker:
        cmd.append("--broker")
    return cmd


# ── The AUR step's pacman commands ──────────────────────────────────────
class Broker:
    """sudo.sock, for tessera-sudo (started by yay/paru): each request, with
    this run's secret and from this user, goes to the root part over chan;
    its answer comes back the same way. One at a time."""

    def __init__(self, chan):
        self.chan = chan
        self.answers = chan.makefile("rb")
        self.token = secrets.token_hex(16)
        self.lock = threading.Lock()
        self.stop = threading.Event()
        try:
            os.unlink(SUDO_SOCKET)
        except FileNotFoundError:
            pass
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        old = os.umask(0o177)
        try:
            self.srv.bind(SUDO_SOCKET)
        finally:
            os.umask(old)
        os.chmod(SUDO_SOCKET, 0o600)
        self.srv.listen(4)
        self.srv.settimeout(0.5)
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def env(self, env):
        return dict(env, TESSERA_SUDO_SOCKET=SUDO_SOCKET, TESSERA_SUDO_TOKEN=self.token)

    def serve(self):
        while not self.stop.is_set():
            try:
                conn, _ = self.srv.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(target=self.one, args=(conn,), daemon=True).start()

    def one(self, conn):
        def send(obj):
            try:
                conn.sendall((json.dumps(obj) + "\n").encode())
            except OSError:
                pass
        with conn:
            conn.settimeout(None)
            try:
                uid = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]
                req = json.loads(conn.makefile("rb").readline() or b"{}")
            except (OSError, ValueError):
                return
            if uid != os.getuid() or not hmac.compare_digest(str(req.get("token", "")), self.token):
                send({"out": "tessera-sudo: not this update's\n"})
                send({"exit": 1})
                return
            with self.lock:
                try:
                    self.chan.sendall((json.dumps({"argv": req.get("argv"), "cwd": req.get("cwd")}) + "\n").encode())
                except OSError:
                    send({"out": "tessera-sudo: the update's root part has stopped\n"})
                    send({"exit": 1})
                    return
                # Everything up to its exit code, even if tessera-sudo went away
                # (so the next answer is the next request's)
                for line in self.answers:
                    try:
                        conn.sendall(line)
                    except OSError:
                        pass
                    try:
                        if "exit" in json.loads(line):
                            return
                    except ValueError:
                        pass
                send({"out": "tessera-sudo: the update's root part has stopped\n"})
                send({"exit": 1})

    def close(self):
        self.stop.set()
        self.srv.close()
        try:
            os.unlink(SUDO_SOCKET)
        except FileNotFoundError:
            pass


def root_features(chan, env):
    """The root helper's part of the features ({"features": true} over the
    AUR step's channel), its lines into the log and the status; then the
    parts done as you (features.py apply-user). Returns how many failed."""
    try:
        chan.sendall(b'{"features": true}\n')
    except OSError:
        for id in plan_features:
            feature_line(f"@@feature {id} failed the root helper stopped")
        return len(plan_features)
    rest = ""
    for raw in chan.makefile("rb"):
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        if "out" in msg:
            rest += msg["out"]
            *lines, rest = rest.split("\n")
            for line in lines:
                feed(line, False)
        if "exit" in msg:
            break
    if rest:
        feed(rest, False)
    return sum(1 for f in state["features"].values() if not f["ok"])


def user_features(ids, env):
    """features.py apply-user: its JSON lines into the status"""
    if not ids:
        return
    script = os.path.join(HERE, "features.py")
    out("$ features.py apply-user " + " ".join(ids))
    try:
        p = subprocess.Popen([sys.executable, "-I", script, "apply-user"] + ids, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             stdin=subprocess.DEVNULL, env=env, text=True, errors="replace")
    except OSError as e:
        for id in ids:
            feature_line(f"@@feature {id} failed {e}")
        return
    for line in p.stdout:
        try:
            r = json.loads(line)
        except ValueError:
            out(line.rstrip())
            continue
        if not isinstance(r, dict) or not isinstance(r.get("id"), str):
            continue
        set_(text="Setting up " + FEATURE_WORDS.get(r["id"], r["id"]))
        before = state["features"].get(r["id"], {"ok": True, "error": ""})
        f = dict(state["features"])
        f[r["id"]] = {"ok": before["ok"] and bool(r.get("ok")), "error": before["error"] or ("" if r.get("ok") else str(r.get("error", "")))}
        set_(features=f)
        out(("✓ " if r.get("ok") else "! ") + r["id"] + ("" if r.get("ok") else ": " + str(r.get("error", ""))))
    p.wait()


plan_features = []


def end_root(chan):
    """Closes the root part's channel (it ends) and waits for it."""
    global root_proc
    if chan is not None:
        try:
            chan.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        chan.close()
    if root_proc is not None:
        root_proc.wait()
        root_proc = None


# ── The real run ────────────────────────────────────────────────────────
# The root part: tessera-root.py update. Exit codes say which step failed
# (20 snapshot, 21 system, 22 install, 23 remove); "@@step" lines mark
# where it is, "@@root-done" that it's waiting for the AUR step.
# A package name: never starting with "-" (it would pass as a pacman option)
NAME = re.compile(r"^[a-z0-9@_+][a-z0-9@._+-]*$")


# AUR packages that replace one from the repositories: the AUR helper won't
# swap them with --noconfirm ("can not install conflicting packages"), so the
# old one goes first (-Rdd: what needs it is served by the new one, which
# provides it), and comes back if the AUR install doesn't finish (19 Nov:
# Dell's fingerprint driver on system1)
REPLACES = {"libfprint-tod": ["libfprint"]}


def replaced_by(aur_install):
    return [old for new in aur_install for old in REPLACES.get(new, []) if installed(old) and not installed(new)]


def aur_command(helper, plan):
    if helper == "pamac":
        # (Manjaro: pamac builds AUR packages itself and asks for the password its own way)
        if plan.get("aur_install"):
            return ["pamac", "build", "--no-confirm"] + plan["aur_install"]
        cmd = ["pamac", "upgrade", "--aur", "--no-confirm"]
        if plan["ignore"]:
            cmd += ["--ignore", ",".join(plan["ignore"])]  # (what you hold back stays held back)
        return cmd
    if plan.get("aur_install"):
        cmd = [helper, "-S", "--needed", "--noconfirm", "--sudo", SHIM]
        cmd += ["--answerdiff", "None", "--answerclean", "None", "--answeredit", "None"] if helper == "yay" else ["--skipreview"]
        return cmd + ["--"] + plan["aur_install"]
    cmd = [helper, "-Sua", "--noconfirm", "--sudo", SHIM]
    cmd += ["--answerdiff", "None", "--answerclean", "None", "--answeredit", "None"] if helper == "yay" else ["--skipreview"]
    if plan["ignore"]:
        cmd += ["--ignore", ",".join(plan["ignore"])]
    return cmd


def boot_animation_lock():
    """Is pacman's lock the boot animation's (tessera-root.py
    no_package_change)? "busy": it's still at work, "left": it was cut off
    (killed, or the computer went off; another program may have its process
    number since the restart), "": it's not its lock. (24 Dec)"""
    try:
        with open(DBLOCK) as f:
            said = f.read(200)
    except (OSError, UnicodeDecodeError):
        return ""
    m = re.match(r"tessera boot animation (\d+) (\S*)", said)
    if not m:
        return ""
    try:
        with open("/proc/sys/kernel/random/boot_id") as f:
            boot = f.read().strip()
    except OSError:
        boot = m.group(2)
    return "busy" if m.group(2) == boot and os.path.exists("/proc/" + m.group(1)) else "left"


def real_run(plan):
    if os.path.exists(DBLOCK):
        splash = boot_animation_lock()
        if splash == "left":
            return finish("error", "Setting the boot animation was cut off",
                          "The computer went off or it was stopped before it was done, and its lock is still there. Choose the boot animation again "
                          f"(Settings → Lock & Login Screen), or remove the lock with: sudo rm {DBLOCK}, then try again.")
        if splash:
            return finish("error", "The boot animation is being set", "Your computer's boot image is being rebuilt for it. Wait until it's done, then try again.")
        busy = subprocess.run(["pgrep", "-x", "pacman|yay|paru|pamac|octopi"], capture_output=True).returncode == 0
        # (said as what it is: another package manager now, or a lock file left
        # over from one that was cut off, with how to clear it)
        return finish("error", "The package database is in use" if busy else "pacman's lock file is left over",
                      "Another package manager (pacman, yay, paru or pamac) is running. Wait until it's done, then try again." if busy
                      else f"An earlier package update was cut off. Remove its lock file with: sudo rm {DBLOCK}, then try again.")
    if not shutil.which("pkexec"):
        return finish("error", "Can't ask for your password", "pkexec isn't installed (it comes with the polkit package).")
    env = dict(os.environ, LANG="C", LC_ALL="C")
    helper, bootstrap = "", False
    if "aur" in plan["steps"]:
        if plan.get("aur_install"):
            helper, extra, bootstrap = aur_setup()
            # (yay or paru from the repositories, or what building yay needs, first)
            plan["install"] = plan["install"] + [x for x in extra if x not in plan["install"]]
            if extra and "packages" not in plan["steps"]:
                # (in place: the progress the shell reads is this same list)
                plan["steps"][:] = [x for x in plan["steps"] if x != "aur"] + ["packages", "aur"]
        else:
            helper = aur_helper()
            if not helper and shutil.which("pamac"):
                helper = "pamac"
    if not helper and all(x == "aur" for x in plan["steps"]):
        return finish("done", "Updated")  # (nothing for root to do)
    plan_features[:] = plan.get("features") or []
    if cancel_asked:
        return finish("cancelled", "Update cancelled")
    if plan["system"] and "mirrors" not in plan:
        plan["mirrors"] = stale_mirrors()
    # The root part, even for the AUR alone: its pacman commands go through it
    chan, theirs = socket.socketpair()
    try:
        t0 = time.monotonic()
        code = stream_root(["pkexec"] + root_command(plan, bool(helper) or bool(plan_features)), env=env, stdin=theirs)
        theirs.close()
        # (30 Nov: refused at once, with no password asked: no polkit agent
        # yet, the update started just after login. Once more after a pause,
        # when the session's agent is up, rather than "Not allowed")
        if refused_without_asking(code, authed, time.monotonic() - t0) and not cancel_asked:
            time.sleep(AGENT_WAIT)
            chan.close()
            chan, theirs = socket.socketpair()
            code = stream_root(["pkexec"] + root_command(plan, bool(helper) or bool(plan_features)), env=env, stdin=theirs)
            theirs.close()
        if code in (126, 127) and not authed:
            # 126: the dialog was dismissed (or Cancel stopped it); 127: not authorised
            return finish("cancelled", "Update cancelled") if (code == 126 or cancel_asked) else \
                finish("error", "Not allowed", "Your account isn't allowed to install updates (polkit refused).")
        if code == 20:
            return finish("error", "The snapshot didn't work",
                          "Nothing was updated. " + tail(3) + "\nFix the snapshot tool, or try again.")
        if code == 21:
            text = open(LOG, errors="replace").read()
            if plan["ignore"] and re.search(r"could not satisfy dependencies|unable to satisfy|breaks dependency", text):
                if any(re.search(r"hypr|aquamarine", n) for n in plan["ignore"]):
                    return finish("error", "Keeping Hyprland back clashes with other updates",
                                  "Other updates need the newer Hyprland libraries. Choose Update anyway, or update later. " + tail(3))
                return finish("error", "Keeping packages back clashes with other updates",
                              "Other updates need the newer " + ", ".join(plan["ignore"][:4]) +
                              ". Include them in Software Update, or update later. " + tail(3))
            return finish("error", "The system update didn't finish", tail())
        if code == 22:
            return finish("error", "Tessera's packages didn't install", "Your system is updated. " + tail())
        if code == 24:
            return finish("error", "Going back didn't finish",
                          "Nothing was changed. " + tail(3))
        if code == 25:
            return finish("error", "The tested Hyprland couldn't be installed",
                          "The packages this Tessera was tested with couldn't be moved into place (the repositories or "
                          "Arch's archive, archive.archlinux.org). Nothing of Tessera was changed. " + tail(3))
        if code == 23:
            return finish("error", "Unused packages weren't removed",
                          "Everything else is done. Something else may still need them: " + tail(3))
        if code != 0:
            return finish("error", "The update stopped", tail())
        if helper:
            out("@@step aur")
            parse("@@step aur")
            broker = Broker(chan)
            try:
                code = bootstrap_yay(broker.env(env)) if bootstrap else 0
                if code != 0:
                    return finish("error", "Couldn't set up the AUR",
                                  "Building yay (an AUR helper) didn't work. Updates from your distribution are installed. " + tail(3))
                swap = replaced_by(plan.get("aur_install") or []) if code == 0 else []
                if swap:
                    code = stream([SHIM, "pacman", "-Rdd", "--noconfirm", "--"] + swap, aur=True, env=broker.env(env))
                    if code != 0:
                        return finish("error", "Couldn't make room for the new driver",
                                      ", ".join(swap) + " couldn't be replaced. " + tail(3))
                code = stream(aur_command(helper, plan), aur=True, env=broker.env(env))
                if code != 0 and swap:
                    # (back as it was: the old one from the repositories)
                    stream([SHIM, "pacman", "-S", "--noconfirm", "--"] + swap, aur=True, env=broker.env(env))
            finally:
                broker.close()
            if code != 0 and not plan_features:
                return finish("error", "The AUR updates didn't finish",
                              "Updates from your distribution are installed. " + tail())
            if code != 0:
                # (the features go on: the ones the AUR's packages were for fail on their own)
                out("The AUR packages didn't all install: " + tail(2))
        if plan_features:
            out("@@step features")
            parse("@@step features")
            root_ids = [x for x in plan_features if x in ROOT_FEATURES]
            if root_ids:
                root_features(chan, env)
            user_features([x for x in plan_features if x in USER_FEATURES], env)
            for x in plan_features:
                if x not in state["features"]:
                    feature_line(f"@@feature {x} ok")
    finally:
        theirs.close()
        end_root(chan)
    if plan_features:
        failed = [k for k, v in state["features"].items() if not v["ok"]]
        if not failed:
            subprocess.run([sys.executable, "-I", os.path.join(HERE, "features.py"), "record", "--chosen", ",".join(plan_features)],
                           stdin=subprocess.DEVNULL, capture_output=True)
        return finish("done", "Set up" if not failed else f"Set up, {len(failed)} didn't finish")
    finish("done", "Updated")


def background():
    """The desktop comes first: this job and everything it starts (pacman,
    AUR builds compiling for minutes, even as root: the priority carries
    through pkexec) get CPU and disk only when the shell and apps don't need
    them, so animations don't stutter while an update runs."""
    try:
        os.nice(15)
    except OSError:
        pass
    if shutil.which("ionice"):
        subprocess.run(["ionice", "-c", "3", "-p", str(os.getpid())], capture_output=True)



def hold_awake(why):
    """The screen stays on and the computer awake while an update runs:
    a systemd idle and sleep inhibitor (hypridle honours it), let go when
    this process ends. 19 Nov: the screen went off in the middle of one.
    None when systemd-inhibit isn't there."""
    import shutil as _sh
    if not _sh.which("systemd-inhibit") or os.environ.get("TESSERA_NO_INHIBIT") == "1":
        return None
    try:
        p = subprocess.Popen(["systemd-inhibit", "--what=idle:sleep", "--who=Tessera", "--why=" + why, "--mode=block",
                              "sh", "-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 5; done", "sh", str(os.getpid())],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError:
        return None
    import atexit
    atexit.register(lambda: p.poll() is None and p.terminate())
    return p


def run(fake, plan):
    global log
    HEALTH_FAKE["on"] = bool(fake)
    os.makedirs(DIR, exist_ok=True)
    lockf = open(LOCK, "w")
    try:
        fcntl.flock(lockf, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("already running", file=sys.stderr)
        return 1
    awake = hold_awake("Updating system packages")  # noqa: F841 (held while this runs)
    log = open(LOG, "w")
    background()
    for f in (AUTH, os.path.join(DIR, "cancel")):
        try:
            os.unlink(f)
        except FileNotFoundError:
            pass
    state["steps"] = plan["steps"]
    state["kind"] = plan["kind"]
    state["ignore"] = plan["ignore"]
    state["then"] = plan["then"]  # what the shell does after (the Tessera part)
    state["pidStart"] = start_time(os.getpid())
    save()

    def on_term(*_):
        # Cancel: before the password, stop asking for it (pkexec, still ours,
        # exits 126 and the run reports "cancelled"). Once the root part has
        # started, it's ignored: the update finishes and says so. This job
        # never exits from here while pkexec runs.
        global cancel_asked
        if authed:
            return
        cancel_asked = True
        p = asking
        if p is not None and p.poll() is None:
            try:
                os.kill(p.pid, signal.SIGTERM)  # (if pkexec just became root, this is refused: harmless)
            except OSError:
                pass
        elif p is None and state["phase"] in ("starting",):
            finish("cancelled", "Update cancelled")
            sys.exit(0)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)  # only Cancel (SIGUSR1) stops it, and only before the password
    signal.signal(signal.SIGUSR1, on_term)  # (cancel)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)  # the shell going away is no reason to stop
    before = None if fake else query()
    try:
        undo = plan.get("undo")
        if undo is not None and not undo.get("packages"):
            finish("error", "Nothing to go back from", "The last update's earlier versions are already back, or there was no update.")
        elif undo is not None and undo.get("missing"):
            finish("error", "The earlier versions aren't here any more",
                   "pacman's cache no longer has: " + ", ".join(undo["missing"][:8]) + (" and more" if len(undo["missing"]) > 8 else "") +
                   ". Nothing was changed.")
        else:
            fake_run(plan) if fake else real_run(plan)
            if undo is not None and state["state"] == "done" and not fake:
                gone_back(undo["at"], undo["packages"])
            if not fake and authed:
                boot_check_notice()
    except Exception as e:  # anything unexpected still ends in a readable state
        out(f"sysupdate: {e!r}")
        finish("error", "The update stopped", str(e))
    finally:
        if not fake:
            try:
                # (written down even when it stopped partway: what did change)
                record(before, query(), plan["kind"])
            except OSError as e:
                out(f"sysupdate: the update history wasn't written ({e})")
        log.close()
    return 0


def cancel():
    try:
        with open(STATUS) as f:
            st = json.load(f)
    except (OSError, ValueError):
        return 1
    if st.get("state") != "running" or st.get("phase") not in ("starting", "auth"):
        print("can't cancel now", file=sys.stderr)
        return 1
    # Only a job that's really running: it holds the lock, and the pid in the
    # status is still that job (not a reused pid)
    try:
        with open(LOCK, "a") as lf:
            try:
                fcntl.flock(lf, fcntl.LOCK_EX | fcntl.LOCK_NB)
                fcntl.flock(lf, fcntl.LOCK_UN)
                print("no update is running", file=sys.stderr)
                return 1
            except BlockingIOError:
                pass  # held: a job is running
    except OSError:
        return 1
    pid = int(st.get("pid", 0) or 0)
    if pid <= 1 or not st.get("pidStart") or start_time(pid) != st.get("pidStart"):
        print("the update job isn't running any more", file=sys.stderr)
        return 1
    # The job stops the password prompt itself (and ignores this once root runs)
    try:
        os.kill(pid, signal.SIGUSR1)
    except OSError:
        return 1
    return 0


AUTOSNAP = {"snapper": "snap-pac", "timeshift": "timeshift-autosnap"}


AGENT_WAIT = 20  # (seconds: the session's polkit agent starting after login)


def refused_without_asking(code, authed, took):
    """pkexec said "not authorised" (127) within a moment and before any
    password: no polkit agent to ask with yet, not a real refusal"""
    return code == 127 and not authed and took < 3.0


def installed(package):
    try:
        return subprocess.run(["pacman", "-Q", "--", package], capture_output=True, timeout=10).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def other_power_manager():
    for name in ("tlp", "auto-cpufreq", "tuned-ppd", "tuned"):
        if installed(name):
            return name
        try:
            if subprocess.run(["systemctl", "is-active", "--quiet", name], timeout=10).returncode == 0:
                return name
        except (OSError, subprocess.TimeoutExpired):
            pass
    return ""


def plan_of(a, fake=False):
    """The steps from the arguments, package names checked."""
    def names(flag):
        v = a[a.index(flag) + 1] if flag in a and a.index(flag) + 1 < len(a) else ""
        out = [n for n in v.split(",") if n]
        bad = [n for n in out if not NAME.match(n)]
        if bad:
            raise SystemExit("not a package name: " + ", ".join(bad))
        return out
    snap = a[a.index("--snapshot") + 1] if "--snapshot" in a else ""
    if "--undo" in a:
        return undo_plan_of(snap, fake)
    p = {"snapshot": snap if snap in ("snapper", "timeshift") else "", "system": "--system" in a,
         "ignore": names("--ignore"), "install": names("--install"), "remove": names("--remove"),
         "aur_install": names("--aur-install")}
    # Tessera's features (features.py's ids), with their options for the root helper
    feats = a[a.index("--features") + 1] if "--features" in a and a.index("--features") + 1 < len(a) else ""
    p["features"] = [x for x in feats.split(",") if re.fullmatch(r"[a-z]+", x)]
    p["feature_args"] = []
    for flag in ("--face-camera", "--login-look", "--shell"):
        if p["features"] and flag in a and a.index(flag) + 1 < len(a):
            p["feature_args"] += [flag, a[a.index(flag) + 1]]
    if p["features"] and "--fprintd-wait" in a:
        p["feature_args"].append("--fprintd-wait")
    # A snapshot tool's pacman hook already takes one around each pacman run
    # (snap-pac for snapper, timeshift-autosnap): a second would only take space
    if p["snapshot"] and not fake and installed(AUTOSNAP[p["snapshot"]]):
        p["snapshot"] = ""
    # Not power-profiles-daemon next to another power manager (they'd fight;
    # TLP's package conflicts with it): tools/tessera-packages.sh leaves it out too
    if "power-profiles-daemon" in p["install"] and not fake and other_power_manager():
        p["install"].remove("power-profiles-daemon")
    then = a[a.index("--then") + 1] if "--then" in a and a.index("--then") + 1 < len(a) else "null"
    try:
        p["then"] = json.loads(then)
    except ValueError:
        p["then"] = None
    # The root helper's own files, when they changed (never in the sandbox):
    # the incoming version's when a Tessera update follows
    incoming = a[a.index("--incoming") + 1] if "--incoming" in a and a.index("--incoming") + 1 < len(a) else ""
    os.makedirs(DIR, exist_ok=True)
    p["setup_dir"] = (stage_incoming(incoming) if incoming and not fake else None) or SHELL
    # (and the login screen's tessera-ui, when yours is another program now)
    p["setup"] = not fake and (not helper_current(p["setup_dir"]) or login_ui_stale())
    # (a tessera-ui this computer built, not in root's record yet: the root
    # step records it first, so the login screen follows a local build)
    p["trust_built"] = login_ui_build() if p["setup"] else ""
    # A Tessera version's package lock (an absolute path; the root helper reads and checks it)
    lock = a[a.index("--lock") + 1] if "--lock" in a and a.index("--lock") + 1 < len(a) else ""
    p["lock"] = lock if lock.startswith("/") and os.path.isfile(lock) else ""
    p["kind"] = "update" if p["system"] or "--aur" in a else "lock" if p["lock"] else "features" if p["features"] else "install"
    p["steps"] = ([("snapshot")] if p["snapshot"] else []) + (["setup"] if p["setup"] else []) + (["hold"] if p["lock"] else []) + \
        (["system"] if p["system"] else []) + (["lock"] if p["lock"] else []) + \
        (["packages"] if p["install"] else []) + (["remove"] if p["remove"] else []) + (["aur"] if "--aur" in a or p["aur_install"] else []) + \
        (["features"] if p["features"] else [])
    return p


# Which features have a root part and which a part done as you (features.py's ROOT_PARTS, USER_PARTS)
ROOT_FEATURES = {"fingerprint", "face", "bluetooth", "power", "quickshare", "login", "bootsplash", "monitors", "printers"}
USER_FEATURES = {"face", "battery", "look", "captions", "autorotate"}


def undo_plan_of(snap, fake):
    """run --undo: going back to before the last update, as a run."""
    u = dict(FAKE_UNDO) if fake else undo_plan()
    p = {"snapshot": snap if snap in ("snapper", "timeshift") else "", "system": False, "ignore": [], "install": [],
         "remove": [], "aur_install": [], "then": None, "kind": "undo", "undo": u, "downgrade": u.get("files", [])}
    if p["snapshot"] and not fake and installed(AUTOSNAP[p["snapshot"]]):
        p["snapshot"] = ""
    p["setup"] = not fake and not helper_current()
    p["steps"] = (["snapshot"] if p["snapshot"] else []) + (["setup"] if p["setup"] else []) + ["undo"]
    return p


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["undo-check"]:
        fake = os.environ.get("TESSERA_FAKE_SYSUPDATE") == "1" or os.environ.get("TESSERA_SANDBOX") == "1"
        h = history()
        print(json.dumps(dict(FAKE_UNDO if fake else undo_plan(h), skip=h["skip"])))
        sys.exit(0)
    if a[:2] == ["undo", "--terminal"]:
        sys.exit(undo_terminal())
    if not a or a[0] not in ("run", "cancel", "helper-status"):
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    if a[0] == "cancel":
        sys.exit(cancel())
    if a[0] == "helper-status":
        # (--incoming REF: against the version an update would install)
        ref = a[a.index("--incoming") + 1] if "--incoming" in a and a.index("--incoming") + 1 < len(a) else ""
        os.makedirs(DIR, exist_ok=True)
        current = helper_current(stage_incoming(ref) if ref else None)
        # ("login": the login screen's tessera-ui is behind yours, so the
        # update's root step goes ahead even when nothing else needs it;
        # the exit code is about the helper's own files only)
        print(json.dumps({"current": current, "login": login_ui_stale()}))
        sys.exit(0 if current else 1)
    fake = "--fake" in a or os.environ.get("TESSERA_FAKE_SYSUPDATE") == "1" or os.environ.get("TESSERA_SANDBOX") == "1"
    sys.exit(run(fake, plan_of(a, fake)))
