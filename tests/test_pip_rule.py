"""Picture in Picture windows are known by the browser's own words for them, in
every language it speaks (rules.lua, 24 Dec: only the English title floated).
Plain Lua with a stub `hl` that prints the rule; the titles below are
Chromium's (IDS_PICTURE_IN_PICTURE_TITLE_TEXT) as shipped, and Firefox's."""
from pathlib import Path
import re
import shutil
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]
STUB = r"""
hl = setmetatable({
    window_rule = function(r) if r.pin == true and r.keep_aspect_ratio then io.write(r.match.title) end end,
}, { __index = function() return function() end end })
dofile(arg[1])
"""


@unittest.skipUnless(shutil.which("lua"), "requires Lua")
class PipRule(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        r = subprocess.run(["lua", "-", str(ROOT / "hypr/tessera/rules.lua")], input=STUB, capture_output=True, text=True, timeout=20)
        assert r.returncode == 0, r.stderr
        cls.rule = re.compile(r.stdout)

    def test_every_languages_title(self):
        for t in ("Picture in picture", "Picture-in-picture", "Picture-in-Picture", "Bild im Bild", "Bild-im-Bild", "Imagen en imagen",
                  "Mode\u00a0PIP (Picture-in-Picture)", "Obraz w\u00a0obrazie", "Obraz v\u00a0obraze", "Картинка в картинке",
                  "ピクチャー イン ピクチャー", "ピクチャーインピクチャー", "画中画", "子母畫面", "PIP 모드", "Ecrã no ecrã",
                  "نافذة ضمن النافذة", "Incrustation vidéo"):
            self.assertTrue(self.rule.fullmatch(t), t)

    def test_other_windows_stay_as_they_are(self):
        for t in ("", "Picture", "Picture in Picture - Wikipedia — Firefox", "Bild", "PIP", "How to use picture-in-picture"):
            self.assertFalse(self.rule.search(t), t)


if __name__ == "__main__":
    unittest.main()
