#!/usr/bin/env python3
"""hypr/tessera/keypos.lua: which default shortcuts' keys a keyboard layout
hasn't got (or has only with Shift: AZERTY's digits), so they're bound by the
key's place instead. Made from this computer's xkb layouts with libxkbcommon;
run it again when a layout is missing.
    tools/gen-keypos.py          writes the file
A key a layout has unshifted keeps its name, wherever it is. One it hasn't goes
to its place on a US keyboard; a named key already at that place moves to its
own US place too, so no key does two things."""
import ctypes
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
US = {}
for row, first in (("1234567890", 10), ("qwertyuiop", 24), ("asdfghjkl", 38), ("zxcvbnm", 52)):
    US.update({c: first + i for i, c in enumerate(row)})
US.update(minus=20, equal=21, bracketleft=34, bracketright=35, semicolon=47, apostrophe=48, comma=59, period=60, slash=61)
MAIN = [49, *range(10, 22), *range(24, 36), *range(38, 49), 51, *range(52, 62), 94]


class Names(ctypes.Structure):
    _fields_ = [(n, ctypes.c_char_p) for n in ("rules", "model", "layout", "variant", "options")]


class Xkb:
    def __init__(self):
        self.x = x = ctypes.CDLL("libxkbcommon.so.0")
        for f in ("xkb_context_new", "xkb_keymap_new_from_names", "xkb_state_new"):
            getattr(x, f).restype = ctypes.c_void_p
        x.xkb_keymap_new_from_names.argtypes = [ctypes.c_void_p, ctypes.POINTER(Names), ctypes.c_int]
        x.xkb_state_new.argtypes = [ctypes.c_void_p]
        x.xkb_state_key_get_one_sym.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        x.xkb_state_unref.argtypes = x.xkb_keymap_unref.argtypes = [ctypes.c_void_p]
        x.xkb_context_set_log_level.argtypes = [ctypes.c_void_p, ctypes.c_int]
        self.ctx = x.xkb_context_new(0)
        x.xkb_context_set_log_level(self.ctx, 10)

    def syms(self, layout, variant):
        """{code: what the key types with nothing held}"""
        km = self.x.xkb_keymap_new_from_names(self.ctx, ctypes.byref(Names(b"evdev", b"pc105", layout.encode(), variant.encode(), b"")), 0)
        if not km:
            return None
        st = self.x.xkb_state_new(km)
        out = {}
        buf = ctypes.create_string_buffer(64)
        for code in MAIN:
            s = self.x.xkb_state_key_get_one_sym(st, code)
            if s:
                self.x.xkb_keysym_get_name(s, buf, 64)
                out[code] = buf.value.decode()
        self.x.xkb_state_unref(st)
        self.x.xkb_keymap_unref(km)
        return out


def moved(syms):
    """{key name: code} for those to bind by place"""
    where = {}
    for code, s in syms.items():
        where.setdefault(s, code)
    out = {k: c for k, c in US.items() if k not in where}
    while True:
        used = set(out.values())
        more = {k: c for k, c in US.items() if k not in out and where[k] in used}
        if not more:
            return out
        out.update(more)


def layouts():
    text = next(p for p in (Path("/usr/share/X11/xkb/rules/evdev.lst"), Path("/usr/share/X11/xkb/rules/base.lst")) if p.exists()).read_text()
    part = {m[1]: m[2] for m in re.finditer(r"^! (\w+)\n(.*?)(?=^!|\Z)", text, re.M | re.S)}
    for line in part["layout"].splitlines():
        if line.strip():
            yield line.split()[0], ""
    for line in part["variant"].splitlines():
        m = re.match(r"\s*(\S+)\s+([^:\s]+):", line)
        if m:
            yield m[2], m[1]


def main():
    xkb = Xkb()
    plans = {}
    for layout, variant in sorted(layouts()):
        syms = xkb.syms(layout, variant)
        if not syms or layout == "custom":
            continue
        plan = moved(syms)
        if plan:
            # (each with what the layout has there: a shortcut of yours may name it)
            body = " ".join(f"{k}={c}:{syms.get(c, '')}" for k, c in sorted(plan.items()))
            plans.setdefault(body, []).append(layout + (":" + variant if variant else ""))
    src = (ROOT / "tools/keypos.lua.in").read_text()
    rows = "".join(f'    {{ "{" ".join(who)}",\n      "{body}" }},\n' for body, who in sorted(plans.items(), key=lambda p: p[1]))
    (ROOT / "hypr/tessera/keypos.lua").write_text(src.replace("@ROWS@\n", rows))
    print(f"{sum(map(len, plans.values()))} layouts, {len(plans)} plans", file=sys.stderr)


if __name__ == "__main__":
    main()
