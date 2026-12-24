"""The pointer's size at login (hypr/tessera/cursor.lua, 24 Dec): what
Settings → Accessibility saved, 24 without it."""
from pathlib import Path
import json
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = r'''
TESSERA_USER_DIR = arg[2]
local env = {}
hl = { env = function(k, v) env[k] = v end, exec_cmd = function() end }
dofile(arg[1] .. "/hypr/tessera/cursor.lua")
print(env.XCURSOR_SIZE, env.HYPRCURSOR_SIZE)
'''


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class CursorSize(unittest.TestCase):
    def size(self, cfg):
        with tempfile.TemporaryDirectory() as d:
            if cfg is not None:
                (Path(d) / "config.json").write_text(json.dumps(cfg, indent=4))
            (Path(d) / "t.lua").write_text(SCRIPT)
            r = subprocess.run(["lua", d + "/t.lua", str(ROOT), d], capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stderr)
            return r.stdout.split()

    def test_sizes(self):
        self.assertEqual(self.size(None), ["24", "24"])
        self.assertEqual(self.size({"appearance": {"cursor": "bibata"}}), ["24", "24"])
        self.assertEqual(self.size({"appearance": {"cursor": "bibata", "cursorSize": 48}}), ["48", "48"])
        self.assertEqual(self.size({"appearance": {"cursorSize": 900}}), ["96", "96"])


if __name__ == "__main__":
    unittest.main()
