#!/usr/bin/env python3
"""Tessera's interactive installer: full screen, arrow keys (./install.sh
offers it, or ./install.sh --tui).

It asks everything first (look, light or dark, login screen, icon themes,
extras, what this computer's hardware is missing, Tessera's features: one
list, everything ticked, set up in one go; on the review, "a" opens
Advanced: how Tessera's Rust programs are installed), shows the whole plan
(install.sh --plan with those choices), and only then runs install.sh with
them as flags (--cli --yes …), showing its steps live and a summary at the
end. install.sh does all the installing: nothing here changes the system.

  tui.py [install.sh's options]   (--dev, --no-deps, --no-snapshot,
                                   --dry-run: show the plan and stop)

For tests, without a terminal and changing nothing:
  tui.py --script "down space enter …" --no-run [--facts FILE] [--width N]
    keys from the list (up down left right space enter esc q a pgup pgdn),
    each screen printed as text, then the install.sh command it would run.

Needs python-rich; without it, install.sh's own prompts take over.
"""
import importlib.util
import io
import json
import os
import re
import select
import shlex
import shutil
import signal
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.realpath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
INSTALL = os.path.join(ROOT, "install.sh")

try:
    from rich.console import Console, Group
    from rich.live import Live
    from rich.padding import Padding
    from rich.panel import Panel
    from rich.progress_bar import ProgressBar
    from rich.table import Table
    from rich.text import Text
except ImportError:  # (install.sh offers to install it; this is the way out if it's gone since)
    Console = None


