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


class Home(unittest.TestCase):
    """A home, a config folder and an install with one bundled picture"""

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


class Looks(Home):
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
        out = self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), anyway=True)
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
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False, anyway=True)
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False, anyway=True)
        self.assertEqual(len(os.listdir(self.pics)), 1)

    def test_bundled_picture_goes_by_name(self):
        self.write({"appearance": {"accent": "green"}, "wallpaper": {"dynamic": "appearance", "lightPath": "/x/shell/assets/wallpapers/tahoe-day.jpg", "darkPath": ""}})
        f = self.export()
        m = self.members(f)
        self.assertEqual(json.loads(m["look.json"])["wallpapers"], {"lightPath": {"bundled": "tahoe-day.jpg"}, "darkPath": {"bundled": ""}})
        self.write({})
        self.sb.import_look(f, str(self.config), str(self.shell), str(self.pics), undo=False, anyway=True)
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


def keypair():
    """A fresh Ed25519 key in minisign's format: (public text, secret text)"""
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives import serialization
    sk = Ed25519PrivateKey.generate()
    seed = sk.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
    pub = sk.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    keyid = os.urandom(8)
    return MS.public_text(keyid, pub), MS.secret_text(keyid, seed, pub)


def load_ms():
    spec = importlib.util.spec_from_file_location("minisig_test", SCRIPTS / "minisig.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


MS = load_ms()


class SignedLooks(Home):
    """A look's .minisig against the keyring (trusted-authors.json)"""

    def setUp(self):
        super().setUp()
        self.write({"appearance": {"accent": "pink"}})
        self.look = self.export(name="Pink", author="Sam")
        self.pub, self.sec = keypair()
        self.keyfile = self.root / "sam.pub"
        self.keyfile.write_text(self.pub)
        self.secfile = self.root / "sam.key"
        self.secfile.write_text(self.sec)
        self.write({"appearance": {"accent": "blue"}})

    def sign(self, secret=None, prehash=True):
        Path(self.look + ".minisig").write_text(MS.sign(secret or self.sec, Path(self.look).read_bytes(), "t", prehash))

    def state(self, **kw):
        return self.sb.inspect_look(self.look, str(self.config), **kw)["signature"]

    def apply(self, **kw):
        return self.sb.import_look(self.look, str(self.config), str(self.shell), str(self.pics), undo=False, **kw)

    def refuses(self, state=None, **kw):
        with self.assertRaises(self.sb.Refused) as e:
            self.apply(**kw)
        if state:
            self.assertEqual(e.exception.extra["signature"]["state"], state)
        self.assertEqual(self.read()["appearance"]["accent"], "blue")
        return e.exception

    def test_tessera_key_is_the_release_key_and_shown_as_minisign_does(self):
        repo = (SCRIPTS.parent.parent.parent / "tools/tessera-ui.pub").read_text()
        self.assertEqual(MS.read_pubkey(repo)[2], MS.TESSERA_KEY)
        self.assertEqual(self.sb.TESSERA_ID, "13D1783A15B8915C")
        a = self.sb.authors(str(self.config))
        self.assertEqual((a[0]["name"], a[0]["key_id"], a[0]["builtin"]), ("Tessera", "13D1783A15B8915C", True))
        with self.assertRaises(self.sb.Refused):
            self.sb.untrust_author(str(self.config), "13d1783a15b8915c")

    def test_unsigned_only_with_apply_anyway(self):
        self.assertEqual(self.state()["state"], "unsigned")
        self.refuses("unsigned")
        self.apply(anyway=True)
        self.assertEqual(self.read()["appearance"]["accent"], "pink")

    def test_unknown_author(self):
        self.sign()
        st = self.state()
        self.assertEqual((st["state"], st["key_id"], st["verified"]), ("unknown", MS.key_id(MS.read_pubkey(self.pub)[0]), False))
        self.assertEqual(st["text"], "Signed by an unknown author (key %s)" % st["key_id"])
        self.refuses("unknown")
        # (with the author's key the signature is checked before anything is trusted)
        self.assertTrue(self.state(key=str(self.keyfile))["verified"])
        self.assertFalse((self.config / "trusted-authors.json").exists())

    def test_trust_during_import_then_accepted(self):
        self.sign()
        out = self.apply(trust_key=str(self.keyfile))
        self.assertEqual(out["signature"]["state"], "trusted")
        self.assertEqual(self.read()["appearance"]["accent"], "pink")
        f = self.config / "trusted-authors.json"
        self.assertEqual(f.stat().st_mode & 0o777, 0o600)
        entry = json.loads(f.read_text())[0]
        self.assertEqual((entry["name"], entry["key_id"]), ("Sam", out["signature"]["key_id"]))
        # (next time: no question)
        self.write({"appearance": {"accent": "blue"}})
        st = self.state()
        self.assertEqual((st["state"], st["text"]), ("trusted", "Signed by Sam"))
        self.apply()
        self.assertEqual(self.read()["appearance"]["accent"], "pink")

    def test_trust_with_the_wrong_key_trusts_nothing(self):
        self.sign()
        other, _ = keypair()
        self.refuses(trust_key=other)
        self.assertFalse((self.config / "trusted-authors.json").exists())

    def test_trusted_then_untrusted(self):
        self.sign()
        e = self.sb.trust_author(str(self.config), self.pub, "Sam")
        self.assertEqual(self.state()["state"], "trusted")
        self.sb.untrust_author(str(self.config), e["key_id"])
        self.assertEqual(self.state()["state"], "unknown")
        self.refuses("unknown")

    def test_bad_signature_refused_whatever_the_flags(self):
        _, other = keypair()
        # (another key's signature claiming Sam's key id)
        kid = MS.read_pubkey(self.pub)[0]
        forged = MS.secret_text(kid, MS.read_secret(other)[1], MS.read_pubkey(self.pub)[1])
        Path(self.look + ".minisig").write_text(MS.sign(forged, Path(self.look).read_bytes()))
        self.sb.trust_author(str(self.config), self.pub, "Sam")
        with self.assertRaises(self.sb.Refused):
            self.state()
        self.refuses("bad", anyway=True)

    def test_tampered_member(self):
        self.sb.trust_author(str(self.config), self.pub, "Sam")
        self.sign()
        # (the same look, its settings changed after signing)
        with tarfile.open(self.look, "r:gz") as t:
            m = {i.name: t.extractfile(i).read() for i in t}
        m["settings.json"] = json.dumps({"appearance": {"accent": "red"}}).encode()
        os.unlink(self.look)
        pack(Path(self.look), m)
        self.refuses("bad", anyway=True)
        # (unknown author too, once their key is given)
        self.sb.untrust_author(str(self.config), MS.key_id(MS.read_pubkey(self.pub)[0]))
        self.refuses("bad", trust_key=str(self.keyfile))

    def test_a_damaged_signature_never_reads_as_unsigned(self):
        Path(self.look + ".minisig").write_text("not a signature")
        self.refuses("bad", anyway=True)
        os.unlink(self.look + ".minisig")
        os.symlink(str(self.keyfile), self.look + ".minisig")
        self.refuses("bad", anyway=True)

    def test_minisigns_unhashed_signatures_too(self):
        self.sign(prehash=False)
        self.sb.trust_author(str(self.config), self.pub, "Sam")
        self.apply()
        self.assertEqual(self.read()["appearance"]["accent"], "pink")

    def test_keyring_refuses_a_key_id_already_held(self):
        e = self.sb.trust_author(str(self.config), self.pub, "Sam")
        kid = MS.read_pubkey(self.pub)[0]
        clash = MS.public_text(kid, MS.read_pubkey(keypair()[0])[1])
        with self.assertRaises(self.sb.Refused):
            self.sb.trust_author(str(self.config), clash, "Eve")
        tess = MS.public_text(MS.read_pubkey(MS.TESSERA_KEY)[0], MS.read_pubkey(self.pub)[1])
        with self.assertRaises(self.sb.Refused):
            self.sb.trust_author(str(self.config), tess, "Eve")
        # (the same key again: renamed, not doubled)
        self.sb.trust_author(str(self.config), self.pub, "Sam B")
        a = self.sb.authors(str(self.config))
        self.assertEqual([(x["name"], x["key_id"]) for x in a[1:]], [("Sam B", e["key_id"])])
        with self.assertRaises(self.sb.Refused):
            self.sb.trust_author(str(self.config), "not a key", "x")

    def test_a_keyring_entry_that_lies_about_its_key_is_left_out(self):
        (self.config / "trusted-authors.json").write_text(json.dumps([
            {"name": "x", "key_id": "13D1783A15B8915C", "public_key": self.pub.splitlines()[1]}, {"name": "y", "public_key": "junk"}, "z"]))
        a = self.sb.authors(str(self.config))
        self.assertEqual([x["name"] for x in a], ["Tessera", "x"])
        self.assertEqual(a[1]["key_id"], MS.key_id(MS.read_pubkey(self.pub)[0]))

    def test_secret_keys(self):
        with self.assertRaises(MS.BadKey):
            MS.read_secret(self.sec.replace(self.sec.splitlines()[1], "RVNjQjI=" ))
        raw = __import__("base64").b64decode(self.sec.splitlines()[1])
        locked = "untrusted comment: x\n" + __import__("base64").b64encode(raw[:2] + b"Sc" + raw[4:]).decode()
        with self.assertRaises(MS.BadKey):
            MS.read_secret(locked)

    def test_cli(self):
        import contextlib

        def run(*args):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = self.sb.main(list(args))
            return rc, json.loads(buf.getvalue())

        rc, out = run("sign-look", self.look, "--key", str(self.secfile))
        self.assertEqual((rc, out["file"]), (0, self.look + ".minisig"))
        rc, out = run("inspect", self.look, "--config", str(self.config))
        self.assertEqual(out["signature"]["state"], "unknown")
        rc, out = run("import", self.look, "--config", str(self.config), "--no-undo")
        self.assertEqual((rc, out["ok"], out["signature"]["state"]), (1, False, "unknown"))
        rc, out = run("authors", "trust", str(self.keyfile), "--name", "Sam", "--config", str(self.config))
        self.assertEqual(rc, 0)
        rc, out = run("authors", "list", "--config", str(self.config))
        self.assertEqual([a["name"] for a in out["authors"]], ["Tessera", "Sam"])
        rc, out = run("import", self.look, "--config", str(self.config), "--no-undo", "--pictures", str(self.pics))
        self.assertEqual((rc, out["signature"]["text"]), (0, "Signed by Sam"))
        rc, out = run("authors", "untrust", out["signature"]["key_id"], "--config", str(self.config))
        self.assertEqual(rc, 0)
        rc, out = run("authors", "untrust", "13D1783A15B8915C", "--config", str(self.config))
        self.assertEqual(rc, 1)


if __name__ == "__main__":
    unittest.main()
