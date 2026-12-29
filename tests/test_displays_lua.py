"""One display always on, without the shell (hypr/tessera/displays.lua, 24
Dec): plain Lua with a stub `hl` holding a few displays."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
local root = arg[1]
MONS, ON, BINDS, SPECS, RAN, DPMS, EVENTS = {}, {}, {}, {}, {}, {}, {}
function mon(name, on) local m = { name = name, enabled = on }; table.insert(MONS, m); return m end
function find(name) for _, m in ipairs(MONS) do if m.name == name then return m end end end
function drop(name) for i, m in ipairs(MONS) do if m.name == name then table.remove(MONS, i) break end end end
function fire(e, m) for _, f in ipairs(ON[e] or {}) do f(m) end end
hl = {
    get_monitors = function(o) assert(o.all); return MONS end,
    on = function(e, f) ON[e] = ON[e] or {}; table.insert(ON[e], f) end,
    -- (one switch can be a lid and a tablet's: both binds run)
    bind = function(k, f, o)
        local b = BINDS[k]
        BINDS[k] = { f = b and function() b.f(); f() end or f, o = o }
    end,
    exec_cmd = function(c) table.insert(RAN, c) end,
    dispatch = function() end,
    dsp = { event = function(s) table.insert(EVENTS, s) end, dpms = function(o) table.insert(DPMS, o) end },
    monitor = function(s)
        table.insert(SPECS, s)
        local m = find((s.output:gsub("^desc:Panel$", "eDP-1")))
        if m then m.enabled = not s.disabled end
    end,
}
dofile(root .. '/hypr/tessera/displays.lua')
PANEL = { output = "desc:Panel", mode = "1920x1200@60", position = "0x0", scale = 1.25 }
'''

CASES = {
    "docked: off as the lid closes, back as it opens (no shell)": r'''
mon("eDP-1", true); mon("DP-1", true)
assert(TESSERA_LID_CLOSE("eDP-1", PANEL) == true)
assert(not find("eDP-1").enabled and find("DP-1").enabled)
local b = BINDS["switch:off:Lid Switch"]
assert(b.o.locked, "works on the lock screen")
b.f()
assert(find("eDP-1").enabled)
assert(SPECS[#SPECS].scale == 1.25 and SPECS[#SPECS].mode == "1920x1200@60", "as it was")
fire("monitor.added", find("eDP-1"))
assert(DPMS[1].monitor == "eDP-1" and DPMS[1].action == "enable")
assert(TESSERA_LID_OPEN() == false, "once")
''',
    "the only display never goes": r'''
mon("eDP-1", true); mon("DP-1", false); mon("FALLBACK", true); mon("HEADLESS-2", true)
assert(TESSERA_LID_CLOSE("eDP-1", PANEL) == false)
assert(find("eDP-1").enabled and #SPECS == 0)
''',
    "the other display blinks off, the shell gone": r'''
mon("eDP-1", true); mon("DP-1", true)
TESSERA_LID_CLOSE("eDP-1", PANEL)
local gone = find("DP-1"); drop("DP-1")
fire("monitor.removed", gone)
assert(find("eDP-1").enabled and SPECS[#SPECS].output == "desc:Panel")
assert(RAN[1]:find("reload"), "a second way, should the first not take")
''',
    "a login with the only display saved off": r'''
mon("eDP-1", false)
fire("monitor.added", mon("FALLBACK", true))
assert(find("eDP-1").enabled)
''',
    "one saved off beside another stays off": r'''
mon("eDP-1", false); mon("DP-1", true)
fire("hyprland.start"); fire("monitor.added", find("DP-1")); fire("monitor.removed", { name = "DP-2" })
assert(not find("eDP-1").enabled and #SPECS == 0)
''',
    "nothing connected": r'''
fire("monitor.removed", { name = "DP-1" })
assert(#SPECS == 0 and #RAN == 0)
''',
}

# Hyprland 0.56: only the displays that are on are listed, without `enabled`
OLD = STUB.replace("hl = {", "hl = {\n    version = function() return '0.56.2' end,", 1).replace(
    "get_monitors = function(o) assert(o.all); return MONS end",
    "get_monitors = function(o) local l = {}; for _, m in ipairs(MONS) do if m.enabled then l[#l + 1] = { name = m.name } end end; return l end")
OLD_CASES = {
    "a login changes nothing": r'''
mon("eDP-1", true); mon("DP-1", true)
fire("hyprland.start"); fire("monitor.removed", { name = "DP-2" })
assert(#SPECS == 0 and #RAN == 0, "its saved settings stay")
''',
    "the lid": r'''
mon("eDP-1", true); mon("DP-1", true)
assert(TESSERA_LID_CLOSE("eDP-1", PANEL) == true)
drop("DP-1"); os.remove(SYS .. "/class/drm/card0-DP-1/status")
fire("monitor.removed", { name = "DP-1" })
assert(find("eDP-1").enabled, "back when the other goes")
''',
    "the only display saved off": r'''
mon("eDP-1", false)
os.remove(SYS .. "/class/drm/card0-DP-1/status")
fire("monitor.added", mon("FALLBACK", true))
assert(find("eDP-1").enabled)
''',
}


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class Displays(unittest.TestCase):
    def test_cases(self):
        for name, body in CASES.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as d:
                p = Path(d) / "t.lua"
                p.write_text(STUB + body)
                r = subprocess.run(["lua", str(p), str(ROOT)], capture_output=True, text=True, timeout=30)
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_hyprland_056(self):
        import os
        for name, body in OLD_CASES.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as d:
                for c, s in (("card0-eDP-1", "connected"), ("card0-DP-1", "connected"), ("card0-HDMI-A-1", "disconnected")):
                    (Path(d) / "class/drm" / c).mkdir(parents=True)
                    (Path(d) / "class/drm" / c / "status").write_text(s + "\n")
                p = Path(d) / "t.lua"
                p.write_text(f"SYS = '{d}'\n" + OLD + body)
                r = subprocess.run(["lua", str(p), str(ROOT)], capture_output=True, text=True, timeout=30, env=dict(os.environ, TESSERA_SYSFS=d))
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_lid_switch_of_any_name(self):
        # (jacks and a tablet switch have switches too, and are no lid)
        devices = "".join(f'I: Bus=0019\nN: Name="{n}"\nB: EV=21\nB: SW={sw}\n\n' for n, sw in (
            ("gpio-keys", "3"), ("Codec Headphone", "4"), ("HDMI/DP,pcm=3", "140"), ("Tablet Mode Switch", "2"), ("cros_ec_buttons", "1")))
        body = '''
local n = 0
for _ in pairs(BINDS) do n = n + 1 end
assert(n == 6 and BINDS["switch:off:Lid Switch"] and BINDS["switch:off:gpio-keys"] and BINDS["switch:off:cros_ec_buttons"].o.locked)
mon("eDP-1", true); mon("DP-1", true)
assert(not BINDS["switch:on:Lid Switch"] and not BINDS["switch:on:cros_ec_buttons"], "no tablet")
TESSERA_LID_CLOSE("eDP-1", PANEL)
BINDS["switch:off:gpio-keys"].f()
assert(find("eDP-1").enabled)
-- folded into a tablet: the shell hears it, nothing else happens (30 Dec)
local specs = #SPECS
EVENTS = {}
assert(BINDS["switch:on:Tablet Mode Switch"].o.locked, "on the lock screen too")
BINDS["switch:on:Tablet Mode Switch"].f(); BINDS["switch:off:Tablet Mode Switch"].f()
assert(table.concat(EVENTS, " ") == "tessera-tablet,1 tessera-tablet,0" and #SPECS == specs)
'''
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "proc/bus/input").mkdir(parents=True)
            (Path(d) / "proc/bus/input/devices").write_text(devices)
            p = Path(d) / "t.lua"
            p.write_text(STUB + body)
            r = subprocess.run(["lua", str(p), str(ROOT)], capture_output=True, text=True, timeout=30, env=dict(os.environ, TESSERA_SYSTEM_ROOT=d))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_loaded_after_the_saved_displays(self):
        for f in ("hypr/hyprland.lua", "sandbox/hypr/tty.lua"):
            t = (ROOT / f).read_text()
            self.assertLess(t.index("/monitors.lua\")"), t.index("/tessera/displays.lua\")"), f)


if __name__ == "__main__":
    unittest.main()
