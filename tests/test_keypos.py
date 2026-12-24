"""Default shortcuts by the key's place (24 Dec): keypos.lua gives code:N for
the keys a layout hasn't got unshifted (AZERTY's digits, a Russian layout's
letters), nothing at all on a US keyboard, and gives way to your own keys.
Plain Lua, no compositor."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
KEYBINDS = ROOT / "hypr/tessera/keybinds.lua"


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class KeyPlaces(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.d = Path(t.name)
        for p in ("cfg/hypr/tessera", "user"):
            (self.d / p).mkdir(parents=True)

    def layout(self, code, variant="", file="cfg/hypr/tessera/keyboard.lua"):
        (self.d / file).write_text(f'-- kb_layout = "xx"\nhl.config({{ input = {{ kb_layout = "{code}", kb_variant = "{variant}" }} }})\n')

    def keys(self, *keys, taken=()):
        """What each is bound as (None: this layout needs nothing)"""
        t = "{" + ",".join(f'["{k}"]="x"' for k in taken) + "}"
        code = (f"local f = loadfile('{ROOT}/hypr/tessera/keypos.lua')('{self.d}/none', '{self.d}/cfg', '{self.d}/user')\n"
                f"if not f then print('nothing') return end\nfor _, k in ipairs(arg) do print(f(k, {t})) end")
        (self.d / "t.lua").write_text(code)
        r = subprocess.run(["lua", str(self.d / "t.lua"), *keys], capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        out = r.stdout.splitlines()
        return None if out == ["nothing"] else out

    def test_a_us_keyboard_is_left_alone(self):
        self.assertIsNone(self.keys("SUPER + 1"))
        self.layout("us")
        self.assertIsNone(self.keys("SUPER + 1"))
        # (only the first layout counts: Hyprland reads shortcuts with it)
        self.layout("us,fr")
        self.assertIsNone(self.keys("SUPER + 1"))

    def test_azerty(self):
        self.layout("fr")
        self.assertEqual(self.keys("SUPER + 1", "SUPER + SHIFT + ALT + 0", "SUPER + Slash", "SUPER + Q", "SUPER + Comma", "Print", "SUPER + mouse:272"),
                         ["SUPER + code:10", "SUPER + SHIFT + ALT + code:19", "SUPER + code:61", "SUPER + Q", "SUPER + Comma", "Print", "SUPER + mouse:272"])
        # (its apostrophe is on the 4 key, which is Super+4's)
        self.assertEqual(self.keys("SUPER + Apostrophe", "SUPER + 4"), ["SUPER + code:48", "SUPER + code:13"])

    def test_a_layout_without_latin_letters(self):
        self.layout("ru,us")
        self.assertEqual(self.keys("SUPER + C", "SUPER + 1", "SUPER + Return"), ["SUPER + code:54", "SUPER + 1", "SUPER + Return"])

    def test_your_own_keys_win(self):
        self.layout("fr")
        self.assertEqual(self.keys("SUPER + 1", taken=["AMPERSAND+SUPER"]), ["SUPER + ampersand"])
        self.assertEqual(self.keys("SUPER + 1", taken=["1+SUPER"]), ["SUPER + 1"])

    def test_the_last_file_that_sets_a_layout(self):
        self.layout("us")
        self.layout("fr", file="user/keyboard-layouts.lua")
        self.assertEqual(self.keys("SUPER + 1"), ["SUPER + code:10"])
        (self.d / "cfg/hypr/custom.lua").write_text('hl.config({\n  input = {\n    kb_layout = "us", -- mine\n  }\n})\n')
        self.assertIsNone(self.keys("SUPER + 1"))

    @unittest.skipUnless("keypos.lua" in KEYBINDS.read_text(), "keybinds.lua doesn't ask keypos.lua yet")
    def test_keybinds_lua_binds_them(self):
        self.layout("fr")
        (self.d / "user/keybinds.json").write_text('{"keybinds": {"ws-2": {"keys": "$MOD + 2"}}, "shortcuts": []}')
        (self.d / "k.lua").write_text(f"""
TESSERA_HYPR_DIR, TESSERA_USER_DIR, TESSERA_RUNTIME_DIR = '{ROOT}/hypr/tessera', '{self.d}/user', '{self.d}'
local any = setmetatable({{}}, {{ __index = function(t) return t end, __call = function() return {{}} end }})
hl = setmetatable({{ dsp = any, bind = function(k, _, o) if o and o.description then print(k .. '|' .. o.description) end end }}, {{ __index = function() return function() end end }})
dofile('{KEYBINDS}')""")
        r = subprocess.run(["lua", str(self.d / "k.lua")], capture_output=True, text=True, timeout=30, env=dict(os.environ, TESSERA_STANDALONE="0", XDG_CONFIG_HOME=str(self.d / "cfg")))
        self.assertEqual(r.returncode, 0, r.stderr)
        bound = {d: k for k, d in (line.split("|", 1) for line in r.stdout.splitlines())}
        self.assertEqual(bound["Workspace: Go to space 1"], "SUPER + code:10")
        self.assertEqual(bound["Window: Close"], "SUPER + Q")
        self.assertEqual(len(set(bound.values())), len(bound))


if __name__ == "__main__":
    unittest.main()
