"""shell/assets/scripts/display-scale.lua: a scale for the displays Hyprland's
"auto" gets wrong (no size, a made-up one, small and sharp), never over your
own. Plain Lua with a stub `hl`; and how hypr/ loads it."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
MONS, ON, SPECS = {}, {}, {}
hl = {
    get_monitors = function() return MONS end,
    on = function(e, f) ON[e] = f end,
    monitor = function(s) SPECS[#SPECS + 1] = s end,
}
TESSERA_USER_DIR, TESSERA_HYPR_DIR = arg[2], arg[2] .. "/hypr/tessera"
function mon(name, w, h, mw, mh, desc) return { name = name, width = w, height = h, physical_width = mw, physical_height = mh, description = desc or "" } end
function file(name, text) local f = assert(io.open(arg[2] .. "/" .. name, "w")); f:write(text); f:close() end
function load() dofile(arg[1] .. "/shell/assets/scripts/display-scale.lua") end
function is(got, want, what) if got ~= want then error((what or "") .. ": " .. tostring(got) .. " not " .. tostring(want), 2) end end
'''

CASES = {
    "the scale": r'''
load()
local S = TESSERA_DISPLAY_SCALE
is(S(1024, 768, 0, 0), 1, "a projector without a size")
is(S(1920, 1080, 0, 0), 1, "no EDID, a virtual machine")
is(S(1920, 1080, 160, 90), 1, "a TV giving its shape in cm")
is(S(1920, 1080, nil, nil), 1, "nothing said at all")
is(S(3840, 2160, 0, 0), nil, "a 4K one: twice as large is right")
is(S(3840, 2160, 1600, 900), 2, "a 70 inch 4K TV and its shape: Hyprland's 1 would be tiny")
is(S(1280, 800, 150, 94), 1.25, "a handheld")
is(S(800, 1280, 94, 150), 1.25, "...its panel on its side")
is(S(1366, 768, 220, 124), 1, "a 10 inch laptop")
is(S(1920, 1200, 172, 107), 1.5, "an 8 inch handheld")
is(S(1920, 1080, 310, 174), nil, "a 14 inch laptop: Hyprland's 1.5")
is(S(2880, 1800, 302, 189), nil, "a 14 inch 2.8K laptop")
is(S(1366, 768, 344, 194), nil, "a 15 inch 1366x768 laptop")
is(S(2560, 1440, 597, 336), nil, "a 27 inch monitor")
is(S(5120, 2880, 597, 336), nil, "5K")
is(S(3440, 1440, 797, 334), nil, "ultrawide")
is(S(0, 0, 0, 0), nil, "no mode yet")
''',
    "plugged in, and another on that connector after it": r'''
load()
ON["monitor.added"](mon("HDMI-A-1", 1024, 768, 0, 0))
is(#SPECS, 1); is(SPECS[1].output, "HDMI-A-1"); is(SPECS[1].scale, 1)
ON["monitor.added"](mon("HDMI-A-1", 3840, 2160, 600, 340))
is(#SPECS, 2); is(SPECS[2].scale, "auto", "its own scale again")
ON["monitor.added"](mon("HDMI-A-1", 3840, 2160, 600, 340))
is(#SPECS, 2, "nothing to say about an ordinary one")
''',
    "a config reload says it again": r'''
MONS = { mon("eDP-1", 1280, 800, 150, 94), mon("DP-1", 2560, 1440, 597, 336) }
load()
is(#SPECS, 1); is(SPECS[1].scale, 1.25)
''',
    "your own settings are never touched": r'''
file("monitors.lua", '-- hl.monitor({ output = "DP-9" })\nhl.monitor({ output = "desc:Acme Beamer 1", mode = "preferred", scale = 2 })\nhl.monitor({ output = "HDMI-A-2", scale = 2 })\n')
load()
local add = ON["monitor.added"]
add(mon("HDMI-A-1", 1024, 768, 0, 0, "Acme Beamer 1"))
add(mon("HDMI-A-2", 1024, 768, 0, 0))
is(#SPECS, 0)
add(mon("DP-9", 1024, 768, 0, 0))
is(#SPECS, 1, "a line turned off isn't a setting")
file("hypr/custom.lua", "hl.monitor({ output = '', scale = 1.5 })\n")
add(mon("DP-3", 1024, 768, 0, 0))
is(#SPECS, 1, "a rule for every display in custom.lua")
''',
    "only real outputs": r'''
load()
for _, n in ipairs({ "FALLBACK", "HEADLESS-2", "WAYLAND-1", "X11-1", "TESSERA-1" }) do ON["monitor.added"](mon(n, 1920, 1080, 0, 0)) end
is(#SPECS, 0)
''',
    "the login screen: no settings anywhere": r'''
TESSERA_USER_DIR, TESSERA_HYPR_DIR = nil, nil
load()
ON["monitor.added"](mon("HDMI-A-1", 1024, 768, 0, 0))
is(#SPECS, 1)
''',
}


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class DisplayScale(unittest.TestCase):
    def test_cases(self):
        for name, body in CASES.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as d:
                Path(d, "hypr/tessera").mkdir(parents=True)
                p = Path(d) / "t.lua"
                p.write_text(STUB + body)
                r = subprocess.run(["lua", str(p), str(ROOT), d], capture_output=True, text=True, timeout=30)
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_the_desktop_and_the_login_screen_load_it(self):
        self.assertIn('"/assets/scripts/display-scale.lua"', (ROOT / "hypr/tessera/displays.lua").read_text())
        # (tessera-root copies the shell folder there with greeter.lua)
        self.assertIn('"/usr/share/tessera/shell/assets/scripts/display-scale.lua"', (ROOT / "hypr/greeter.lua").read_text())


# look.lua with a stub hl: what it turns off when the processor draws
LOOK = r'''
CFG = {}
local function merge(into, t) for k, v in pairs(t) do if type(v) == "table" and type(into[k]) == "table" then merge(into[k], v) else into[k] = v end end end
hl = setmetatable({ config = function(t) merge(CFG, t) end }, { __index = function() return function() end end })
dofile(arg[1])
local d = CFG.decoration
print(tostring(d.shadow.enabled) .. " " .. d.blur.passes .. " " .. tostring(d.blur.enabled) .. " " .. tostring(CFG.misc.disable_scale_notification))
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class NoGpu(unittest.TestCase):
    def look(self, *nodes):
        with tempfile.TemporaryDirectory() as d:
            for n in nodes:
                Path(d, "sys/class/drm", n).mkdir(parents=True)
            Path(d, "t.lua").write_text(LOOK)
            r = subprocess.run(["lua", d + "/t.lua", str(ROOT / "hypr/tessera/look.lua")], capture_output=True, text=True, timeout=30,
                               env={"PATH": os.environ["PATH"], "HOME": d, "TESSERA_SYSFS": d + "/sys"})
            self.assertEqual(r.returncode, 0, r.stderr)
            return r.stdout.strip()

    def test_lighter_only_when_the_processor_draws(self):
        # a GPU; a display chip without a render node; nothing to go by
        self.assertEqual(self.look("card1", "card1-eDP-1", "renderD128"), "true 3 true true")
        self.assertEqual(self.look("card0", "card0-Virtual-1"), "false 1 true true")
        self.assertEqual(self.look(), "true 3 true true")


if __name__ == "__main__":
    unittest.main()
