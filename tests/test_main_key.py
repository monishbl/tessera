"""Another main key than Super, Alt and Super swapped (hypr/tessera/main-key.lua):
what's bound, the keyboard options beside your own, and a trial that ends by itself."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
STUB = r'''
TESSERA_HYPR_DIR = arg[1] .. "/hypr/tessera"
TESSERA_USER_DIR = arg[2]
TESSERA_RUNTIME_DIR = arg[3]
local yours = arg[4] or ""
local function dsp(name) return setmetatable({}, {__index=function(_, k) return dsp(name=='' and k or name .. '.' .. k) end, __call=function(_, ...) return {kind=name,args={...}} end}) end
timers, handlers, sent = {}, {}, {}
hl = { dsp = dsp(''),
  bind = function(keys, action, opts) print("bind", keys, type(action)=="table" and action.kind=="global" and action.args[1] or "", opts and opts.description or "", opts and opts.non_consuming and "through" or "", opts and opts.release and "release" or "") end,
  timer = function(f, o) timers[#timers+1] = f; print("timer", o.timeout) end,
  on = function(name, f) handlers[name] = f end,
  exec_cmd = function(c) print("exec", c) end,
  dispatch = function(d) print("dispatch", d.args[1]) end,
  get_config = function(k) assert(k == "input:kb_options"); return yours end,
  config = function(c) yours = c.input.kb_options; print("options", yours) end }
dofile(arg[1] .. "/hypr/tessera/keybinds.lua")
print("--")
if TESSERA_MAIN_KEY_APPLY then TESSERA_MAIN_KEY_APPLY() end
assert(#timers == 0) -- (a timer made while the config is first read crashes Hyprland, at every login)
if handlers["hyprland.start"] then handlers["hyprland.start"]() end
for _, f in ipairs(timers) do f() end
local h = handlers["input.keyboard.key"]
if h then print("keys"); h(64, 0, 1); h(41, 0, 1); h(41, 0, 0); h(64, 0, 0); h(38, 0, 1); h(133, 0, 1); h(41, 0, 1) end
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class MainKeyTests(unittest.TestCase):
    def run_lua(self, keyboard=None, trial=None, yours="", binds=None, mod=None):
        with tempfile.TemporaryDirectory() as d:
            user, run = Path(d, "user"), Path(d, "run")
            user.mkdir(), run.mkdir()
            if keyboard is not None:
                (user / "config.json").write_text(json.dumps({"keyboard": keyboard}))
            if binds is not None:
                (user / "keybinds.json").write_text(json.dumps(binds))
            if trial is not None:
                (run / "tessera-main-key-try.json").write_text(trial if isinstance(trial, str) else json.dumps(trial))
            script = Path(d, "t.lua")
            script.write_text((f'TESSERA_MOD = "{mod}"\n' if mod else "") + STUB)
            r = subprocess.run(["lua", str(script), str(ROOT), str(user), str(run), yours], capture_output=True, text=True, timeout=30,
                               env={**os.environ, "XDG_CONFIG_HOME": d})
            self.assertEqual(r.returncode, 0, r.stderr)
            self.err = r.stderr
            if not mod:
                self.assertNotIn("is already", r.stderr)  # (no two shortcuts share keys)
            before, after = r.stdout.split("--\n")
            self.after = [l for l in after.splitlines() if not l.startswith("timer\t")]
            # (the tour's keys are bound in no fixed order)
            return sorted(x.split("\t")[1:] for x in before.splitlines() if x.startswith("bind\t"))

    def keys_of(self, binds, text):
        return [b[0] for b in binds if b[2].endswith(text)]

    def test_super_is_as_it_always_was(self):
        plain = self.run_lua()
        self.assertEqual(self.after, [])
        self.assertIn("SUPER + Space", [b[0] for b in plain])
        for same in ({}, {"mainKey": "super"}, {"mainKey": "nonsense"}, {"mainKey": 3, "swapAltSuper": "yes"}, []):
            self.assertEqual(self.run_lua(same), plain)
            self.assertEqual(self.after, [])

    def test_alt(self):
        norm_of = lambda keys: frozenset(keys.replace(" ", "").upper().split("+"))
        plain = [(b[2], norm_of(b[0])) for b in self.run_lua() if b[2]]
        binds = self.run_lua({"mainKey": "alt"})
        alt = [(b[2], norm_of(b[0])) for b in binds if b[2]]
        self.assertEqual(sorted(x[0] for x in plain), sorted(x[0] for x in alt))  # (every shortcut is there)
        for label, norm in plain:
            if "SUPER" in norm and "ALT" not in norm and norm - {"SUPER"} not in ({"TAB"}, {"SHIFT", "TAB"}, {"CTRL", "T"}):
                want = {("ALT" if k == "SUPER" else k) for k in norm}
                self.assertIn((label, want), alt)
        # window switching, closing, a terminal and power stay on Alt
        for end, keys in (("Switch windows", "ALT + Tab"), ("Close (alternative)", "ALT + F4"), ("Power options", "CTRL + ALT + Delete"),
                          ("(finish when Alt is let go)", "ALT + Alt_L")):
            self.assertEqual(self.keys_of(binds, end), [keys])
        self.assertIn("CTRL + ALT + T", self.keys_of(binds, "Terminal (alternative)"))
        # the tap: apps still get Alt itself, and Alt with any other key isn't one
        tap = [b for b in binds if b[1] in ("tessera:superTap", "tessera:superTapRelease") and b[0] == "Alt_L"]
        self.assertEqual(len(tap), 2)
        self.assertTrue(all(b[3] == "through" for b in tap))
        self.assertEqual(self.after, ["keys"] + ["dispatch\ttessera:superTapCancel"] * 2)

    def test_your_own_shortcuts_follow_and_never_clash(self):
        own = {"keybinds": {}, "shortcuts": [{"id": "u1", "keys": "$MOD + F9", "label": "Mine", "action": {"exec": "true"}},
                                             {"id": "u2", "keys": "SUPER + SHIFT + F9", "label": "Two", "action": {"exec": "true"}},
                                             {"id": "u3", "keys": "ALT + F9", "label": "Three", "action": {"exec": "true"}}]}
        binds = self.run_lua({"mainKey": "alt"}, binds=own)
        self.assertEqual([self.keys_of(binds, x) for x in ("Mine", "Two", "Three")], [["ALT + F9"], ["ALT + SHIFT + F9"], ["SUPER + F9"]])

    def test_caps_lock_and_swapping(self):
        plain = self.run_lua()
        self.assertEqual(self.run_lua({"mainKey": "caps"}), plain)
        self.assertEqual(self.after, ["options\tcaps:super"])
        self.run_lua({"swapAltSuper": True}, yours="grp:alt_shift_toggle, compose:ralt")
        self.assertEqual(self.after, ["options\tgrp:alt_shift_toggle,compose:ralt,altwin:swap_lalt_lwin"])
        self.run_lua({"mainKey": "caps", "swapAltSuper": True}, yours="[[EMPTY]]")
        self.assertEqual(self.after, ["options\tcaps:super,altwin:swap_lalt_lwin"])
        # yours move the same keys: left as they are
        self.run_lua({"mainKey": "caps", "swapAltSuper": True}, yours="ctrl:nocaps,altwin:swap_alt_win")
        self.assertEqual(self.after, [])
        self.run_lua({"mainKey": "caps"}, yours="caps:super")
        self.assertEqual(self.after, [])

    def test_a_trial_ends_by_itself(self):
        now = int(time.time())
        binds = self.run_lua({}, trial={"mainKey": "alt", "swapAltSuper": False, "until": now + 25})
        self.assertIn("ALT + Space", [b[0] for b in binds])
        self.assertIn("exec\thyprctl reload config-only", self.after)
        plain = self.run_lua()
        for over in ({"mainKey": "alt", "until": now - 1}, {"mainKey": "alt", "until": now + 4000}, {"mainKey": "alt"}, "{broken", "[]"):
            self.assertEqual(self.run_lua({}, trial=over), plain)

    def test_the_sandbox_keeps_its_own(self):
        plain = self.run_lua(mod="ALT")
        self.assertEqual(self.run_lua({"mainKey": "alt"}, mod="ALT"), plain)

    def test_hyprland_lua_applies_after_custom(self):
        text = (ROOT / "hypr/hyprland.lua").read_text()
        self.assertGreater(text.index("pcall(TESSERA_MAIN_KEY_APPLY)"), text.rindex("custom"))

    def test_the_login_screen_never_reads_it(self):
        text = (ROOT / "hypr/greeter.lua").read_text()
        for name in ("main-key", "keybinds", "custom.lua", "hyprland.lua"):
            self.assertNotIn(name, text)


class NameTests(unittest.TestCase):
    def test_the_keys_that_start_the_shell_again(self):
        spec = importlib.util.spec_from_file_location("main_key", ROOT / "shell/assets/scripts/main_key.py")
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        k = lambda **kw: m.restart_keys({"keyboard": kw})
        self.assertEqual([m.restart_keys({}), m.restart_keys([]), k(mainKey="alt"), k(swapAltSuper=True), k(mainKey="alt", swapAltSuper=True), k(mainKey="caps", swapAltSuper=True)],
                         ["Super+Ctrl+Escape", "Super+Ctrl+Escape", "Alt+Ctrl+Escape", "Alt+Ctrl+Escape", "Super+Ctrl+Escape", "Caps Lock+Ctrl+Escape"])


if __name__ == "__main__":
    unittest.main()