def load_hardware():
    spec = importlib.util.spec_from_file_location("tessera_hardware", os.path.join(HERE, "hardware.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


hardware = load_hardware()


def load_native():
    spec = importlib.util.spec_from_file_location("tessera_native", os.path.join(ROOT, "tools", "native-install.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


native = load_native()


def load_features():
    spec = importlib.util.spec_from_file_location("tessera_features", os.path.join(ROOT, "shell", "assets", "scripts", "features.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


features = load_features()

# The Quiet Interface in a terminal: neutral, one accent for selection and
# focus, red only for what failed
ACCENT = "#6366F1"
OK, WARN, BAD = "green", "yellow", "red"

ICON_THEMES = [("colloid", "Colloid", "AUR"), ("tela-circle", "Tela circle", "AUR"),
               ("numix-circle", "Numix Circle", "AUR"), ("flat-remix", "Flat Remix", "AUR"),
               ("papirus", "Papirus", "repositories")]
ICON_PACKAGES = {"colloid": "colloid-icon-theme-git", "tela-circle": "tela-circle-icon-theme-git",
                 "numix-circle": "numix-circle-icon-theme-git", "flat-remix": "flat-remix", "papirus": "papirus-icon-theme"}
# What install.sh's own flags mean here: passed on as they are
PASS = ("--dev", "--link", "--no-deps", "--no-snapshot", "--no-extras", "--no-greeter", "--greeter", "--dry-run")


# ── Choices ─────────────────────────────────────────────────────────────

class _Tagged:
    """A list of the body's lines, each tagged with the option being drawn
    (out.append in the loops; the option is the loop's current one)"""

    def __init__(self, rows):
        self.rows, self.at = rows, -1

    def append(self, r):
        self.rows.append((self.at, r))


def window(rows, cursor, room):
    """ROWS' renderables, at most ROOM, around the CURSOR's option"""
    if len(rows) <= room:
        return [r for _, r in rows]
    mine = [i for i, (o, _) in enumerate(rows) if o == cursor] or [0]
    first, last = mine[0], mine[-1]
    room -= 2  # (the "more" lines)
    start = max(0, min(first - room // 3, len(rows) - room))
    if last >= start + room:
        start = last - room + 1
    out = [Text("  … {} more above (↑)".format(start), style="dim")] if start else [Text("")]
    out += [r for _, r in rows[start:start + room]]
    below = len(rows) - start - room
    out.append(Text("  … {} more below (↓)".format(below), style="dim") if below > 0 else Text(""))
    return out

class Radio:
    def __init__(self, options, value, disabled=None):
        self.options = options  # [(value, label, detail)]
        self.disabled = disabled or {}  # value -> why it can't be chosen (greyed, skipped)
        self.cursor = next((i for i, o in enumerate(options) if o[0] == value and o[0] not in self.disabled), 0)
        self.value = options[self.cursor][0]

    def key(self, k):
        if k in ("up", "down"):
            for _ in range(len(self.options)):
                self.cursor = (self.cursor + (1 if k == "down" else -1)) % len(self.options)
                if self.options[self.cursor][0] not in self.disabled:
                    break
        if k in ("up", "down", "space", "enter") and self.options[self.cursor][0] not in self.disabled:
            self.value = self.options[self.cursor][0]

    def choose(self, value):
        """VALUE chosen (a command-line option), when it's one that can be"""
        for i, o in enumerate(self.options):
            if o[0] == value and value not in self.disabled:
                self.cursor, self.value = i, value


class Checks:
    def __init__(self, items):
        self.items = items  # [{id, label, detail, ticked, locked, group}]
        self.cursor = next((i for i, it in enumerate(items) if not it.get("locked")), 0)

    def key(self, k):
        if not self.items:
            return
        if k in ("up", "down"):
            step = 1 if k == "down" else -1
            for _ in range(len(self.items)):
                self.cursor = (self.cursor + step) % len(self.items)
                if not self.items[self.cursor].get("locked"):
                    break
        elif k == "space" and not self.items[self.cursor].get("locked"):
            self.items[self.cursor]["ticked"] = not self.items[self.cursor]["ticked"]

    def chosen(self):
        return [i["id"] for i in self.items if i["ticked"] and not i.get("locked")]

    def choose(self, ids):
        """Exactly IDS ticked (a command-line option; "none": nothing)"""
        for i in self.items:
            if not i.get("locked"):
                i["ticked"] = i["id"] in ids


def fmt_s(s):
    s = int(max(0, s))
    return "{}:{:02d}".format(s // 60, s % 60)


def apps_missing():
    groups = [("foot", "kitty", "alacritty", "wezterm", "konsole", "gnome-terminal", "ghostty"),
              ("thunar", "nautilus", "dolphin", "nemo", "pcmanfm"),
              ("firefox", "chromium", "google-chrome-stable", "brave", "zen-browser", "librewolf")]
    return any(not any(shutil.which(c) for c in g) for g in groups)


class Installer:
    def __init__(self, facts, passthrough, system=None, feature_facts=None):
        self.facts = facts
        self.passthrough = [a for a in passthrough if a in PASS]
        self.dry = "--dry-run" in passthrough
        have = set(facts.get("installed", ()))
        sysinfo = system or {}
        dm = facts.get("display_manager", "").split("@")[0]  # (ly@tty2: ly)
        self.look = Radio([("glass", "Glass", "Translucent glass, like macOS. App icons start Clear."),
                           ("material", "Material", "Android's Material You. App icons start Themed.")], "glass")
        self.mode = Radio([("auto", "Automatic", "Light by day, dark at night"),
                           ("light", "Light", ""), ("dark", "Dark", "")], "auto")
        keep = ("keep", "Keep " + dm, "Your login screen stays; pick Hyprland there") if dm else \
            ("keep", "No login screen", "Hyprland starts when you log in on the first console (tty1)")
        self.login = Radio([("look", "Tessera, following the look", "Glass or Material, like the lock screen"),
                            ("text", "Tessera, text", "A clock and a password field on your wallpaper"),
                            ("plain", "Tessera, plain", "The smallest: a name and a password")]
                           + [keep], "look")
        if dm:
            # (another login screen is turned off, not removed: it comes back
            # by itself if Tessera's doesn't start, and tessera uninstall
            # turns it back on)
            self.login.options[:3] = [(v, l, d + "; " + dm + " is turned off, and comes back if Tessera's doesn't start")
                                      for v, l, d in self.login.options[:3]]
        self.icons = Checks([{"id": i, "label": label, "ticked": False,
                              "detail": "installed" if ICON_PACKAGES[i] in have else "from the " + src,
                              "locked": ICON_PACKAGES[i] in have} for i, label, src in ICON_THEMES])
        extras = []
        if sysinfo.get("apps_missing", apps_missing()):
            extras.append({"id": "apps", "label": "Basic apps", "detail": "kitty, Files, Firefox, mpv, an image viewer", "ticked": True})
        if "bibata-cursor-theme-bin" not in have:
            extras.append({"id": "pointer", "label": "Bibata pointer", "detail": "the pointer in both looks (from the AUR)", "ticked": True})
        self.extras = Checks(extras)
        system_items = []
        if facts.get("pulseaudio"):
            system_items.append({"id": "pulse", "label": "Replace PulseAudio with PipeWire", "ticked": True,
                                 "detail": "Tessera's sound needs PipeWire, which can't be installed next to it. Unticked, the install stops before packages"})
        if facts.get("network"):
            system_items.append({"id": "network", "label": "Switch the network from {} to NetworkManager".format(facts["network"]),
                                 "ticked": True, "detail": "Tessera's Wi-Fi menus use it; takes effect after a reboot. Unticked, " + facts["network"] + " stays"})
        self.system = Checks(system_items)
        # Advanced (only when opened from the review): Tessera's Rust programs,
        # ready-made unless you build them here; what can't work here is greyed
        can = sysinfo.get("can_build") or native.can_build(packages_coming="--no-deps" not in passthrough)
        asked = next((a.split("=", 1)[1] for a in passthrough if a.startswith("--ui-source=")), "auto")
        self.uisource = Radio([("auto", "Ready-made (recommended)", "Signed, for this exact version and this processor. Built here only when there isn't one."),
                               ("buildTuned", "Build here, tuned", "For this processor only (-C target-cpu=native). Several minutes, and again with each update."),
                               ("build", "Build here, generic", "Runs on any x86-64. Several minutes, and again with each update.")],
                              asked, {m: c["why"] for m, c in can.items() if not c.get("ok")})
        # The AUR helper, when there's none (Tessera's extras come from the
        # AUR; tessera update keeps them current with yay or paru)
        ff = facts.get("features") if isinstance(facts.get("features"), dict) else {}
        self.has_aur_helper = bool(ff["aur_helper"]) if "aur_helper" in ff else bool(shutil.which("yay") or shutil.which("paru"))
        self.aur = Radio([("yay", "yay (recommended)", "The most used AUR helper."),
                          ("paru", "paru", "Another one, with the same commands."),
                          ("none", "None", "The extras that come from the AUR are left out (Settings sets them up later).")], "yay")
        items = hardware.plan(facts)
        self.hw_groups = hardware.GROUPS
        self.hardware = Checks([{"id": i["id"], "label": i["title"], "detail": i["why"], "ticked": i["ticked"] or i["locked"],
                                 "locked": i["locked"], "group": i["group"], "ask": i["ask"],
                                 "packages": i["packages"] + i["aur"]} for i in items])
        # Tessera's features (features.py): everything this computer can use,
        # ticked; the ones set up already shown as such. The login screen is
        # its own page (its style), so it isn't here
        feats = features.plan(feature_facts if feature_facts is not None else features.collect())
        self.features = Checks([{"id": i["id"], "label": i["title"], "detail": i["detail"], "ticked": True,
                                 "locked": i["setUp"], "done": i["setUp"], "group": i["group"],
                                 "packages": i["packages"] + i["aur"]} for i in feats if i["id"] != "login"])
        no_extras = "--no-extras" in passthrough
        self.pages = [p for p in [
            ("welcome", "Welcome"), ("look", "Look"), ("mode", "Light or dark"), ("login", "Login screen"),
            None if no_extras else ("icons", "Icon themes"), None if no_extras or not extras else ("extras", "Extras"),
            ("system", "Your system") if system_items else None, ("hardware", "This computer"),
            ("features", "Features") if self.features.items else None,
            None if self.has_aur_helper else ("aur", "AUR helper"),
            ("review", "Review"), ("install", "Install")] if p]
        self.page = 0
        self.plan_text = ""
        self.scroll = 0
        # Installing
        self.steps = []  # [{title, state: run|ok|failed|skipped, lines}]
        self.checks = []  # verify's lines: (mark, text)
        self.warnings = []
        self.result = ""
        self.code = None
        self.started = 0.0
        self.width = 100
        self.build = None   # the last BUILD line of the step (a build's progress)
        self.pacman = None  # pacman's last "(n/N) installing x" of the step
        self.given(passthrough)

    def given(self, argv):
        """install.sh's options given with --tui: the wizard starts from them
        (and its command passes them on), never from its own defaults"""
        opt = {}
        for a in argv:
            if a.startswith("--") and "=" in a:
                k, v = a[2:].split("=", 1)
                opt[k] = v
            elif a == "--replace-pulseaudio":
                opt["replace-pulseaudio"] = ""
        ids = lambda v: [x for x in v.split(",") if x and x != "none"]
        for k, radio in (("look", self.look), ("mode", self.mode), ("login", self.login), ("aur-helper", self.aur)):
            if k in opt:
                radio.choose(opt[k])
        for k, checks in (("icons", self.icons), ("extras", self.extras), ("hardware", self.hardware), ("features", self.features)):
            if k in opt:
                checks.choose(ids(opt[k]))
        for it in self.system.items:
            if it["id"] == "pulse" and "replace-pulseaudio" in opt:
                it["ticked"] = True
            if it["id"] == "network" and opt.get("network") in ("keep", "networkmanager"):
                it["ticked"] = opt["network"] == "networkmanager"

    # The install.sh options for these choices
    def args(self):
        a = ["--cli", "--yes", "--look=" + self.look.value, "--mode=" + self.mode.value, "--login=" + self.login.value]
        if "--no-extras" not in self.passthrough:
            a += ["--icons=" + (",".join(self.icons.chosen()) or "none"),
                  "--extras=" + (",".join(self.extras.chosen()) or "none")]
        a.append("--hardware=" + (",".join(self.hardware.chosen()) or "none"))
        a.append("--features=" + (",".join(self.features.chosen()) or "none"))
        sysc = {i["id"]: i["ticked"] for i in self.system.items}
        if sysc.get("pulse"):
            a.append("--replace-pulseaudio")
        if "network" in sysc:
            a.append("--network=" + ("networkmanager" if sysc["network"] else "keep"))
        if not self.has_aur_helper:
            a.append("--aur-helper=" + self.aur.value)
        if self.uisource.value != "auto":
            a.append("--ui-source=" + self.uisource.value)
        return a + [p for p in self.passthrough if p != "--dry-run"]

    def command(self):
        return [INSTALL] + self.args()

    @property
    def name(self):
        return self.pages[self.page][0]

    # ── Keys ──
    def key(self, k):
        """One key; returns "quit", "install" or None."""
        name = self.name
        if k == "q" and name not in ("install",):
            return "quit"
        if k in ("left", "esc", "backspace"):
            if self.page > 0 and name != "install":
                self.page -= 1
                self.scroll = 0
            return None
        if name == "review":
            if k == "a":
                if not any(p[0] == "advanced" for p in self.pages):
                    self.pages.insert(self.page, ("advanced", "Advanced"))
                else:
                    self.page -= 1
                return None
            if k in ("up", "down", "pgup", "pgdn"):
                d = {"up": -1, "down": 1, "pgup": -10, "pgdn": 10}[k]
                self.scroll = max(0, min(self.scroll + d, max(0, len(self.plan_text.splitlines()) - 5)))
            elif k == "enter":
                return "install"
            return None
        widget = self.widget()
        if widget is not None:
            widget.key(k)
        if k in ("enter", "right") and self.page < len(self.pages) - 1:
            self.page += 1
            self.scroll = 0
            if self.name == "review":
                return "review"
        return None

    def widget(self):
        return {"look": self.look, "mode": self.mode, "login": self.login, "icons": self.icons, "extras": self.extras,
                "system": self.system, "hardware": self.hardware, "features": self.features, "aur": self.aur, "advanced": self.uisource}.get(self.name)

    # ── Installing: install.sh's output, line by line ──
    # Its lines: "[n/14] Step" starts a step, "✓ ", "! ", "✗ … didn't
    # finish" say how it went; anything else is the step's log. Two more
    # kinds drive the progress bar: "BUILD {json}" (tools/build-progress.py
    # with TESSERA_PROGRESS=lines: a build's phase, count, crate and times)
    # and pacman's own "( 3/90) installing foo".
    STEP = re.compile(r"^\[(\d+)/(\d+)\] (.+)$")
    PACMAN = re.compile(r"^\(\s*(\d+)/(\d+)\) (installing|upgrading|reinstalling|removing|downgrading|checking keys|checking package integrity"
                        r"|loading package files|checking for file conflicts|checking available disk space|downloading)\s*(\S*)")

    def feed(self, line):
        line = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", line).rstrip()
        s = line.strip()
        if s.startswith("BUILD {"):
            try:
                self.build = json.loads(s[6:])
                self.build["seen"] = time.monotonic()
            except ValueError:
                pass
            return
        m = self.STEP.match(s) or re.match(r"^\[✓\] (.+)$", s)
        if m:
            if self.steps and self.steps[-1]["state"] == "run":
                self.steps[-1]["state"] = "ok"
            self.steps.append({"title": m.groups()[-1], "state": "run", "lines": []})
            self.build = self.pacman = None
            return
        p = self.PACMAN.match(s)
        if p:
            self.pacman = {"n": int(p[1]), "of": int(p[2]), "what": p[3], "name": p[4]}
        if self.steps:
            self.steps[-1]["lines"].append(line)
        if re.match(r"^✗ .+ didn't finish", s) and self.steps:
            self.steps[-1]["state"] = "failed"
        elif s.startswith("! Skipped") and self.steps:
            self.steps[-1]["state"] = "skipped"
        elif self.steps and self.steps[-1]["title"] == "Checking the result" and s[:2] in ("✓ ", "! ", "✗ "):
            self.checks.append((s[0], s[2:]))
        elif s.startswith("! "):
            self.warnings.append(s[2:])
        elif s.startswith("Tessera is ready") or s.startswith("Tessera is installed"):
            self.result = s

    def finish(self, code):
        self.code = code
        if self.steps and self.steps[-1]["state"] == "run":
            self.steps[-1]["state"] = "ok" if code == 0 else "failed"

    # ── Drawing ──
    def render(self, width=100, height=40, spin=0):
        self.width = width
        side = width >= 76
        body = self.body(height, spin)
        head = Text.assemble(("Tessera setup", "bold"), ("   " + self.pages[self.page][1], "dim") if not side else "")
        if side:
            nav = Table.grid(padding=(0, 1))
            for i, (_, title) in enumerate(self.pages):
                if i == self.page:
                    nav.add_row(Text("›", style=ACCENT + " bold"), Text(title, style="bold"))
                elif i < self.page:
                    nav.add_row(Text("✓", style="dim"), Text(title, style="dim"))
                else:
                    nav.add_row(Text(" "), Text(title, style="dim"))
            grid = Table.grid(padding=(0, 3))
            grid.add_column(width=20)
            grid.add_column(ratio=1)
            grid.add_row(nav, body)
            body = grid
        return Group(head, Text(""), body, Text(""), Text(self.hints(), style="dim"))

    def hints(self):
        n = self.name
        if n == "install":
            return "Installing… Ctrl+C stops it (finished steps are quick the next time)" if self.code is None else "enter finish"
        if n == "review":
            return "↑↓ scroll   enter " + ("finish (dry run: nothing changes)" if self.dry else "install") + "   a advanced   ← back   q quit"
        if isinstance(self.widget(), Checks):
            return "↑↓ move   space tick   enter continue   ← back   q quit"
        if isinstance(self.widget(), Radio):
            return "↑↓ choose   enter continue   ← back   q quit"
        return "enter begin   q quit"

    def body(self, height, spin):
        n = self.name
        if n == "welcome":
            return self.welcome()
        if n == "review":
            return self.review(height)
        if n == "install":
            return self.installing(height, spin)
        titles = {"look": ("Choose a look", "Settings → Appearance changes it any time."),
                  "mode": ("Light or dark", ""),
                  "login": ("The login screen", "Only what you pick changes; the current one is never removed."),
                  "icons": ("Icon themes (optional)", "Without one, Tessera styles the apps' own icons. Tick any you'd like as well."),
                  "extras": ("Extras (optional)", ""),
                  "system": ("Your system", "These replace or turn off something of yours, so they're up to you."),
                  "hardware": ("This computer", "Only what's missing for the hardware found here. Asked ones start unticked."),
                  "features": ("Features", "Everything this computer can use, ticked. One password sets them all up; "
                               "Settings sets up any you leave out."),
                  "aur": ("AUR helper", "Some of Tessera's extras come from the AUR (Arch's community packages)."),
                  "advanced": ("Advanced: Tessera's Rust programs", "tessera-ui and tessera-events. Most people keep the first.")}
        title, sub = titles[n]
        head = [Text(title, style="bold")]
        if sub:
            head.append(Text(sub, style="dim"))
        head.append(Text(""))
        # (each line with the option it belongs to: the list is windowed
        # around the cursor when it's taller than the terminal, so the hints
        # stay and nothing is ticked unseen; audit #186)
        rows = []
        out = _Tagged(rows)
        w = self.widget()
        if isinstance(w, Radio):
            for i, (value, label, detail) in enumerate(w.options):
                out.at = i
                on = i == w.cursor
                off = w.disabled.get(value)
                out.append(Text.assemble(("› " if on else "  ", ACCENT + " bold"), ("● " if value == w.value else "○ ", ACCENT if value == w.value else "dim"),
                                         (label, "dim" if off else "bold" if on else "")))
                if detail:
                    out.append(Padding(Text(detail, style="dim"), (0, 0, 0, 6)))
                if off:
                    out.append(Padding(Text("Can't here: " + off, style="dim"), (0, 0, 0, 6)))
        else:
            group = None
            if not w.items:
                out.append(Text("Nothing to add here: it's all set.", style="dim"))
            for i, it in enumerate(w.items):
                out.at = i
                if it.get("group") and it["group"] != group:
                    group = it["group"]
                    out.append(Text(("" if i == 0 else "\n") + group, style="bold dim"))
                on = i == w.cursor
                box = "[•]" if it.get("locked") else "[✓]" if it["ticked"] else "[ ]"
                out.append(Text.assemble(("› " if on else "  ", ACCENT + " bold"),
                                         (box + " ", "dim" if it.get("locked") else ACCENT if it["ticked"] else ""),
                                         (it["label"], "bold" if on else "dim" if it.get("locked") else ""),
                                         ("   set up" if it.get("done") else "   always" if it.get("locked") and it.get("group") else "", "dim")))
                # (what's always done says why only when you're on it)
                if it.get("detail") and (on or not it.get("locked") or not it.get("group")):
                    out.append(Padding(Text(it["detail"], style="dim"), (0, 0, 0, 8)))
                if on and it.get("packages"):
                    out.append(Padding(Text("Packages: " + " ".join(it["packages"]), style="dim"), (0, 0, 0, 8)))
        room = max(5, height - 8 - len(head))
        return Group(*head, *window(rows, w.cursor, room))

    def welcome(self):
        f = self.facts
        gpus = [d["name"] for d in f.get("pci", []) if d["cls"] in ("0300", "0302", "0380")]
        rows = Table.grid(padding=(0, 2))
        rows.add_row(Text("Computer", style="dim"), Text(("Laptop" if f.get("laptop") else "Desktop")
                                                         + ({"intel": ", Intel processor", "amd": ", AMD processor"}.get(f.get("cpu"), ""))))
        if gpus:
            rows.add_row(Text("Graphics", style="dim"), Text("; ".join(gpus)))
        for s in f.get("screens", []):
            rows.add_row(Text("Screen", style="dim"), Text("{} {}×{}".format(s["name"], s["width"], s["height"])
                                                            + (", {:.1f}\"".format(s["inches"]) if s["inches"] else "")))
        if f.get("fingerprint"):
            rows.add_row(Text("Fingerprint", style="dim"), Text(f["fingerprint"]["name"]))
        if f.get("ir_camera"):
            rows.add_row(Text("Face", style="dim"), Text(f["ir_camera"]["name"]))
        if f.get("hyprland"):
            rows.add_row(Text("Hyprland", style="dim"), Text(f["hyprland"]))
        return Group(Text("Set up Tessera", style="bold"),
                     Text("A few choices, then the whole plan. Nothing changes until you choose Install.", style="dim"),
                     Text(""), rows, Text(""),
                     Text("Your Hyprland config and anything else replaced is backed up first; "
                          "a snapper or Timeshift snapshot is taken when one is set up.", style="dim"))

    def review(self, height):
        lines = self.plan_text.splitlines() or ["(the plan)"]
        room = max(5, height - 10)
        shown = lines[self.scroll:self.scroll + room]
        out = [Text("Review the plan", style="bold"),
               Text("Everything that will be installed and changed. Nothing has changed yet.", style="dim"), Text("")]
        out += [Text(line) for line in shown]
        if self.scroll + room < len(lines):
            out.append(Text("  … {} more (↓)".format(len(lines) - self.scroll - room), style="dim"))
        out += [Text(""), Text.assemble(("  " + ("Finish" if self.dry else "Install Tessera") + "  ", "bold white on " + ACCENT),
                                        ("   enter", "dim"))]
        return Group(*out)

    def installing(self, height, spin):
        frames = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
        marks = {"ok": ("✓", OK), "failed": ("✗", BAD), "skipped": ("–", "dim"), "run": (frames[spin % len(frames)], ACCENT)}
        t = Table.grid(padding=(0, 1))
        for st in self.steps:
            m, style = marks[st["state"]]
            extra = {"failed": "  didn't finish", "skipped": "  skipped"}.get(st["state"], "")
            t.add_row(Text(m, style=style), Text(st["title"] + extra, style="bold" if st["state"] == "run" else ""))
        out = [Text("Installing" if self.code is None else self.result or ("Finished" if self.code == 0 else "Stopped"), style="bold"),
               Text("Elapsed {}:{:02d}".format(*divmod(int(time.monotonic() - self.started), 60)) if self.started else "", style="dim"),
               Text(""), t]
        if self.steps and self.code is None:
            bar = self.step_progress(self.width - (25 if self.width >= 76 else 0), spin)
            if bar:
                out += [Text("")] + bar
            room = max(3, height - len(self.steps) - 14 - (len(bar) + 1 if bar else 0))
            tail = [x for x in self.steps[-1]["lines"] if x.strip()][-room:]
            if tail:
                out += [Text(""), Panel(Group(*[Text(x[:300], style="dim", no_wrap=True, overflow="ellipsis") for x in tail]),
                                        title="Log", title_align="left", border_style="dim", padding=(0, 1))]
        return Group(*out)

    def step_progress(self, width=100, spin=0):
        """The running step's bar, what it's on and the time: a build's
        (BUILD lines) or pacman's (n/N); [] when it has neither"""
        bw = max(20, min(60, width - 50))
        b = self.build
        if b and b.get("phase") not in ("done", "failed"):
            since = time.monotonic() - b.get("seen", time.monotonic())
            frac = b.get("fraction")
            bar = ProgressBar(total=None if frac is None else 100, completed=0 if frac is None else round(100 * frac), width=bw,
                              pulse=frac is None, animation_time=spin * 0.1, style="grey30", complete_style=ACCENT,
                              finished_style=ACCENT, pulse_style=ACCENT)
            when = [fmt_s(b.get("elapsed_s", 0) + since)]
            if b.get("eta_s") is not None:
                left = max(0, b["eta_s"] - since)
                when.append("less than a minute left" if left < 60 else "about {} min left".format(round(left / 60)))
            title = "Building " + b.get("title", b.get("label", ""))
            row = Table.grid(padding=(0, 2))
            row.add_row(bar, Text("{}%".format(round(100 * frac)) if frac is not None else "", style="dim"))
            return [Text(title, style="bold"), row, Text(b.get("step", "") + " · " + " · ".join(when), style="dim")]
        p = self.pacman
        if p and p["of"] > 0:
            frac = min(1.0, p["n"] / p["of"])
            bar = ProgressBar(total=100, completed=round(100 * frac), width=bw, style="grey30", complete_style=ACCENT, finished_style=ACCENT)
            row = Table.grid(padding=(0, 2))
            row.add_row(bar, Text("{} of {}".format(p["n"], p["of"]), style="dim"))
            what = {"installing": "Installing", "upgrading": "Updating", "reinstalling": "Reinstalling", "removing": "Removing",
                    "downgrading": "Going back to", "downloading": "Downloading"}.get(p["what"], p["what"].capitalize())
            return [Text("Packages", style="bold"), row, Text((what + " " + p["name"]).strip(), style="dim")]
        return []

    def summary(self, log):
        """What happened, for the scrollback after the full screen closes."""
        out = [Text(self.result or ("Tessera is installed." if self.code == 0 else "The install stopped."), style="bold"), Text("")]
        t = Table.grid(padding=(0, 1))
        for st in self.steps:
            m, style = {"ok": ("✓", OK), "failed": ("✗", BAD), "skipped": ("–", "dim"), "run": ("…", "dim")}[st["state"]]
            t.add_row(Text(m, style=style), Text(st["title"] + {"failed": ": didn't finish", "skipped": ": skipped"}.get(st["state"], "")))
        out.append(t)
        bad = [c for c in self.checks if c[0] != "✓"]
        if bad:
            out += [Text(""), Text("To look at", style="bold")]
            out += [Text.assemble(("  " + m + " ", BAD if m == "✗" else WARN), (text,)) for m, text in bad]
        if self.warnings:
            out += [Text(""), Text("Notes", style="bold")]
            out += [Text("  ! " + w, style="dim") for w in self.warnings[-8:]]
        # (installed: with problems the check names is still installed)
        if self.code == 0 or self.result.startswith("Tessera is installed"):
            out += [Text(""), Text("Restart to begin. Super+/ lists the shortcuts; Super+, opens Settings.", style="dim"),
                    Text("The tessera command: tessera doctor, tessera update, tessera rebuild, tessera repair, tessera uninstall.", style="dim")]
        else:
            # (not "Restart to begin": that lands in a half-installed desktop)
            out += [Text(""), Text("Fix the problem above, then run ./install.sh again: the finished steps are quick the second time.", style="dim")]
        out += [Text("Log: " + log, style="dim")]
        return Group(*out)


# ── The terminal ────────────────────────────────────────────────────────
KEYS = {b"\x1b[A": "up", b"\x1b[B": "down", b"\x1b[C": "right", b"\x1b[D": "left", b"\x1bOA": "up", b"\x1bOB": "down",
        b"\x1bOC": "right", b"\x1bOD": "left", b"\x1b[5~": "pgup", b"\x1b[6~": "pgdn", b"\x1b": "esc", b"\n": "enter",
        b"\r": "enter", b" ": "space", b"\x7f": "backspace", b"\x08": "backspace", b"k": "up", b"j": "down",
        b"h": "left", b"l": "right", b"q": "q", b"Q": "q", b"\t": "down", b"a": "a", b"A": "a"}


class Terminal:
    def __init__(self):
        import termios
        import tty
        self.termios = termios
        self.fd = sys.stdin.fileno()
        self.tty = tty
        self.old = termios.tcgetattr(self.fd)
        self.cbreak()

    def cbreak(self):
        self.tty.setcbreak(self.fd)  # (Ctrl+C still interrupts)

    def key(self, timeout=None):
        r, _, _ = select.select([self.fd], [], [], timeout)
        if not r:
            return None
        b = os.read(self.fd, 1)
        if b == b"\x1b":
            while select.select([self.fd], [], [], 0.03)[0]:
                b += os.read(self.fd, 1)
                if len(b) >= 4 or b[-1:].isalpha() or b[-1:] == b"~":
                    break
        return KEYS.get(b)

    def restore(self):
        self.termios.tcsetattr(self.fd, self.termios.TCSADRAIN, self.old)


def plan_text(ins, width):
    """install.sh's own plan for these choices (it only reads), as wide as
    the review has room for."""
    try:
        p = subprocess.run([INSTALL] + ins.args() + ["--plan"], capture_output=True, text=True, timeout=120,
                           stdin=subprocess.DEVNULL, env=dict(os.environ, COLUMNS=str(max(60, width - (25 if width >= 76 else 0)))))
    except (OSError, subprocess.SubprocessError) as e:
        return "The plan couldn't be made: {}".format(e)
    text = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", p.stdout + p.stderr)
    start = text.find("The plan")
    return (text[start:] if start >= 0 else text).rstrip() or "install.sh printed no plan (exit {})".format(p.returncode)


def run_install(ins, console, term):
    """install.sh with the choices, its steps live; returns its exit code."""
    term.restore()
    console.print(Text("Your password, for the system changes (sudo):", style="bold"))
    if subprocess.run(["sudo", "-v"]).returncode != 0:
        console.print(Text("sudo didn't accept it: nothing was changed.", style=BAD))
        return 1
    term.cbreak()
    ins.started = time.monotonic()
    # (TESSERA_PROGRESS=lines: builds add BUILD lines, for the progress bar)
    proc = subprocess.Popen(ins.command(), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, bufsize=0,
                            env=dict(os.environ, TESSERA_PROGRESS="lines"))
    buf = b""
    spin = 0
    with Live(ins.render(console.width, console.height), console=console, screen=True, auto_refresh=False) as live:
        fd = proc.stdout.fileno()
        while True:
            r, _, _ = select.select([fd], [], [], 0.1)
            if r:
                chunk = os.read(fd, 65536)
                if not chunk:
                    break
                buf += chunk
                *lines, buf = re.split(rb"\r?\n|\r", buf)
                for line in lines:
                    ins.feed(line.decode("utf-8", "replace"))
            spin += 1
            live.update(ins.render(console.width, console.height, spin), refresh=True)
        if buf:
            ins.feed(buf.decode("utf-8", "replace"))
        ins.finish(proc.wait())
        live.update(ins.render(console.width, console.height), refresh=True)
        size = console.size
        while (k := term.key(0.2)) not in ("enter", "q", "esc"):
            if k is None and console.size != size:
                size = console.size
                live.update(ins.render(console.width, console.height), refresh=True)
    return ins.code


def interactive(ins):
    console = Console()
    term = Terminal()
    code = 0
    try:
        with Live(ins.render(console.width, console.height), console=console, screen=True, auto_refresh=False) as live:
            size = console.size
            while True:
                # (a resized terminal is drawn again at once, not at the next key)
                k = term.key(0.2)
                if k is None:
                    if console.size != size:
                        size = console.size
                        live.update(ins.render(console.width, console.height), refresh=True)
                    continue
                act = ins.key(k)
                if act == "review":
                    ins.plan_text = "Making the plan…"
                    live.update(ins.render(console.width, console.height), refresh=True)
                    ins.plan_text = plan_text(ins, console.width)
                if act in ("quit", "install"):
                    break
                live.update(ins.render(console.width, console.height), refresh=True)
        if act == "quit":
            console.print("Nothing changed.")
            return 0
        if ins.dry:
            console.print(Text("Dry run: nothing changed. The plan for your choices:", style="bold"))
            console.print(ins.plan_text, markup=False, highlight=False)
            console.print(Text("To install with these choices: " + shlex.join(ins.command()), style="dim"))
            return 0
        ins.page = len(ins.pages) - 1
        try:
            code = run_install(ins, console, term)
        except KeyboardInterrupt:
            ins.finish(130)
            code = 130
        log = os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "tessera", "install.log")
        console.print(ins.summary(log))
        return code
    except KeyboardInterrupt:
        console.print("Stopped. Nothing changed." if not ins.steps else "Stopped.")
        return 130
    finally:
        term.restore()


def scripted(ins, keys, width):
    """Each screen as text for the given keys; then the command (tests)."""
    console = Console(file=io.StringIO(), width=width, height=40, force_terminal=False, color_system=None)
    out = sys.stdout

    def frame():
        console.print(ins.render(width, 40))
        out.write(console.file.getvalue() + "\f\n")
        console.file.seek(0)
        console.file.truncate()

    frame()
    for k in keys:
        act = ins.key(k)
        if act == "review":
            ins.plan_text = "(install.sh --plan, not run in a scripted test)"
        if act in ("quit", "install"):
            out.write("ACTION: " + act + "\n")
            break
        frame()
    out.write("COMMAND: " + shlex.join(ins.command()) + "\n")
    return 0


def main(argv):
    keys = None
    facts_file = None
    width = 100
    run = True
    rest = []
    it = iter(argv)
    for a in it:
        if a == "--script":
            keys = next(it, "").replace(",", " ").split()
        elif a == "--facts":
            facts_file = next(it, None)
        elif a == "--width":
            width = int(next(it, "100"))
        elif a == "--no-run":
            run = False
        elif a not in ("--tui", "--yes", "-y"):
            rest.append(a)
    if Console is None:
        print("The interactive installer needs python-rich (sudo pacman -S python-rich). Using the classic prompts.")
        if keys is not None or not run:
            return 1
        os.execv(INSTALL, [INSTALL, "--cli"] + rest)
    if facts_file:
        import json
        with open(facts_file) as f:
            facts = json.load(f)
        system = {"apps_missing": facts.get("apps_missing", False), "walls_ready": facts.get("walls_ready", True),
                  "can_build": facts.get("can_build", {m: {"ok": True, "why": ""} for m in ("build", "buildTuned")})}
        feature_facts = facts.get("features", {})
    else:
        facts, system, feature_facts = hardware.collect(), None, None
    ins = Installer(facts, rest, system, feature_facts)
    if keys is not None:
        return scripted(ins, keys, width)
    if not run or not (sys.stdin.isatty() and sys.stdout.isatty()):
        print("The interactive installer needs a terminal; ./install.sh --cli asks its questions as text.")
        return 1
    signal.signal(signal.SIGTSTP, signal.SIG_IGN)
    return interactive(ins)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
