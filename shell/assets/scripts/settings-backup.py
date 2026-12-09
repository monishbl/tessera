#!/usr/bin/python3 -I
"""Your Tessera setup in one file, and back (Settings → About → Back up and
restore):

  settings-backup.py export <folder> --config DIR [--shell DIR]
  settings-backup.py inspect <file>
  settings-backup.py restore <file> --config DIR [--shell DIR] [--pictures DIR] [--no-undo]
  settings-backup.py export <folder> --config DIR --look-only [--name N] [--author A] [--version V]
  settings-backup.py import <file> --config DIR [--shell DIR] [--pictures DIR] [--no-undo]

The file ("Tessera settings YYYY-MM-DD.tessera", 0600) is a gzipped tar of
  manifest.json   what's in it: the format, when, the home it came from,
                  where each wallpaper went
  config.json     the settings, without keys, tokens or passwords, accounts
                  (Google, iCloud, Microsoft) or this computer's displays
  keybinds.json   the shortcuts and gestures you changed
  focus.json      the Focus modes (not whether one is on)
  wallpapers/…    the pictures in use that aren't Tessera's own (the bundled
                  ones go by name)
Restore keeps this computer's own keys, accounts, displays and sharing
name, moves paths from the old home to this one, puts carried pictures in
~/Pictures/Wallpapers/Restored, and turns off a time-of-day folder or live
video that isn't here. Before it writes anything it saves the setup it
replaces to <config>/backups/before-restore-<stamp>.tessera (Undo restores
that with --no-undo). Files are written whole (a temporary file, then
renamed): a running shell never reads half of one.

A look (Settings → Appearance → Share this look…, "<name>.tessera-look") is
only how Tessera looks: the allow-listed settings in LOOK_KEYS (the look,
accent, glass, transparency, icons, the lock clock, the dock's look) and
the wallpaper's pictures, with look.json {app, kind "look", format, name,
author, version, created, keys}. Nothing else goes in or comes back: not
accessibility (Reduce motion, contrast), not the language's clock, no paths
but the pictures it carries. Import checks every key and value against
LOOK_KEYS (a file with anything else is refused whole), each picture by its
first bytes (its name on disk comes from them), and saves the setup it
replaces first (<config>/backups/before-look-<stamp>.tessera: Undo restores
that with --no-undo). Not yet: a catalogue of looks, or signed ones (a look
is trusted as far as the file is: it can only set these values).

Prints one JSON object: {"ok": true, …} or {"ok": false, "error": "…"}
(what went wrong and how to fix it), exit 0 or 1.
"""
import argparse
import copy
import io
import json
import os
import re
import sys
import tarfile
import time

FORMAT = 1
MAX_PICTURE = 64 * 1024 * 1024
MAX_TOTAL = 256 * 1024 * 1024
MAX_JSON = 8 * 1024 * 1024
JSON_FILES = ("manifest.json", "config.json", "keybinds.json", "focus.json")
PICTURE_NAME = re.compile(r"^wallpapers/[A-Za-z0-9 _.,()+-]{1,160}$")
# A setting holding a key, a token or a password (camelCase or plain)
SECRET = re.compile(r"(^|[a-z_])(key|token|secret|password|passphrase)$|[a-z0-9](Key|Token|Secret|Password|Passphrase)$")
# Whole sections that belong to this computer or its accounts
LOCAL_SECTIONS = ("google", "cloud", "displays")
# Single settings that do: (section, key)
LOCAL_KEYS = (("sharing", "name"), ("ai", "extraModels"))
# The wallpaper settings that point at pictures
WALLPAPER_KEYS = ("path", "lightPath", "darkPath")
PICTURE_EXT = (".jpg", ".jpeg", ".png", ".webp", ".jxl", ".avif", ".bmp", ".gif")

KEEP_UNDO = 3  # restores' undo copies kept (the newest; audit #702)


