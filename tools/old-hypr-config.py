#!/usr/bin/env python3
"""What your old Hyprland config set, for install.sh: it's backed up
(hypr.pre-tessera) and Tessera's Lua config takes over, so the
displays, keyboard layout, environment and programs you had there are
written as suggestions, every line commented out, to a file
hyprland.lua loads (~/.config/hypr/tessera/from-your-old-config.lua).
Nothing is applied until you remove the "-- " in front of a line.

  old-hypr-config.py <hyprland.conf or hyprland.lua> <out.lua>
  old-hypr-config.py --keyboard <folder>   the keyboard that folder's config
      sets: layout, variant, model and options, by tabs (nothing for none)

Prints a short summary (nothing when there was nothing to carry over, and
then writes no file). Files the config loads (source = …; require and dofile
in Lua) are read too; $variables are filled in, in the paths as well
(JaKooLit's: $configs = $HOME/.config/hypr/configs, source = $configs/…).
Lua is only looked through, never run: calls to hl.monitor, hl.env and
hl.exec_cmd, and kb_layout and its like. end4's, HyDE's, ML4W's, Caelestia's
and Omarchy's configs are Lua since 2026, and nothing of theirs was kept.
"""
import glob
import os
import re
import sys

# Programs Tessera runs itself, or that would fight with it: marked as such
OWN = ("waybar", "ags", "eww", "hyprpanel", "quickshell", "qs ", "swaync", "mako", "dunst", "hypridle", "swayidle",
       "hyprpaper", "swww", "swaybg", "wl-paste", "cliphist", "polkit", "gnome-keyring", "nm-applet", "blueman-applet",
       "dbus-update-activation-environment", "systemctl --user import-environment", "hyprpm reload", "nwg-dock")
NVIDIA = ("LIBVA_DRIVER_NAME", "__GLX_VENDOR_LIBRARY_NAME", "GBM_BACKEND", "NVD_BACKEND", "WLR_NO_HARDWARE_CURSORS",
          "__GL_GSYNC_ALLOWED", "__GL_VRR_ALLOWED")


def strip_comment(line):
    """Hyprland's comments start at "#"; "##" is a literal "#"."""
    line = line.replace("##", "\0")
    return line.split("#", 1)[0].replace("\0", "#").strip()


def fill(v, variables):
    """$names filled in, longest names first ($term before $t)"""
    for k in sorted(variables, key=len, reverse=True):
        v = v.replace("$" + k, variables[k])
    return v


def hypr_dir():
    return os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "hypr")


def beside(target, top):
    """A path in ~/.config/hypr, in TOP instead when the config read is a
    backup of that folder and has it"""
    here = hypr_dir().rstrip("/") + "/"
    if target.startswith(here):
        kept = os.path.join(top, target[len(here):])
        if glob.glob(kept):
            return kept
    return target


def read(path, seen, depth=0, variables=None, top=None):
    """The config's lines, sourced files in their place."""
    top = top or os.path.dirname(os.path.abspath(path))
    variables = {} if variables is None else variables
    path = os.path.realpath(path)
    if depth > 5 or path in seen:
        return []
    seen.add(path)
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = f.read().splitlines()
    except OSError:
        return []
    out = []
    for raw in lines:
        line = strip_comment(raw)
        m = re.match(r"^source\s*=\s*(.+)$", line)
        if m:
            target = os.path.expanduser(os.path.expandvars(fill(m.group(1).strip(), variables)))
            if not os.path.isabs(target):
                target = os.path.join(os.path.dirname(path), target)
            for p in sorted(glob.glob(beside(target, top))):
                if os.path.isfile(p):
                    out += read(p, seen, depth + 1, variables, top)
            continue
        m = re.match(r"^\$([\w-]+)\s*=\s*(.*)$", line)
        if m:
            variables[m.group(1)] = fill(m.group(2), variables)
        if line:
            out.append(line)
    return out


def parse(lines):
    """{"monitor": [...], "monitorv2": [{key: value}], "env": [(name, value)],
    "exec": [...], "input": {key: value}, "lua": [statements]}"""
    found = empty()
    variables = {}
    stack = []
    for line in lines:
        if line.endswith("{"):
            stack.append(line[:-1].strip().split(":")[0].strip())
            if stack == ["monitorv2"]:
                found["monitorv2"].append({})
            continue
        if line == "}":
            if stack:
                stack.pop()
            continue
        key, eq, value = line.partition("=")
        if not eq:
            continue
        key, value = key.strip(), value.strip()
        if key.startswith("$"):
            variables[key[1:]] = fill(value, variables)
            continue
        value = fill(value, variables)
        path = ":".join(stack + [key])
        if path == "monitor":
            found["monitor"].append(value)
        elif stack == ["monitorv2"]:
            found["monitorv2"][-1][key] = value
        elif path == "env":
            name, _, v = value.partition(",")
            found["env"].append((name.strip(), v.strip()))
        elif path == "exec-once":
            found["exec"].append(value)
        elif path in ("input:kb_layout", "input:kb_variant", "input:kb_options", "input:kb_model"):
            found["input"][path.split(":")[1]] = value
    return found


