#!/usr/bin/env python3
"""Will this Hyprland take the glass plugin? Hyprland compares a key before it
loads one (PluginAPI.hpp, __hyprland_api_get_client_hash): its source commit
and the x.y of the five libraries it was built with, all from its own
version.h. So a rebuilt package at the same version counts too (22 Dec:
hyprland 0.57.2 built again for hyprgraphics 0.8, and the plugin was refused).

  glass-abi.py key              the installed headers' key (what a build now is for)
  glass-abi.py stale [SO]       exit 0: SO was built for another one, build it
                                again; 1: it's current; 3: can't tell, or no plugin
  glass-abi.py check SO         would the installed Hyprland load SO? Its key is
                                the headers', and every symbol SO needs is there.
                                Reads files only, loads nothing. exit 0 yes;
                                1 no (says why); 3 can't tell
  glass-abi.py login            does the Hyprland that's running need a new login
                                before it can load a plugin built now? exit 0 yes
                                (says why); 1 no; 3 not in a session

What a build was for is kept beside it (tessera-glass.built-against,
tools/build-plugin.sh). Builds from before 24 Dec have none: theirs is read
from the plugin itself, which has the commit and the versions in it.
Tests: TESSERA_HYPR_VERSION_H, TESSERA_HYPRLAND_BIN, TESSERA_PROC.
"""
import json
import os
import re
import shutil
import subprocess
import sys

# (in the key's order: its short name, version.h's)
LIBS = (("aq", "AQUAMARINE"), ("hu", "HYPRUTILS"), ("hg", "HYPRGRAPHICS"), ("hc", "HYPRCURSOR"), ("hlg", "HYPRLANG"))
YES, NO, UNKNOWN = 0, 1, 3


def out_of(cmd, timeout=20):
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
        return r.stdout if r.returncode == 0 else ""
    except (OSError, subprocess.SubprocessError):
        return ""


def read(path):
    try:
        with open(path, errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def data_dir():
    return os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "tessera")


def version_h():
    if os.environ.get("TESSERA_HYPR_VERSION_H"):
        return os.environ["TESSERA_HYPR_VERSION_H"]
    # (another Hyprland's headers: PKG_CONFIG_PATH, as the plugin's Makefile)
    inc = out_of(["pkg-config", "--variable=includedir", "hyprland"]).strip() or "/usr/include"
    return os.path.join(inc, "hyprland/src/version.h")


def minor(v):
    """stripPatch: 0.8.0 -> 0.8"""
    return v.rsplit(".", 1)[0] if "." in v else v


def facts(text):
    """(commit, {lib: version}) from version.h; None when it isn't all there"""
    d = dict(re.findall(r'^\s*#define\s+(\w+)\s+"([^"]*)"', text, re.M))
    commit = d.get("GIT_COMMIT_HASH", "")
    libs = {short: d.get(name + "_VERSION", "") for short, name in LIBS}
    return (commit, libs) if commit and all(libs.values()) else None


def key_of(f):
    return f[0] + "".join(f"_{short}_{minor(f[1][short])}" for short, _ in LIBS)


def headers_key():
    f = facts(read(version_h()))
    return key_of(f) if f else ""


def built_in(so, f):
    """A plugin without its record: are this Hyprland's commit and library
    versions the ones compiled into it?"""
    try:
        with open(so, "rb") as fd:
            body = fd.read()
    except OSError:
        return None
    return f[0].encode() in body and all(b"\0" + v.encode() + b"\0" in body for v in f[1].values())


def stale(so):
    f = facts(read(version_h()))
    if not f or not os.path.isfile(so):
        return UNKNOWN
    # (beside the file itself: a bundle's is a link into its version's folder.
    # An older script's build after it, without a record: not this one's)
    so = os.path.realpath(so)
    rec = os.path.join(os.path.dirname(so), "tessera-glass.built-against")
    was = read(rec).strip()
    if was and os.path.getmtime(so) <= os.path.getmtime(rec) + 2:
        return NO if was == key_of(f) else YES
    return NO if built_in(so, f) else YES


def hyprland_bin():
    return os.environ.get("TESSERA_HYPRLAND_BIN") or shutil.which("Hyprland") or ""


def abi_in(text):
    try:
        v = json.loads(text)
    except ValueError:
        return ""
    return v.get("abiHash") or "" if isinstance(v, dict) else ""


def symbols(path, *flags):
    """The dynamic symbols nm lists, without their @version"""
    return {line.split()[-1].split("@")[0] for line in out_of(["nm", "-D", *flags, path]).splitlines() if line.strip()}


def libraries(path):
    return set(re.findall(r"=> (/\S+)", out_of(["ldd", path])))


def missing_symbols(so, binary):
    """What SO needs that neither Hyprland nor any library of the two has;
    None when that can't be told"""
    if not shutil.which("nm") or not shutil.which("ldd"):
        return None
    # ("U" only: a weak one may be missing)
    need = {line.split()[-1].split("@")[0] for line in out_of(["nm", "-D", "--undefined-only", so]).splitlines() if line.split()[:1] == ["U"]}
    have = symbols(binary, "--defined-only")
    if not need or not have:
        return None
    libs = libraries(binary) | libraries(so)
    if not libs:
        return None
    for lib in libs:
        if need <= have:
            break
        have |= symbols(lib, "--defined-only")
    return sorted(need - have)


def check(so):
    binary, key = hyprland_bin(), headers_key()
    if not binary or not key or not os.path.isfile(so):
        return UNKNOWN, "can't tell: no Hyprland, headers or plugin here"
    # (built for another Hyprland on purpose: not the installed one's business)
    if os.environ.get("PKG_CONFIG_PATH"):
        return UNKNOWN, "built for the Hyprland in PKG_CONFIG_PATH"
    installed = abi_in(out_of([binary, "--version-json"]))
    if installed and installed != key:
        return NO, "Hyprland's headers don't match the installed Hyprland: update the hyprland package"
    gone = missing_symbols(so, binary)
    if gone:
        return NO, f"the installed Hyprland doesn't have what the plugin needs ({gone[0]}{' and %d more' % (len(gone) - 1) if len(gone) > 1 else ''})"
    if not installed or gone is None:
        return UNKNOWN, "can't tell whether the installed Hyprland takes it"
    return YES, "the installed Hyprland takes it"


def login():
    sig = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE", "")
    run = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    if not sig:
        return UNKNOWN, ""
    pid = (read(os.path.join(run, "hypr", sig, "hyprland.lock")).splitlines() or [""])[0].strip()
    if pid.isdigit():
        try:
            if os.readlink(os.path.join(os.environ.get("TESSERA_PROC") or "/proc", pid, "exe")).endswith(" (deleted)"):
                return YES, "Hyprland was updated since you logged in"
        except OSError:
            pass
    running, key = abi_in(out_of(["hyprctl", "version", "-j"], 5)), headers_key()
    if not running or not key:
        return UNKNOWN, ""
    return (YES, "the Hyprland that's running is another build than the installed one") if running != key else (NO, "")


def main(argv):
    what = argv[0] if argv else ""
    so = argv[1] if len(argv) > 1 else os.path.join(data_dir(), "tessera-glass.so")
    if what == "key":
        k = headers_key()
        if k:
            print(k)
        return YES if k else UNKNOWN
    if what == "stale":
        return stale(so)
    if what in ("check", "login"):
        code, why = check(so) if what == "check" else login()
        if why:
            print(why)
        return code
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