def settings_file():
    """settings_file.py beside this: the shell's own settings lock and write"""
    import importlib.util
    spec = importlib.util.spec_from_file_location("settings_file", os.path.join(os.path.dirname(os.path.realpath(__file__)), "settings_file.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _old_names():
    """Tessera's old name (migrate-names.py: the one place that knows it)."""
    import importlib.util
    spec = importlib.util.spec_from_file_location("migrate_names", os.path.join(os.path.dirname(os.path.realpath(__file__)), "migrate-names.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


OLD = _old_names()


class Refused(Exception):
    """A file or a request this won't act on; the message says how to fix it."""


# ── Settings in and out ─────────────────────────────────────────────────
def scrub(value):
    """A copy without any setting named like a key, token or password (only
    where it holds text: "passwordAfterSleep" is a number and stays)."""
    if isinstance(value, dict):
        return {k: scrub(v) for k, v in value.items() if not (SECRET.search(k) and isinstance(v, str))}
    if isinstance(value, list):
        return [scrub(v) for v in value]
    return value


def scrub_config(config):
    c = scrub(config if isinstance(config, dict) else {})
    for sec in LOCAL_SECTIONS:
        c.pop(sec, None)
    for sec, key in LOCAL_KEYS:
        if isinstance(c.get(sec), dict):
            c[sec].pop(key, None)
    # AI models are JSON records in a list: the same, inside each
    ai = c.get("ai")
    if isinstance(ai, dict) and isinstance(ai.get("models"), list):
        models = []
        for m in ai["models"]:
            try:
                rec = json.loads(m) if isinstance(m, str) else m
            except ValueError:
                continue
            if isinstance(rec, dict):
                models.append(json.dumps(scrub(rec)))
        ai["models"] = models
    return c


def secrets(value, path=()):
    """This computer's keys and passwords: [(path, value)]."""
    out = []
    if isinstance(value, dict):
        for k, v in value.items():
            if SECRET.search(k) and isinstance(v, str):
                if v:
                    out.append((path + (k,), v))
            else:
                out.extend(secrets(v, path + (k,)))
    return out


def put(d, path, value):
    for k in path[:-1]:
        if not isinstance(d.get(k), dict):
            d[k] = {}
        d = d[k]
    d[path[-1]] = value


def merge_local(restored, current):
    """The restored settings with this computer's own parts kept."""
    new = copy.deepcopy(restored)
    current = current if isinstance(current, dict) else {}
    for sec in LOCAL_SECTIONS:
        if sec in current:
            new[sec] = copy.deepcopy(current[sec])
        else:
            new.pop(sec, None)
    for sec, key in LOCAL_KEYS:
        here = current.get(sec, {}) if isinstance(current.get(sec), dict) else {}
        if key in here:
            put(new, (sec, key), copy.deepcopy(here[key]))
        elif isinstance(new.get(sec), dict):
            new[sec].pop(key, None)
    for path, v in secrets(current):
        put(new, path, v)
    return new


def rehome(value, old, new):
    """Paths under the old home moved to this one."""
    if not old or old == new:
        return value
    if isinstance(value, dict):
        return {k: rehome(v, old, new) for k, v in value.items()}
    if isinstance(value, list):
        return [rehome(v, old, new) for v in value]
    if isinstance(value, str) and (value == old or value.startswith(old + "/")):
        return new + value[len(old):]
    return value


def focus_modes(focus):
    modes = focus.get("modes") if isinstance(focus, dict) else None
    return [m for m in modes if isinstance(m, dict)] if isinstance(modes, list) else []


# ── Places ──────────────────────────────────────────────────────────────
def default_shell():
    return os.path.dirname(os.path.dirname(os.path.dirname(os.path.realpath(__file__))))


def bundled_dirs(shell):
    shell = os.path.realpath(shell)
    return [os.path.join(shell, "assets", "wallpapers"), os.path.join(os.path.dirname(shell), "material", "assets", "wallpapers")]


def bundled_name(path):
    """The bundled picture's name if this is one of Tessera's own (in any
    install: shell/ or material/ assets, or the Material look's root)."""
    if isinstance(path, str) and "/assets/wallpapers/" in path:
        return os.path.basename(path)
    return None


def find_bundled(shell, name):
    for d in bundled_dirs(shell):
        p = os.path.join(d, name)
        if os.path.isfile(p):
            return p
    return ""


def same_picture(folder, data):
    """A file in FOLDER with exactly these bytes, or "" """
    try:
        names = sorted(os.listdir(folder))
    except OSError:
        return ""
    for n in names:
        p = os.path.join(folder, n)
        try:
            if os.path.isfile(p) and not os.path.islink(p) and os.path.getsize(p) == len(data):
                with open(p, "rb") as f:
                    if f.read() == data:
                        return p
        except OSError:
            continue
    return ""


def unique(folder, name):
    base, ext = os.path.splitext(name)
    p, n = os.path.join(folder, name), 2
    while os.path.lexists(p):
        p = os.path.join(folder, "%s %d%s" % (base, n, ext))
        n += 1
    return p


def write_whole(path, data, mode=0o600):
    """Written all at once: a temporary file in the same folder, renamed."""
    d = os.path.dirname(path) or "."
    os.makedirs(d, exist_ok=True)
    tmp = os.path.join(d, ".%s.%d.tmp" % (os.path.basename(path), os.getpid()))
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, mode)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def read_json(path, default):
    try:
        with open(path, "rb") as f:
            data = f.read(MAX_JSON + 1)
        if len(data) > MAX_JSON:
            return default
        return json.loads(data)
    except (OSError, ValueError):
        return default


def mode_of(path, default=0o600):
    try:
        return os.stat(path).st_mode & 0o777
    except OSError:
        return default


# ── Export ──────────────────────────────────────────────────────────────
def build(config_dir, carry=True):
    """The archive's members: {name: bytes}. carry: pictures that aren't
    bundled go in the file (off for the Undo copy: they're still here)."""
    config = scrub_config(read_json(os.path.join(config_dir, "config.json"), {}))
    keybinds = read_json(os.path.join(config_dir, "keybinds.json"), None)
    focus = read_json(os.path.join(config_dir, "focus.json"), None)
    members, pictures, total = {}, {}, 0

    def carry_picture(where, path):
        nonlocal total
        name = bundled_name(path)
        if name:
            pictures[where] = {"bundled": name}
            return
        if not carry or not isinstance(path, str) or not path.lower().endswith(PICTURE_EXT):
            return
        try:
            size = os.path.getsize(path)
            if size > MAX_PICTURE or total + size > MAX_TOTAL:
                return
            with open(path, "rb") as f:
                data = f.read(MAX_PICTURE + 1)
        except OSError:
            return
        if len(data) > MAX_PICTURE:
            return
        clean = re.sub(r"[^A-Za-z0-9 _.,()+-]", "_", os.path.basename(path))[:120] or "picture.jpg"
        member = "wallpapers/%d-%s" % (len(pictures), clean)
        members[member] = data
        total += len(data)
        pictures[where] = {"file": member}

    wp = config.get("wallpaper") if isinstance(config.get("wallpaper"), dict) else {}
    for key in WALLPAPER_KEYS:
        if wp.get(key):
            carry_picture("wallpaper." + key, wp[key])
    if focus is not None:
        modes = focus_modes(focus)
        for m in modes:
            if m.get("wallpaper") and isinstance(m.get("id"), str):
                carry_picture("focus." + m["id"], m["wallpaper"])
        members["focus.json"] = json.dumps({"modes": modes}, indent=2).encode()
    if isinstance(keybinds, dict):
        members["keybinds.json"] = json.dumps(keybinds, indent=2).encode()
    members["config.json"] = json.dumps(config, indent=2).encode()
    manifest = {
        "app": "Tessera", "format": FORMAT, "created": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "home": os.path.expanduser("~"), "wallpapers": pictures,
    }
    members["manifest.json"] = json.dumps(manifest, indent=2).encode()
    return members


def pack(members):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for name in ["manifest.json"] + sorted(n for n in members if n != "manifest.json"):
            info = tarfile.TarInfo(name)
            info.size = len(members[name])
            info.mode = 0o600
            info.mtime = int(time.time())
            tar.addfile(info, io.BytesIO(members[name]))
    return buf.getvalue()


def export(folder, config_dir, name=None, carry=True):
    folder = os.path.abspath(os.path.expanduser(folder))
    if not os.path.isdir(folder):
        raise Refused("That folder isn't there any more. Choose another folder and try again.")
    if not os.access(folder, os.W_OK):
        raise Refused("Tessera can't write to that folder. Choose a folder in your home, like Documents.")
    out = unique(folder, name or "Tessera settings %s.tessera" % time.strftime("%Y-%m-%d"))
    write_whole(out, pack(build(config_dir, carry)))
    return out


# ── Reading a file ──────────────────────────────────────────────────────
NOT_TESSERA = "This isn't a Tessera settings file, or it's damaged. Choose a file made with Back Up Settings."


def unpack(path):
    """The archive's members, checked: only the names this writes, plain
    files, within the size limits."""
    try:
        if os.path.getsize(path) > MAX_TOTAL + MAX_JSON * 4:
            raise Refused("That file is too large to be Tessera settings. Choose a file made with Back Up Settings.")
        tar = tarfile.open(path, mode="r:gz")
    except (OSError, tarfile.TarError, EOFError):
        raise Refused(NOT_TESSERA)
    members, total = {}, 0
    with tar:
        try:
            for info in tar:
                name = info.name
                if name.startswith(("/", "./")) or ".." in name.split("/") or "\\" in name:
                    raise Refused(NOT_TESSERA)
                if name not in JSON_FILES and not PICTURE_NAME.match(name):
                    raise Refused(NOT_TESSERA)
                if not info.isreg() or name in members:
                    raise Refused(NOT_TESSERA)
                limit = MAX_JSON if name in JSON_FILES else MAX_PICTURE
                if info.size > limit or total + info.size > MAX_TOTAL:
                    raise Refused("A part of that file is too large. Choose a file made with Back Up Settings.")
                f = tar.extractfile(info)
                data = f.read(limit + 1) if f else b""
                if len(data) != info.size:
                    raise Refused(NOT_TESSERA)
                total += len(data)
                members[name] = data
        except (tarfile.TarError, EOFError, OSError):
            raise Refused(NOT_TESSERA)
    try:
        manifest = json.loads(members.get("manifest.json", b""))
        config = json.loads(members.get("config.json", b""))
    except ValueError:
        raise Refused(NOT_TESSERA)
    # (or made under the old name: the same settings)
    if not isinstance(manifest, dict) or manifest.get("app") not in ("Tessera", OLD.OLD_BACKUP_APP) or not isinstance(config, dict):
        raise Refused(NOT_TESSERA)
    if not isinstance(manifest.get("format"), int) or manifest["format"] > FORMAT:
        raise Refused("That file was made by a newer Tessera. Update Tessera (Settings → Software Update), then try again.")
    parsed = {"manifest": manifest, "config": config, "keybinds": None, "focus": None, "pictures": {}}
    for key in ("keybinds", "focus"):
        if key + ".json" in members:
            try:
                parsed[key] = json.loads(members[key + ".json"])
            except ValueError:
                raise Refused(NOT_TESSERA)
    parsed["pictures"] = {n: d for n, d in members.items() if n.startswith("wallpapers/")}
    return parsed


def summary(parsed):
    c, kb = parsed["config"], parsed["keybinds"]
    ap = c.get("appearance") if isinstance(c.get("appearance"), dict) else {}
    wp = c.get("wallpaper") if isinstance(c.get("wallpaper"), dict) else {}
    shortcuts = 0
    if isinstance(kb, dict):
        shortcuts += len(kb.get("keybinds") or {}) + len(kb.get("shortcuts") or [])
        g = kb.get("gestures") if isinstance(kb.get("gestures"), dict) else {}
        shortcuts += len(g.get("changes") or {}) + len(g.get("custom") or [])
    picture = wp.get("path") or wp.get("darkPath") or wp.get("lightPath") or ""
    return {
        "created": parsed["manifest"].get("created", ""),
        "look": ap.get("look", "glass"),
        "mode": ap.get("mode", ""),
        "wallpaper": os.path.basename(picture) if picture else ("Changes through the day" if wp.get("dynamic") == "time" else "Tessera's own"),
        "shortcuts": shortcuts,
        "focusModes": [m.get("name", "") for m in focus_modes(parsed["focus"])],
        "pictures": len(parsed["pictures"]),
    }


# ── Restore ─────────────────────────────────────────────────────────────
def restore(path, config_dir, shell=None, pictures_dir=None, undo=True):
    parsed = unpack(path)
    shell = shell or default_shell()
    home = os.path.expanduser("~")
    pictures_dir = pictures_dir or os.path.join(home, "Pictures", "Wallpapers", "Restored")
    manifest = parsed["manifest"]
    old_home = manifest.get("home") if isinstance(manifest.get("home"), str) else ""

    config_path = os.path.join(config_dir, "config.json")
    current = read_json(config_path, {})
    # What it replaces, first, so Undo can bring it back
    undo_file = ""
    if undo:
        backups = os.path.join(config_dir, "backups")
        os.makedirs(backups, mode=0o700, exist_ok=True)
        undo_file = export(backups, config_dir, "before-restore-%s.tessera" % time.strftime("%Y%m%d-%H%M%S"), carry=False)
        settings_file().keep_newest(backups, "before-restore-", KEEP_UNDO)

    config = merge_local(rehome(scrub_config(parsed["config"]), old_home, home), current)
    focus = rehome(parsed["focus"], old_home, home) if parsed["focus"] is not None else None
    keybinds = rehome(parsed["keybinds"], old_home, home) if isinstance(parsed["keybinds"], dict) else None

    # Pictures: the bundled ones from this install, carried ones copied here
    placed, skipped = {}, []
    for where, how in (manifest.get("wallpapers") or {}).items():
        if not isinstance(how, dict):
            continue
        target = ""
        if isinstance(how.get("bundled"), str):
            target = find_bundled(shell, os.path.basename(how["bundled"]))
        elif how.get("file") in parsed["pictures"]:
            os.makedirs(pictures_dir, exist_ok=True)
            data = parsed["pictures"][how["file"]]
            # (restored before: that same picture, not another copy of it)
            target = same_picture(pictures_dir, data)
            if not target:
                target = unique(pictures_dir, how["file"].split("/", 1)[1].split("-", 1)[-1])
                write_whole(target, data, 0o600)
        placed[where] = target
    wp = config.get("wallpaper")
    if isinstance(wp, dict):
        for key in WALLPAPER_KEYS:
            if "wallpaper." + key in placed:
                wp[key] = placed["wallpaper." + key]
            elif wp.get(key) and not os.path.isfile(wp[key]):
                wp[key] = ""  # (Tessera's own picture then)
        if wp.get("dynamicFolder") and not os.path.isdir(wp["dynamicFolder"]):
            skipped.append("the time-of-day wallpaper folder")
            wp["dynamicFolder"] = ""
            if wp.get("dynamic") == "time":
                wp["dynamic"] = "off"
        if wp.get("live") and not os.path.isfile(wp["live"]):
            skipped.append("the live wallpaper (its video isn't on this computer)")
            wp["live"] = ""
        if wp.get("directory") and not os.path.isdir(wp["directory"]):
            wp["directory"] = ""
    if focus is not None:
        modes = focus_modes(focus)
        for m in modes:
            key = "focus." + str(m.get("id"))
            if key in placed:
                m["wallpaper"] = placed[key]
            elif m.get("wallpaper") and not os.path.isfile(m["wallpaper"]):
                m["wallpaper"] = ""
        # (whether a mode is on stays this computer's, if that mode is still there)
        here = read_json(os.path.join(config_dir, "focus.json"), {})
        here = here if isinstance(here, dict) else {}
        keep = here.get("active") in [m.get("id") for m in modes]
        focus = {"modes": modes, "active": here.get("active", "") if keep else "", "until": here.get("until", 0) if keep else 0,
                 "source": here.get("source", "") if keep else "", "restore": here.get("restore", {}) if keep else {},
                 "skipScheduleUntil": here.get("skipScheduleUntil", 0)}

    os.makedirs(config_dir, exist_ok=True)
    written = ["settings"]
    if keybinds is not None:
        p = os.path.join(config_dir, "keybinds.json")
        write_whole(p, json.dumps(keybinds, indent=2).encode(), mode_of(p))
        written.append("shortcuts")
    if focus is not None:
        p = os.path.join(config_dir, "focus.json")
        write_whole(p, json.dumps(focus, indent=2).encode(), mode_of(p))
        written.append("Focus modes")
    if placed:
        written.append("wallpaper")
    # (the settings last: the shell reloads them as they change)
    # (under the shell's settings lock: a change it made since `current` was
    # read is kept, only what the restore changes is laid over it)
    settings_file().replace(current if isinstance(current, dict) else {}, config, config_path)
    ap = config.get("appearance") if isinstance(config.get("appearance"), dict) else {}
    return {"restored": written, "skipped": skipped, "undo": undo_file, "look": ap.get("look", "glass")}


# ── Looks (share a look) ────────────────────────────────────────────────
LOOK_FORMAT = 1
LOOK_EXT = ".tessera-look"
LOOK_MAX_FILE = 80 * 1024 * 1024
LOOK_MAX_PICTURE = 24 * 1024 * 1024
LOOK_MAX_TOTAL = 64 * 1024 * 1024
LOOK_MAX_JSON = 256 * 1024
LOOK_MAX_PICTURES = 3
LOOK_MEMBERS = ("look.json", "settings.json")
LOOK_PICTURE = re.compile(r"^pictures/[0-9]\.(jpg|png|webp|jxl|avif)$")
NOT_LOOK = "This isn't a Tessera look, or it's damaged. Choose a file made with Share This Look."


def _enum(*values):
    return lambda v: isinstance(v, str) and v in values


def _bool(v):
    return isinstance(v, bool)


def _num(lo, hi):
    # (a bool is an int in Python: never a number here; NaN fails both sides)
    return lambda v: isinstance(v, (int, float)) and not isinstance(v, bool) and lo <= v <= hi


def _int(lo, hi):
    return lambda v: isinstance(v, int) and not isinstance(v, bool) and lo <= v <= hi


def _match(pattern):
    rx = re.compile(pattern)
    return lambda v: isinstance(v, str) and rx.fullmatch(v) is not None


ACCENTS = ("blue", "purple", "pink", "red", "orange", "yellow", "green", "teal", "cyan", "indigo", "graphite", "wallpaper")
MENU_ICONS = ("tessera", "distro", "linux", "command", "terminal", "cpu", "atom", "planet", "rocket", "star", "lightning",
              "flame", "leaf", "snowflake", "moon", "cat", "ghost", "alien")
# What a look is: (section, key) → what a value may be (Config.qml's
# comments). Accessibility (reduceMotion, reduceTransparency, contrast) and
# the language's clock (clock24, clockHours, weekStart) are the person's,
# not the look's; the wallpaper's paths come only from the pictures carried.
LOOK_KEYS = {
    ("appearance", "look"): _enum("glass", "material"),
    ("appearance", "mode"): _enum("dark", "light", "auto"),
    ("appearance", "accent"): _enum(*ACCENTS),
    ("appearance", "glass"): _enum("frosted", "liquid", "solid", "custom"),
    ("appearance", "materialSeed"): _match(r"wallpaper|#[0-9A-Fa-f]{6}"),
    ("appearance", "materialStyle"): _enum("tonalSpot", "vibrant", "expressive", "neutral", "content", "fidelity", "monochrome"),
    ("appearance", "materialTransparency"): _num(0, 1),
    ("appearance", "materialBlur"): _bool,
    ("appearance", "materialSounds"): _bool,
    ("appearance", "materialCursor"): _bool,
    ("appearance", "menuIcon"): _enum(*MENU_ICONS),
    ("appearance", "iconTheme"): _match(r"|[A-Za-z0-9][A-Za-z0-9._+ -]{0,63}"),
    ("appearance", "iconStyle"): _enum("look", "default", "dark", "clear", "tinted", "themed", "auto"),
    ("appearance", "iconShape"): _enum("squircle", "original"),
    ("appearance", "iconContrast"): _num(0, 1),
    ("appearance", "iconTile"): _enum("auto", "neutral", "accent"),
    ("appearance", "glassLens"): _num(0, 1),
    ("appearance", "glassFrost"): _num(0, 1),
    ("appearance", "glassSolid"): _num(0, 1),
    ("appearance", "glassTint"): _num(0, 2),
    ("appearance", "glassIor"): _num(1, 2),
    ("appearance", "glassRefraction"): _num(0.4, 2),
    ("appearance", "glassDispersion"): _num(0, 1),
    ("appearance", "glassWindowFrost"): _num(0, 1),
    ("appearance", "glassBlur"): _num(4, 12),
    ("appearance", "glassDepth"): _enum("thin", "depth", "auto"),
    ("appearance", "wallpaperTint"): _bool,
    ("appearance", "screenCorners"): _bool,
    ("appearance", "screenCornerRadius"): _int(0, 40),
    ("appearance", "windowRadius"): _int(0, 40),
    ("appearance", "gaps"): _enum("none", "compact", "comfortable"),
    ("appearance", "decorations"): _enum("none", "controls", "titlebars"),
    ("appearance", "windowTabs"): _enum("hyprland", "finder"),
    ("appearance", "cursor"): _enum("bibata", "macos"),
    ("appearance", "windowOpacity"): _enum("off", "subtle", "more", "custom"),
    ("appearance", "windowOpacityActive"): _num(0.5, 1),
    ("appearance", "windowOpacityInactive"): _num(0.5, 1),
    ("appearance", "motion"): _enum("subtle", "snappy", "expressive"),
    ("appearance", "appTheme"): _enum("off", "accent", "wallpaper"),
    ("lock", "layout"): _enum("ios", "macos"),
    ("lock", "material"): _enum("glass", "frost", "solid", "system"),
    ("lock", "text"): _enum("light", "dark", "auto"),
    ("lock", "clockFace"): _enum("dynamic", "stacked", "wide", "overlap", "analog", "weather"),
    ("lock", "clockSize"): _enum("large", "small"),
    ("lock", "clockWeight"): _int(100, 1000),
    ("lock", "clockWidth"): _int(25, 151),
    ("lock", "clockRound"): _bool,
    ("lock", "notifications"): _enum("shelf", "column", "icons"),
    ("lock", "standbyClockWeight"): _enum("thin", "regular", "bold"),
    ("dock", "iconSize"): _int(24, 96),
    ("dock", "gap"): _num(0.05, 0.4),
    ("dock", "magnification"): _bool,
    ("dock", "magnifiedScale"): _num(1, 2.5),
    ("menubar", "background"): _bool,
    ("emoji", "style"): _enum("android", "apple", "windows"),
    # (how the pictures show: one, or a light and a dark one)
    ("wallpaper", "dynamic"): _enum("off", "appearance"),
}
# The pictures' settings: their values are the pictures, never text from the file
LOOK_PICTURE_KEYS = ("path", "lightPath", "darkPath")
TEXT_FIELD = re.compile(r"[^\x00-\x1f\x7f]{0,80}")


def picture_type(data):
    """A picture's kind from its first bytes ("jpg", "png", "webp", "jxl",
    "avif"), or None: never from its name"""
    if data[:3] == b"\xff\xd8\xff":
        return "jpg"
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return "png"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp"
    if data[:2] == b"\xff\x0a" or data[:12] == b"\x00\x00\x00\x0cJXL \x0d\x0a\x87\x0a":
        return "jxl"
    if data[4:8] == b"ftyp" and data[8:12] in (b"avif", b"avis"):
        return "avif"
    return None


def look_settings(config):
    """The look's settings in a config: {section: {key: value}}, only the
    allow-listed ones whose values are right"""
    out = {}
    for (sec, key), ok in LOOK_KEYS.items():
        sect = config.get(sec) if isinstance(config.get(sec), dict) else {}
        if key in sect and ok(sect[key]):
            out.setdefault(sec, {})[key] = sect[key]
    return out


def look_name(text):
    """A look's name as a file name"""
    clean = re.sub(r"[^A-Za-z0-9 _.,()+-]", "_", text).strip(" .")[:60]
    return clean or "Tessera look"


def export_look(folder, config_dir, name=None, author="", version="1"):
    folder = os.path.abspath(os.path.expanduser(folder))
    if not os.path.isdir(folder):
        raise Refused("That folder isn't there any more. Choose another folder and try again.")
    if not os.access(folder, os.W_OK):
        raise Refused("Tessera can't write to that folder. Choose a folder in your home, like Documents.")
    name = (name or "").strip() or "Tessera look %s" % time.strftime("%Y-%m-%d")
    for field, text in (("name", name), ("author", author), ("version", version)):
        if not TEXT_FIELD.fullmatch(text or ""):
            raise Refused("The look's %s is too long or has odd characters. Keep it under 80 letters." % field)
    config = read_json(os.path.join(config_dir, "config.json"), {})
    config = config if isinstance(config, dict) else {}
    settings = look_settings(config)
    wp = config.get("wallpaper") if isinstance(config.get("wallpaper"), dict) else {}
    # (a time-of-day folder or a video isn't carried: its picture now is)
    dynamic = "appearance" if wp.get("dynamic") == "appearance" else "off"
    settings.setdefault("wallpaper", {})["dynamic"] = dynamic
    members, pictures, total = {}, {}, 0
    for key in (("lightPath", "darkPath") if dynamic == "appearance" else ("path",)):
        path = wp.get(key) or ""
        bundled = bundled_name(path)
        if not path or bundled:
            pictures[key] = {"bundled": bundled or ""}
            continue
        try:
            if not os.path.isfile(path) or os.path.getsize(path) > LOOK_MAX_PICTURE:
                continue
            with open(path, "rb") as f:
                data = f.read(LOOK_MAX_PICTURE + 1)
        except OSError:
            continue
        kind = picture_type(data)
        if not kind or len(data) > LOOK_MAX_PICTURE or total + len(data) > LOOK_MAX_TOTAL:
            continue
        member = "pictures/%d.%s" % (len(members), kind)
        members[member] = data
        total += len(data)
        pictures[key] = {"file": member}
    keys = sorted("%s.%s" % (sec, k) for sec, d in settings.items() for k in d) + sorted("wallpaper." + k for k in pictures)
    manifest = {"app": "Tessera", "kind": "look", "format": LOOK_FORMAT, "name": name, "author": author or "",
                "version": version or "1", "created": time.strftime("%Y-%m-%dT%H:%M:%S"), "keys": keys, "wallpapers": pictures}
    members["settings.json"] = json.dumps(settings, indent=2).encode()
    members["look.json"] = json.dumps(manifest, indent=2).encode()
    out = unique(folder, look_name(name) + LOOK_EXT)
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for n in ["look.json"] + sorted(x for x in members if x != "look.json"):
            info = tarfile.TarInfo(n)
            info.size = len(members[n])
            info.mode = 0o644
            info.mtime = int(time.time())
            tar.addfile(info, io.BytesIO(members[n]))
    write_whole(out, buf.getvalue(), 0o644)
    return out


def _strict_json(data):
    def no_constant(c):
        raise ValueError(c)
    return json.loads(data, parse_constant=no_constant)


def unpack_look(path):
    """A look file, checked whole: only look.json, settings.json and up to
    three pictures (each what its first bytes say), every setting in
    LOOK_KEYS with a value it allows; else Refused"""
    try:
        if os.path.getsize(path) > LOOK_MAX_FILE:
            raise Refused("That file is too large to be a Tessera look.")
        tar = tarfile.open(path, mode="r:gz")
    except (OSError, tarfile.TarError, EOFError):
        raise Refused(NOT_LOOK)
    members, total = {}, 0
    with tar:
        try:
            for info in tar:
                name = info.name
                if len(members) >= len(LOOK_MEMBERS) + LOOK_MAX_PICTURES:
                    raise Refused(NOT_LOOK)
                if name not in LOOK_MEMBERS and not LOOK_PICTURE.match(name):
                    raise Refused(NOT_LOOK)
                if not info.isreg() or name in members:
                    raise Refused(NOT_LOOK)
                limit = LOOK_MAX_JSON if name in LOOK_MEMBERS else LOOK_MAX_PICTURE
                if info.size > limit or total + info.size > LOOK_MAX_TOTAL:
                    raise Refused("A picture in that look is too large.")
                f = tar.extractfile(info)
                data = f.read(limit + 1) if f else b""
                if len(data) != info.size:
                    raise Refused(NOT_LOOK)
                if name.startswith("pictures/") and picture_type(data) != name.rsplit(".", 1)[1]:
                    raise Refused("A picture in that look isn't a picture. Ask whoever made it for a new copy.")
                total += len(data)
                members[name] = data
        except (tarfile.TarError, EOFError, OSError):
            raise Refused(NOT_LOOK)
    try:
        manifest = _strict_json(members.get("look.json", b""))
        settings = _strict_json(members.get("settings.json", b""))
    except ValueError:
        raise Refused(NOT_LOOK)
    if not isinstance(manifest, dict) or manifest.get("app") != "Tessera" or manifest.get("kind") != "look" or not isinstance(settings, dict):
        raise Refused(NOT_LOOK)
    if not isinstance(manifest.get("format"), int) or isinstance(manifest.get("format"), bool) or manifest["format"] > LOOK_FORMAT:
        raise Refused("That look was made by a newer Tessera. Update Tessera (Settings → Software Update), then try again.")
    for field in ("name", "author", "version", "created"):
        if not isinstance(manifest.get(field, ""), str) or not TEXT_FIELD.fullmatch(manifest.get(field, "")):
            raise Refused(NOT_LOOK)
    for sec, d in settings.items():
        if not isinstance(d, dict):
            raise Refused(NOT_LOOK)
        for k, v in d.items():
            ok = LOOK_KEYS.get((sec, k))
            if ok is None:
                raise Refused("That look changes %s.%s, which a look can't. Ask whoever made it for a new copy." % (sec, k))
            if not ok(v):
                raise Refused("That look's %s.%s isn't a value Tessera knows. Ask whoever made it for a new copy." % (sec, k))
    pictures = manifest.get("wallpapers", {})
    if not isinstance(pictures, dict):
        raise Refused(NOT_LOOK)
    for k, how in pictures.items():
        if k not in LOOK_PICTURE_KEYS or not isinstance(how, dict) or len(how) != 1:
            raise Refused(NOT_LOOK)
        if "file" in how and how["file"] not in members:
            raise Refused(NOT_LOOK)
        if "bundled" in how and not (isinstance(how["bundled"], str) and re.fullmatch(r"|[A-Za-z0-9_.-]{1,80}", how["bundled"]) and ".." not in how["bundled"]):
            raise Refused(NOT_LOOK)
        if "file" not in how and "bundled" not in how:
            raise Refused(NOT_LOOK)
    return {"manifest": manifest, "settings": settings, "pictures": {n: d for n, d in members.items() if n.startswith("pictures/")}}


def look_summary(parsed):
    m, st = parsed["manifest"], parsed["settings"]
    ap = st.get("appearance", {})
    return {"kind": "look", "name": m.get("name", ""), "author": m.get("author", ""), "version": m.get("version", ""),
            "created": m.get("created", ""), "look": ap.get("look", ""), "mode": ap.get("mode", ""), "accent": ap.get("accent", ""),
            "settings": sum(len(d) for d in st.values()), "pictures": len(parsed["pictures"])}


def import_look(path, config_dir, shell=None, pictures_dir=None, undo=True):
    parsed = unpack_look(path)
    shell = shell or default_shell()
    m = parsed["manifest"]
    pictures_dir = pictures_dir or os.path.join(os.path.expanduser("~"), "Pictures", "Wallpapers", "Looks", look_name(m.get("name", "")))
    config_path = os.path.join(config_dir, "config.json")
    current = read_json(config_path, {})
    current = current if isinstance(current, dict) else {}
    undo_file = ""
    if undo:
        backups = os.path.join(config_dir, "backups")
        os.makedirs(backups, mode=0o700, exist_ok=True)
        undo_file = export(backups, config_dir, "before-look-%s.tessera" % time.strftime("%Y%m%d-%H%M%S"), carry=False)
        settings_file().keep_newest(backups, "before-look-", KEEP_UNDO)
    new = copy.deepcopy(current)
    pictures = m.get("wallpapers") or {}
    for sec, d in parsed["settings"].items():
        if sec == "wallpaper" and not pictures:
            continue  # (how pictures show, with none carried: the wallpaper stays)
        if not isinstance(new.get(sec), dict):
            new[sec] = {}
        new[sec].update(copy.deepcopy(d))
    placed = {}
    for key, how in pictures.items():
        if "bundled" in how:
            # (Tessera's own picture: this install's copy, else its default)
            placed[key] = find_bundled(shell, how["bundled"]) if how["bundled"] else ""
            continue
        data = parsed["pictures"][how["file"]]
        os.makedirs(pictures_dir, exist_ok=True)
        target = same_picture(pictures_dir, data)
        if not target:
            target = unique(pictures_dir, "%s.%s" % (key, picture_type(data)))
            write_whole(target, data, 0o600)
        placed[key] = target
    if placed:
        wp = new["wallpaper"] if isinstance(new.get("wallpaper"), dict) else {}
        new["wallpaper"] = wp
        wp.update(placed)
        # (the look's pictures show: no video over them, no time-of-day folder)
        wp["live"] = ""
        if wp.get("dynamic") not in ("off", "appearance"):
            wp["dynamic"] = "off"
    settings_file().replace(current, new, config_path)
    ap_old = current.get("appearance") if isinstance(current.get("appearance"), dict) else {}
    ap = new.get("appearance") if isinstance(new.get("appearance"), dict) else {}
    return {"name": m.get("name", ""), "applied": sum(len(d) for d in parsed["settings"].values()), "wallpaper": bool(placed),
            "undo": undo_file, "look": ap.get("look", "glass"), "iconTheme": ap.get("iconTheme", "") != ap_old.get("iconTheme", "")}


def main(argv):
    ap = argparse.ArgumentParser(description="Back up and restore Tessera settings; share a look")
    sub = ap.add_subparsers(dest="cmd", required=True)
    e = sub.add_parser("export")
    e.add_argument("folder")
    e.add_argument("--config", required=True)
    e.add_argument("--shell")
    e.add_argument("--look-only", action="store_true")
    e.add_argument("--name", default="")
    e.add_argument("--author", default="")
    e.add_argument("--version", default="1")
    i = sub.add_parser("inspect")
    i.add_argument("file")
    for cmd in ("restore", "import"):
        r = sub.add_parser(cmd)
        r.add_argument("file")
        r.add_argument("--config", required=True)
        r.add_argument("--shell")
        r.add_argument("--pictures")
        r.add_argument("--no-undo", action="store_true")
    a = ap.parse_args(argv)
    try:
        if a.cmd == "export" and a.look_only:
            out = {"file": export_look(a.folder, a.config, a.name, a.author, a.version)}
        elif a.cmd == "export":
            out = {"file": export(a.folder, a.config)}
        elif a.cmd == "inspect":
            out = look_summary(unpack_look(a.file)) if a.file.endswith(LOOK_EXT) else summary(unpack(a.file))
        elif a.cmd == "import":
            out = import_look(a.file, a.config, a.shell, a.pictures, undo=not a.no_undo)
        else:
            out = restore(a.file, a.config, a.shell, a.pictures, undo=not a.no_undo)
        print(json.dumps(dict(ok=True, **out)))
        return 0
    except Refused as err:
        print(json.dumps({"ok": False, "error": str(err)}))
    except OSError as err:
        print(json.dumps({"ok": False, "error": "Couldn't %s: %s. Check there's free space and the folder is yours, then try again." % (
            {"export": "save the file", "inspect": "read the file", "restore": "restore the settings", "import": "apply the look"}[a.cmd], err.strerror or err)}))
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
