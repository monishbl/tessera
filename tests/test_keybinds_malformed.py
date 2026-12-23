"""A wrong-typed entry in ~/.config/tessera/keybinds.json is skipped and the
rest of the Hyprland config still loads (the shell is started after the
keybinds; audit #314). Plain Lua with a stub `hl`; no compositor."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
local root, userDir = arg[1], arg[2]
TESSERA_MOD = 'SUPER'
TESSERA_HYPR_DIR = root .. '/hypr/tessera'
TESSERA_USER_DIR = userDir
TESSERA_RUNTIME_DIR = userDir -- (the failed-binds file lands here, not in the session's)
BINDS, GESTURES = {}, {}
local any = setmetatable({}, { __index = function(t, k) return function(...) return { kind = k, args = { ... } } end end })
hl = setmetatable({
    dsp = setmetatable({ window = any }, getmetatable(any)),
    bind = function(keys, action, opts)
        if keys:find('Nosuchkey') then error('invalid key') end
        table.insert(BINDS, keys)
    end,
    gesture = function(g) table.insert(GESTURES, g.direction) end,
}, { __index = function() return function() end end })
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class Malformed(unittest.TestCase):
    def run_lua(self, user, tail):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "keybinds.json").write_text(json.dumps(user) if not isinstance(user, str) else user)
            p = Path(d) / "t.lua"
            p.write_text(STUB + tail)
            r = subprocess.run(["lua", str(p), str(ROOT), d], capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            return r

    def test_bad_entries_are_skipped_and_the_rest_bound(self):
        tail = r'''
dofile(root .. '/hypr/tessera/keybinds.lua')
dofile(root .. '/hypr/tessera/gestures.lua')
assert(#BINDS > 100, 'default binds missing: ' .. #BINDS)
assert(#GESTURES >= 5, 'default gestures missing: ' .. #GESTURES)
'''
        for user in (
            {"keybinds": {"lock": {"keys": 5}, "close": True, "terminal": {"keys": "$MOD + T", "disabled": 3}},
             "shortcuts": [{"id": "a", "keys": "$MOD + F9", "action": {"exec": 1}},
                           {"id": "b", "keys": "$MOD + F8", "action": {"dsp": 2}},
                           {"id": "c", "keys": True, "action": {"exec": "true"}},
                           {"id": "d", "keys": "$MOD + F7", "label": {}, "action": {"exec": "true"}}, 7],
             "gestures": {"changes": {"move": 5, "fullscreen": {"fingers": "x"}}, "custom": [3, {"action": {}}]}},
            {"keybinds": 3, "shortcuts": "x", "gestures": "y"},
            {"gestures": {"changes": 1, "custom": "z"}},
            "[1, 2]",
            "not json",
        ):
            self.run_lua(user, tail)

    def test_the_close_shortcut_finds_our_layers_by_hyprlands_field(self):
        # (Hyprland 0.57's hl.get_layers gives keyboard_interactivity; the
        # check read l.interactivity, always nil, so Super+Q closed the app
        # under Control Center, the editor, Search… every time; 1 Dec)
        tail = r'''
dofile(root .. '/hypr/tessera/keybinds.lua')
local function with(layers) hl.get_layers = function() return layers end; return TESSERA_OVERLAY_HAS_KEYS() end
assert(with({}) == false, 'nothing mapped')
assert(with({ { mapped = true, keyboard_interactivity = 1, namespace = 'tessera-spotlight' } }) == true, 'exclusive')
assert(with({ { mapped = true, keyboard_interactivity = 2, namespace = 'tessera-controlcenter' } }) == true, 'on demand')
assert(with({ { mapped = true, keyboard_interactivity = 0, namespace = 'tessera-bar' } }) == false, 'no keyboard')
assert(with({ { mapped = false, keyboard_interactivity = 1, namespace = 'tessera-spotlight' } }) == false, 'unmapped')
assert(with({ { mapped = true, keyboard_interactivity = 1, namespace = 'rofi' } }) == false, 'not ours')
'''
        self.run_lua({}, tail)

    def test_one_press_closes_once(self):
        # (Hyprland runs a function bind again at key-up when it dispatched
        # a global shortcut itself: with a panel in front, the second call
        # closed the app under it; 1 Dec. So it's sent from a timer; 24 Dec)
        tail = r'''
local timers, sent = {}, {}
dofile(root .. '/hypr/tessera/keybinds.lua')
hl.timer = function(cb, opts) timers[#timers + 1] = cb; return {} end
hl.dispatch = function(d) sent[#sent + 1] = d end
local open = true
hl.get_layers = function() return open and { { mapped = true, keyboard_interactivity = 2, namespace = 'tessera:controlcenter' } } or {} end
TESSERA_CLOSE()
assert(#sent == 0 and #timers == 1, 'nothing dispatched from inside the bind')
timers[1]()
assert(#sent == 1 and sent[1].kind == 'global', 'dismissed the panel')
open = false
TESSERA_CLOSE() -- (a new press, nothing in front: the window)
assert(#sent == 2 and sent[2].kind ~= 'global', 'next press closes the window')
'''
        self.run_lua({}, tail)

    def test_refused_binds_are_written_for_settings(self):
        # (audit #904: a key Hyprland can't bind is named in the runtime
        # file Settings reads; the file is written again, empty, once fixed)
        tail = r'''
dofile(root .. '/hypr/tessera/keybinds.lua')
local f = assert(io.open(userDir .. '/tessera-keybinds-failed.json'))
local t = f:read('*a')
f:close()
assert(t == EXPECT, t)
'''
        self.run_lua({"shortcuts": [{"id": "typo", "keys": "$MOD + Nosuchkey", "action": {"exec": "true"}},
                                    {"id": "fine", "keys": "$MOD + F9", "action": {"exec": "true"}}]},
                     'EXPECT = \'{"failed": ["typo"]}\\n\'\n' + tail)
        self.run_lua({}, 'EXPECT = \'{"failed": []}\\n\'\n' + tail)

    def test_hyprland_lua_loads_keybinds_then_starts_the_shell(self):
        # (the real hyprland.lua with dofile recorded: keybinds and gestures
        # by their real paths, each protected, and execs.lua after them)
        tail = r'''
local seen = {}
local real = dofile
dofile = function(p)
    table.insert(seen, p)
    if p:match('/keybinds%.lua$') then error('boom') end
    return nil
end
local home = os.getenv('HOME')
real(root .. '/hypr/hyprland.lua')
local cfg = (os.getenv('XDG_CONFIG_HOME') ~= nil and os.getenv('XDG_CONFIG_HOME') ~= '') and os.getenv('XDG_CONFIG_HOME') or (home .. '/.config')
local want = { cfg .. '/hypr/tessera/keybinds.lua', cfg .. '/hypr/tessera/gestures.lua', cfg .. '/hypr/tessera/execs.lua' }
local at = {}
for i, p in ipairs(seen) do at[p] = i end
for _, w in ipairs(want) do assert(at[w], 'not loaded: ' .. w) end
assert(at[want[1]] < at[want[3]] and at[want[2]] < at[want[3]])
'''
        self.run_lua({}, tail)


if __name__ == "__main__":
    unittest.main()
