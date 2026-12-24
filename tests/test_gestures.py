"""Touchpad gestures (hypr/tessera/gestures.lua): panels follow the fingers
from the menu bar, everything else runs as it's set. Plain Lua with a stub
`hl`; no compositor."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

STUB = r'''
local root, userDir = arg[1], arg[2]
TESSERA_HYPR_DIR = root .. '/hypr/tessera'
TESSERA_USER_DIR = userDir
TESSERA_UI_STANDALONE = true
G, SENT, CONFIG = {}, {}, nil
POINTER = { x = 1920 + 500, y = 600 }
LAYERS = { { mapped = true, namespace = 'tessera:bar', w = 1280, keyboard_interactivity = 0, monitor = { name = 'DP-2' } } }
OLD = false
hl = {
    version = function() return OLD and '0.55.4' or '0.57.2' end,
    dsp = {
        global = function(n) return 'global ' .. n end,
        event = function(t) return 'event ' .. t end,
    },
    dispatch = function(d) table.insert(SENT, d) end,
    gesture = function(g)
        -- (an older one shows its error on screen, pcall or not: never asked)
        if OLD and type(g.action) == 'table' then print('asked an older Hyprland'); os.exit(1) end
        G[g.fingers .. ' ' .. g.direction] = g.action
    end,
    -- (a scaled screen, right of another: its width is not the bar's)
    get_monitor_at_cursor = function() return { name = 'DP-2', x = 1920, y = 0, width = 1920, height = 1200, scale = 1.5 } end,
    get_cursor_pos = function() return POINTER end,
    get_layers = function() return LAYERS end,
    config = function(c) CONFIG = c end,
}
function swipe(a, dy, cancelled)
    SENT = {}
    if type(a) == 'function' then a() return end
    a.start({ phase = 'start' })
    for _ = 1, 2 do a.update({ phase = 'update', delta = { x = 0, y = dy / 2 } }) end
    a.finish({ phase = 'end', cancelled = cancelled })
end
function same(want)
    local got = table.concat(SENT, ' | ')
    assert(got == want, 'got: ' .. got .. '\nwant: ' .. want)
end
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class Gestures(unittest.TestCase):
    def run_lua(self, tail, user=None):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "keybinds.json").write_text(json.dumps(user or {}))
            p = Path(d) / "t.lua"
            p.write_text(STUB + tail)
            r = subprocess.run(["lua", str(p), str(ROOT), d], capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    LOAD = "dofile(root .. '/hypr/tessera/gestures.lua')\n"

    def test_a_swipe_down_from_the_bars_right_end_pulls_the_panel(self):
        self.run_lua(self.LOAD + r'''
POINTER = { x = 1920 + 1100, y = 10 }
swipe(G['4 down'], 120)
same('event tessera:pull begin bar open 1100.0 1280.0 DP-2 | event tessera:pull by 60.0 | event tessera:pull by 120.0 | event tessera:pull end 0')
swipe(G['4 down'], 120, true)
assert(SENT[#SENT] == 'event tessera:pull end 1')
''')

    def test_elsewhere_the_gesture_does_what_it_is_set_to(self):
        self.run_lua(self.LOAD + r'''
swipe(G['4 down'], 120)
same('global tessera:overview')
swipe(G['4 up'], -120)
same('global tessera:overview')
-- the island and the menus
POINTER = { x = 1920 + 640, y = 10 }
swipe(G['4 down'], 120)
same('global tessera:overview')
-- taken back: nothing runs
swipe(G['4 down'], 5, true)
same('')
-- no bar on this screen
LAYERS = {}
POINTER = { x = 1920 + 1100, y = 10 }
swipe(G['4 down'], 120)
same('global tessera:overview')
''')

    def test_a_swipe_up_pushes_an_open_panel_back(self):
        self.run_lua(self.LOAD + r'''
table.insert(LAYERS, { mapped = true, namespace = 'tessera:notification-center', keyboard_interactivity = 2 })
swipe(G['4 up'], -80)
assert(SENT[1] == 'event tessera:pull begin notificationCenter close 500.0 1280.0 DP-2', SENT[1])
assert(SENT[3] == 'event tessera:pull by -80.0')
-- closing already (it gave the keys back), or made ready but not shown
LAYERS[2].keyboard_interactivity = 0
swipe(G['4 up'], -80)
same('global tessera:overview')
''')

    def test_a_panel_set_to_a_swipe_down_follows_it_anywhere(self):
        user = {"gestures": {"custom": [{"id": "cc", "fingers": 3, "direction": "down", "action": {"shell": "controlCenter"}}]}}
        self.run_lua(self.LOAD + r'''
swipe(G['3 down'], 100)
assert(SENT[1] == 'event tessera:pull begin controlCenter open 500.0 1280.0 DP-2', SENT[1])
-- open already: its shortcut, which closes it
table.insert(LAYERS, { mapped = true, namespace = 'tessera:controlcenter', keyboard_interactivity = 2 })
swipe(G['3 down'], 100)
same('global tessera:controlCenter')
''', user)

    def test_an_older_hyprland_or_the_qml_shell_keeps_the_plain_swipe(self):
        for before in ("OLD = true\n", "TESSERA_UI_STANDALONE = false\n"):
            self.run_lua(before + self.LOAD + r'''
assert(type(G['4 down']) == 'function' and type(G['4 up']) == 'function')
POINTER = { x = 1920 + 1100, y = 10 }
swipe(G['4 down'], 120)
same('global tessera:overview')
''')

    def test_hyprland_that_cant_say_where_things_are_runs_the_gesture(self):
        self.run_lua(self.LOAD + r'''
hl.get_cursor_pos = function() error('no') end
hl.get_layers = function() error('no') end
swipe(G['4 down'], 120)
same('global tessera:overview')
''')

    def test_spaces_are_hyprlands_own_swipe(self):
        self.run_lua(self.LOAD + r'''
assert(G['4 horizontal'] == 'workspace')
assert(CONFIG.gestures.workspace_swipe_cancel_ratio == 0.35 and CONFIG.gestures.workspace_swipe_touch == true)
''')


if __name__ == "__main__":
    unittest.main()
