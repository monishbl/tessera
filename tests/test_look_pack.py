"""Share a look (settings-backup.py export --look-only, import): only the
allow-listed look settings and the wallpaper's pictures go in; import checks
every member, key, value and picture, refuses anything else whole, and keeps
a copy of what it replaced for Undo."""
import importlib.util
import io
import json
import os
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent / "shell/assets/scripts"
PNG = b"\x89PNG\r\n\x1a\n" + b"\x00" * 32
JPG = b"\xff\xd8\xff\xe0" + b"\x00" * 32


def load():
    spec = importlib.util.spec_from_file_location("settings_backup_look", SCRIPTS / "settings-backup.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def pack(path, members):
    """A gzipped tar of {name: bytes} (or {name: tarfile.TarInfo} as it is)"""
    with tarfile.open(path, "w:gz") as tar:
        for name, data in members.items():
            if isinstance(data, tarfile.TarInfo):
                tar.addfile(data)
                continue
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return path


class Looks(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.sb = load()
        self.old_home = os.environ.get("HOME")
        self.home = self.root / "home"
        self.home.mkdir()
        os.environ["HOME"] = str(self.home)
        self.shell = self.root / "install/shell"
        (self.shell / "assets/wallpapers").mkdir(parents=True)
        (self.shell / "assets/wallpapers/tahoe-day.jpg").write_bytes(JPG)
        self.config = self.home / ".config/tessera"
        self.config.mkdir(parents=True)
        self.out = self.root / "out"
        self.out.mkdir()
        self.pics = self.root / "pics"

    def tearDown(self):
        if self.old_home is None:
            os.environ.pop("HOME", None)
        else:
            os.environ["HOME"] = self.old_home
        self.tmp.cleanup()

    def write(self, data):
        (self.config / "config.json").write_text(json.dumps(data))

    def read(self):
        return json.loads((self.config / "config.json").read_text())

    def members(self, path):
        with tarfile.open(path, "r:gz") as t:
            return {i.name: t.extractfile(i).read() for i in t}

    def mine(self):
        pic = self.home / "Pictures/sunset.png"
        pic.parent.mkdir(parents=True)
        pic.write_bytes(PNG)
        self.write({
            "appearance": {"look": "glass", "accent": "pink", "glass": "liquid", "glassTint": 0.5, "iconTheme": "Papirus-Dark",
                           "reduceMotion": True, "contrast": "maximum", "clock24": True, "apiKey": "sk-secret"},
            "lock": {"clockFace": "analog", "clockWeight": 500, "previews": True},
            "dock": {"iconSize": 56, "pinned": ["firefox"], "magnification": True},
            "wallpaper": {"path": str(pic), "dynamic": "off", "live": ""},
            "ai": {"openaiKey": "sk-x"},
            "sharing": {"name": "my-laptop"},
        })
        return pic

    def export(self, **kw):
        return self.sb.export_look(str(self.out), str(self.config), **kw)

    def test_export_has_only_the_look(self):
        self.mine()
        f = self.export(name="Pink glass", author="Sam")
        self.assertTrue(f.endswith("Pink glass.tessera-look"))
        m = self.members(f)
        self.assertEqual(set(m), {"look.json", "settings.json", "pictures/0.png"})
        settings = json.loads(m["settings.json"])
        self.assertEqual(settings["appearance"], {"look": "glass", "accent": "pink", "glass": "liquid", "glassTint": 0.5, "iconTheme": "Papirus-Dark"})
        self.assertEqual(settings["lock"], {"clockFace": "analog", "clockWeight": 500})
        self.assertEqual(settings["dock"], {"iconSize": 56, "magnification": True})
        self.assertEqual(settings["wallpaper"], {"dynamic": "off"})
        for gone in ("ai", "sharing", "reduceMotion", "contrast", "clock24", "sk-", "pinned", str(self.home)):
            self.assertNotIn(gone, m["settings.json"].decode() + m["look.json"].decode())
        man = json.loads(m["look.json"])
        self.assertEqual((man["kind"], man["name"], man["author"], man["version"]), ("look", "Pink glass", "Sam", "1"))
        self.assertNotIn("home", man)
        self.assertIn("appearance.accent", man["keys"])
        self.assertEqual(man["wallpapers"], {"path": {"file": "pictures/0.png"}})

    def test_author_is_never_filled_in(self):
        self.mine()
        man = json.loads(self.members(self.export())["look.json"])
        self.assertEqual(man["author"], "")

    def test_import_applies_only_the_look_with_undo(self):
        pic = self.mine()
        f = self.export(name="Pink glass")
        # (another computer: its own settings, a video wallpaper)
        other = self.home / "Pictures/mine.jpg"
        other.write_bytes(JPG)
        before = {"appearance": {"look": "glass", "accent": "blue", "reduceMotion": False, "contrast": "standard"},
                  "dock": {"pinned": ["code"], "iconSize": 48}, "wallpaper": {"path": str(other), "live": "/v.mp4", "dynamic": "off"},
                  "ai": {"openaiKey": "sk-here"}}
        self.write(before)
        pic.unlink()
        out = self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics))
        c = self.read()
        self.assertEqual(c["appearance"]["accent"], "pink")
        self.assertEqual(c["appearance"]["contrast"], "standard")  # (accessibility stays yours)
        self.assertFalse(c["appearance"]["reduceMotion"])
        self.assertEqual(c["dock"], {"pinned": ["code"], "iconSize": 56, "magnification": True})
        self.assertEqual(c["ai"], {"openaiKey": "sk-here"})
        self.assertEqual(c["wallpaper"]["live"], "")  # (the look's picture shows)
        self.assertTrue(c["wallpaper"]["path"].startswith(str(self.pics)) and c["wallpaper"]["path"].endswith(".png"))
        self.assertEqual(Path(c["wallpaper"]["path"]).read_bytes(), PNG)
        self.assertTrue(out["iconTheme"] and out["wallpaper"] and out["applied"] > 5)
        self.assertTrue(Path(out["undo"]).name.startswith("before-look-"))
        # Undo: what was there comes back, the old wallpaper's path too
        self.sb.restore(out["undo"], str(self.config), str(self.shell), undo=False)
        c = self.read()
        self.assertEqual(c["appearance"]["accent"], "blue")
        self.assertEqual(c["wallpaper"]["path"], str(other))
        self.assertEqual(c["dock"]["iconSize"], 48)

    def test_same_picture_not_copied_twice(self):
        self.mine()
        f = self.export()
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False)
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False)
        self.assertEqual(len(os.listdir(self.pics)), 1)

    def test_bundled_picture_goes_by_name(self):
        self.write({"appearance": {"accent": "green"}, "wallpaper": {"dynamic": "appearance", "lightPath": "/x/shell/assets/wallpapers/tahoe-day.jpg", "darkPath": ""}})
        f = self.export()
        m = self.members(f)
        self.assertEqual(json.loads(m["look.json"])["wallpapers"], {"lightPath": {"bundled": "tahoe-day.jpg"}, "darkPath": {"bundled": ""}})
        self.write({})
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False)
        wp = self.read()["wallpaper"]
        self.assertEqual(wp["lightPath"], str(self.shell / "assets/wallpapers/tahoe-day.jpg"))
        self.assertEqual((wp["darkPath"], wp["dynamic"]), ("", "appearance"))

    def test_inspect(self):
        self.mine()
        f = self.export(name="Pink glass", author="Sam")
        s = self.sb.look_summary(self.sb.unpack_look(f))
        self.assertEqual((s["name"], s["author"], s["accent"], s["pictures"]), ("Pink glass", "Sam", "pink", 1))

    # ── Refused ──
    def good(self, settings=None, manifest=None, extra=None):
        man = {"app": "Tessera", "kind": "look", "format": 1, "name": "x", "author": "", "version": "1", "created": "", "keys": [], "wallpapers": {}}
        man.update(manifest or {})
        members = {"look.json": json.dumps(man).encode(), "settings.json": json.dumps(settings if settings is not None else {"appearance": {"accent": "red"}}).encode()}
        members.update(extra or {})
        return str(pack(self.out / "t.tessera-look", members))

    def refused(self, path):
        with self.assertRaises(self.sb.Refused):
            self.sb.unpack_look(path)

    def test_a_good_one_reads(self):
        self.assertEqual(self.sb.unpack_look(self.good())["settings"], {"appearance": {"accent": "red"}})

    def test_keys_outside_the_list(self):
        self.refused(self.good({"appearance": {"accent": "red"}, "ai": {"endpoint": "http://x"}}))
        self.refused(self.good({"appearance": {"reduceMotion": True}}))
        self.refused(self.good({"wallpaper": {"path": "/etc/shadow"}}))
        self.refused(self.good({"appearance": ["accent"]}))

    def test_values_outside_the_list(self):
        self.refused(self.good({"appearance": {"accent": "javascript:"}}))
        self.refused(self.good({"appearance": {"windowRadius": True}}))  # (a bool isn't a number)
        self.refused(self.good({"appearance": {"glassTint": 9}}))
        self.refused(self.good({"appearance": {"iconTheme": "../../etc"}}))
        self.refused(self.good({"wallpaper": {"dynamic": "time"}}))
        nan = self.out / "nan.tessera-look"
        pack(nan, {"look.json": json.dumps({"app": "Tessera", "kind": "look", "format": 1}).encode(), "settings.json": b'{"appearance": {"glassTint": NaN}}'})
        self.refused(str(nan))

    def test_members_outside_the_list(self):
        self.refused(self.good(extra={"../evil.sh": b"x"}))
        self.refused(self.good(extra={"/etc/x": b"x"}))
        self.refused(self.good(extra={"pictures/0.sh": b"x"}))
        self.refused(self.good(extra={"config.json": b"{}"}))
        link = tarfile.TarInfo("pictures/0.png")
        link.type = tarfile.SYMTYPE
        link.linkname = "/etc/passwd"
        self.refused(self.good(extra={"pictures/0.png": link}))
        self.refused(self.good(extra={"pictures/%d.png" % i: PNG for i in range(4)}))

    def test_pictures_checked_by_their_bytes(self):
        self.refused(self.good(extra={"pictures/0.png": b"#!/bin/sh\necho hi\n"}))
        self.refused(self.good(extra={"pictures/0.png": JPG}))  # (its name says png)
        self.refused(self.good(manifest={"wallpapers": {"path": {"file": "pictures/1.png"}}}, extra={"pictures/0.png": PNG}))
        self.refused(self.good(manifest={"wallpapers": {"live": {"file": "pictures/0.png"}}}, extra={"pictures/0.png": PNG}))
        self.refused(self.good(manifest={"wallpapers": {"path": {"bundled": "../../x"}}}))
        self.assertEqual([self.sb.picture_type(d) for d in (PNG, JPG, b"RIFF\0\0\0\0WEBPVP8 ", b"GIF89a")], ["png", "jpg", "webp", None])

    def test_sizes(self):
        self.sb.LOOK_MAX_PICTURE = 16
        self.refused(self.good(extra={"pictures/0.png": PNG}))
        self.sb.LOOK_MAX_FILE = 10
        self.refused(self.good())

    def test_manifest(self):
        self.refused(self.good(manifest={"format": 2}))
        self.refused(self.good(manifest={"kind": "settings"}))
        self.refused(self.good(manifest={"name": "x" * 200}))
        self.refused(self.good(manifest={"author": "a\nb"}))

    def test_a_backup_isnt_a_look_and_back(self):
        self.mine()
        backup = self.sb.export(str(self.out), str(self.config))
        self.refused(backup)
        look = self.export()
        with self.assertRaises(self.sb.Refused):
            self.sb.unpack(look)

    def test_cli(self):
        self.mine()
        import contextlib
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = self.sb.main(["export", str(self.out), "--config", str(self.config), "--look-only", "--name", "Mine"])
        out = json.loads(buf.getvalue())
        self.assertEqual(rc, 0)
        self.assertTrue(out["file"].endswith("Mine.tessera-look"))
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            self.sb.main(["inspect", out["file"]])
        self.assertEqual(json.loads(buf.getvalue())["kind"], "look")
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = self.sb.main(["import", str(self.out / "nothing.tessera-look"), "--config", str(self.config)])
        self.assertEqual((rc, json.loads(buf.getvalue())["ok"]), (1, False))


if __name__ == "__main__":
    unittest.main()