def empty():
    return {"monitor": [], "monitorv2": [], "env": [], "exec": [], "input": {}, "lua": []}


# ── A Lua config: looked through, never run ─────────────────────────────
def lua_string(text, i):
    """The end of the string or long bracket starting at I (I itself: none)"""
    if text[i] in "\"'":
        j = i + 1
        while j < len(text) and text[j] != text[i] and text[j] != "\n":
            j += 2 if text[j] == "\\" else 1
        return min(j + 1, len(text))
    m = re.compile(r"\[(=*)\[").match(text, i)
    if m:
        end = text.find("]" + m.group(1) + "]", m.end())
        return len(text) if end < 0 else end + len(m.group(1)) + 2
    return i


def lua_code(text):
    """TEXT without its comments"""
    out, i = [], 0
    while i < len(text):
        if text.startswith("--", i):
            j = lua_string(text, i + 2) if text.startswith("[", i + 2) else i + 2
            if j == i + 2:
                j = text.find("\n", i)
                j = len(text) if j < 0 else j
            i = j
            continue
        j = lua_string(text, i)
        j = i + 1 if j == i else j
        out.append(text[i:j])
        i = j
    return "".join(out)


def lua_call(text, i):
    """What's between the brackets of a call, I just past the "(" (None: it
    never closes)"""
    depth, j = 1, i
    while j < len(text):
        k = lua_string(text, j)
        if k > j:
            j = k
            continue
        depth += {"(": 1, ")": -1}.get(text[j], 0)
        if depth == 0:
            return text[i:j]
        j += 1
    return None


def literal(s):
    """A plain quoted string's text, else None"""
    s = s.strip()
    if len(s) < 2 or s[0] not in "\"'" or lua_string(s, 0) != len(s) or s[-1] != s[0]:
        return None
    return re.sub(r"\\(.)", r"\1", s[1:-1])


def lua_files(path, top, seen):
    """The code of a Lua config and the files it loads that are in its folder"""
    path = os.path.realpath(path)
    if path in seen or len(seen) > 200:
        return []
    seen.add(path)
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            code = lua_code(f.read())
    except OSError:
        return []
    out = [code]
    for m in re.finditer(r"\brequire\s*\(?\s*([\"'])([\w./-]+)\1|\bdofile\s*[(,][^)\n]*?([\"'])([^\"'\n]+\.lua)\3", code):
        if m.group(2):
            rel = m.group(2).replace(".", "/")
            names = [os.path.join(top, rel + ".lua"), os.path.join(top, rel, "init.lua")]
        else:
            # (dir .. "/conf/env.lua": what comes before is a folder, most
            # often this one)
            p = os.path.expanduser(m.group(4))
            names = [beside(p, top), os.path.join(top, p.lstrip("/"))]
        for p in names:
            if os.path.isfile(p):
                out += lua_files(p, top, seen)
                break
    return out


def parse_lua(path):
    found = empty()
    for code in lua_files(path, os.path.dirname(os.path.abspath(path)), set()):
        for m in re.finditer(r"\bhl\.(monitor|env|exec_cmd)\s*\(", code):
            args = lua_call(code, m.end())
            if args is None:
                continue
            what = m.group(1)
            whole = f"hl.{what}({args})"
            if what == "monitor":
                # (Hyprland's own line for every screen, which Tessera has too)
                if not re.fullmatch(r'\{ *output *= *"" *, *mode *= *"preferred" *, *position *= *"auto" *, *scale *= *("auto"|1) *,? *\}', " ".join(args.split())):
                    found["lua"].append(whole)
            elif what == "env":
                pair = re.fullmatch(r"""\s*("[^"\n]*"|'[^'\n]*')\s*,\s*("[^"\n]*"|'[^'\n]*')\s*""", args)
                if pair:
                    found["env"].append((literal(pair.group(1)), literal(pair.group(2))))
                else:
                    found["lua"].append(whole)
            elif literal(args) is not None:
                found["exec"].append(literal(args))
        for m in re.finditer(r"\b(kb_(?:layout|variant|model|options))\s*=\s*([\"'])([^\"'\n]*)\2", code):
            found["input"][m.group(1)] = m.group(3)
    return found


def load(path):
    return parse_lua(path) if path.endswith(".lua") else parse(read(path, set()))


def keyboard(folder):
    """"layout\tvariant\tmodel\toptions" of the config in FOLDER, "" for none"""
    for name in ("hyprland.lua", "hyprland.conf"):
        p = os.path.join(folder, name)
        if os.path.isfile(p):
            k = load(p)["input"]
            if not k.get("kb_layout"):
                return ""
            return "\t".join(k.get("kb_" + n, "") for n in ("layout", "variant", "model", "options"))
    return ""


