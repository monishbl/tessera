"""One display always on, without the shell (hypr/tessera/displays.lua, 24
Dec): plain Lua with a stub `hl` holding a few displays."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
local root = arg[1]
MONS, ON, BINDS, SPECS, RAN, DPMS = {}, {}, {}, {}, {}, {}
function mon(name, on) local m = { name = name, enabled = on }; table.insert(MONS, m); return m end
function find(name) for _, m in ipairs(MONS) do if m.name == name then return m end end end
function drop(name) for i, m in ipairs(MONS) do if m.name == name then table.remove(MONS, i) break end end end
function fire(e, m) for _, f in ipairs(ON[e] or {}) do f(m) end end
hl = {
    get_monitors = function(o) assert(o.all); return MONS end,
    on = function(e, f) ON[e] = ON[e] or {}; table.insert(ON[e], f) end,
    bind = function(k, f, o) BINDS[k] = { f = f, o = o } end,
    exec_cmd = function(c) table.insert(RAN, c) end,
    dispatch = function() end,
    dsp = { dpms = function(o) table.insert(DPMS, o) end },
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


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class Displays(unittest.TestCase):
    def test_cases(self):
        for name, body in CASES.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as d:
                p = Path(d) / "t.lua"
                p.write_text(STUB + body)
                r = subprocess.run(["lua", str(p), str(ROOT)], capture_output=True, text=True, timeout=30)
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_loaded_after_the_saved_displays(self):
        for f in ("hypr/hyprland.lua", "sandbox/hypr/tty.lua"):
            t = (ROOT / f).read_text()
            self.assertLess(t.index("/monitors.lua\")"), t.index("/tessera/displays.lua\")"), f)


if __name__ == "__main__":
    unittest.main()