def lua(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def monitor_lua(value):
    """monitor = name, mode, position, scale → hl.monitor({…}); anything else
    (disable, transform, mirror…) stays as it was, to change by hand."""
    parts = [p.strip() for p in value.split(",")]
    if len(parts) == 4 and parts[1] not in ("disable", "disabled", "addreserved"):
        scale = parts[3] if re.fullmatch(r"\d+(\.\d+)?", parts[3]) else lua(parts[3])
        return f"-- hl.monitor({{ output = {lua(parts[0])}, mode = {lua(parts[1])}, position = {lua(parts[2])}, scale = {scale} }})"
    return f"-- (by hand, from: monitor = {value})"


def monitorv2_lua(m):
    """monitorv2 { output = …, mode = … } → hl.monitor({…})"""
    def value(v):
        if v.lower() in ("true", "yes", "on", "false", "no", "off"):
            return "true" if v.lower() in ("true", "yes", "on") else "false"
        return v if re.fullmatch(r"-?\d+(\.\d+)?", v) else lua(v)
    return "-- hl.monitor({ " + ", ".join(f"{k} = {value(v)}" for k, v in m.items() if re.fullmatch(r"\w+", k)) + " })"


def write(found, out, source):
    lines = ["-- Settings from your old Hyprland config (" + source + "), written once by the",
             "-- Tessera installer as suggestions: none of them is on. To use one, remove the",
             '-- "-- " in front of it; Hyprland reloads by itself. Tessera\'s own settings',
             "-- (Settings → Displays, Keyboard) may already cover them.", ""]
    if found["monitor"] or found["monitorv2"]:
        lines += ["-- Displays (Settings → Displays does this too)"] + [monitor_lua(m) for m in found["monitor"]]
        lines += [monitorv2_lua(m) for m in found["monitorv2"]] + [""]
    if found["lua"]:
        lines += ["-- Displays and environment, as they were written (a name in them that isn't in",
                  "-- quotes was set elsewhere in that config)"]
        for s in found["lua"]:
            lines += ["-- " + l for l in s.splitlines()]
        lines.append("")
    if found["input"]:
        fields = ", ".join(f"{k} = {lua(v)}" for k, v in sorted(found["input"].items()))
        lines += ["-- Keyboard (the installer already took your layout from localectl)",
                  f"-- hl.config({{ input = {{ {fields} }} }})", ""]
    if found["env"]:
        lines += ["-- Environment"]
        for name, v in found["env"]:
            note = " -- (NVIDIA: gpu.lua sets what Tessera needs)" if name in NVIDIA else ""
            lines.append(f"-- hl.env({lua(name)}, {lua(v)}){note}")
        lines.append("")
    if found["exec"]:
        lines += ["-- Programs started with the session"]
        for c in found["exec"]:
            own = any(w in c for w in OWN)
            lines.append(f'-- hl.on("hyprland.start", function() hl.exec_cmd({lua(c)}) end)' +
                         (" -- (Tessera does this itself)" if own else ""))
        lines.append("")
    with open(out + ".tmp", "w") as f:
        f.write("\n".join(lines))
    os.replace(out + ".tmp", out)


def summary(found, out):
    said = []
    displays = len(found["monitor"]) + len(found["monitorv2"]) + sum(s.startswith("hl.monitor") for s in found["lua"])
    if displays:
        said.append(f"{displays} display line{'s' * (displays != 1)}")
    if found["input"].get("kb_layout"):
        layout = found["input"]["kb_layout"]
        said.append("keyboard " + layout + (f" ({found['input']['kb_variant']})" if found["input"].get("kb_variant") else ""))
    if found["env"]:
        nv = [n for n, _ in found["env"] if n in NVIDIA]
        said.append(f"{len(found['env'])} env line{'s' * (len(found['env']) != 1)}" + (f" (NVIDIA: {', '.join(nv)})" if nv else ""))
    if found["exec"]:
        said.append(f"{len(found['exec'])} exec-once")
    if not said:
        said.append("a few settings")
    home = os.path.expanduser("~")
    shown = out.replace(home, "~", 1) if out.startswith(home + "/") else out
    return f"Your old Hyprland config had {', '.join(said)}.\nThey're in {shown} as suggestions, turned off: remove \"-- \" to use one."


def main(argv):
    if len(argv) == 2 and argv[0] == "--keyboard":
        k = keyboard(argv[1])
        if k:
            print(k)
        return 0
    if len(argv) != 2:
        print("usage: old-hypr-config.py <hyprland.conf> <out.lua>", file=sys.stderr)
        return 2
    conf, out = argv
    found = load(conf)
    if not any(found.values()):
        return 0
    write(found, out, os.path.basename(conf))
    print(summary(found, out))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
