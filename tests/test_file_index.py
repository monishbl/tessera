"""file-index.py: Search's index of your own files. What's typed read as
words and filters, the ranking, what's left out, the limits on reading a
file, and the index kept right as files change, move and go. Everything in a
throwaway folder; cliphist is a stand-in."""
import importlib.util
import json
import os
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
from datetime import datetime
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/file-index.py"
spec = importlib.util.spec_from_file_location("file_index", SCRIPT)
fi = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fi)

# Thursday 24 December 2026, 15:00
NOW = datetime(2026, 12, 24, 15).timestamp()


def day(y, m, d):
    return datetime(y, m, d).timestamp()


class Typed(unittest.TestCase):
    def p(self, q):
        return fi.parse(q, NOW)

    def dates(self, q):
        w = self.p(q)
        return w.after, w.before

    def test_the_brief_s_own(self):
        w = self.p("screenshot invoice")
        self.assertEqual((w.source, w.words, w.kinds), ("shot", ["invoice"], None))
        w = self.p("pdf last week")
        self.assertEqual((w.kinds, w.words), ({"pdf"}, []))
        self.assertEqual((w.after, w.before), (day(2026, 12, 14), day(2026, 12, 21)))
        w = self.p("copied yesterday")
        self.assertEqual((w.source, w.words, w.after, w.before), ("clip", [], day(2026, 12, 23), day(2026, 12, 24)))

    def test_dates(self):
        self.assertEqual(self.dates("tax today"), (day(2026, 12, 24), day(2026, 12, 25)))
        self.assertEqual(self.dates("tax this week"), (day(2026, 12, 21), day(2026, 12, 28)))
        self.assertEqual(self.dates("tax last month"), (day(2026, 11, 1), day(2026, 12, 1)))
        self.assertEqual(self.dates("tax in november"), (day(2026, 11, 1), day(2026, 12, 1)))
        self.assertEqual(self.dates("tax december 2025"), (day(2025, 12, 1), day(2026, 1, 1)))
        self.assertEqual(self.dates("tax from 2024"), (day(2024, 1, 1), day(2025, 1, 1)))
        self.assertEqual(self.dates("tax since november"), (day(2026, 11, 1), day(2026, 12, 25)))
        self.assertEqual(self.dates("tax last march"), (day(2026, 3, 1), day(2026, 4, 1)))
        self.assertEqual(self.dates("tax monday"), (day(2026, 12, 21), day(2026, 12, 22)))
        self.assertEqual(self.dates("tax last thursday"), (day(2026, 12, 17), day(2026, 12, 18)))
        self.assertEqual(self.dates("tax 3 days ago"), (day(2026, 12, 21), day(2026, 12, 22)))
        self.assertEqual(self.dates("tax last 3 days"), (day(2026, 12, 21), day(2026, 12, 25)))
        for q in ("tax last month", "tax since november", "tax last march", "tax from 2024"):
            self.assertEqual(self.p(q).words, ["tax"], q)

    def test_words_stay_words(self):
        # one word is looked for, unless it's plainly a filter
        self.assertEqual((self.p("code").words, self.p("code").filtered()), (["code"], False))
        self.assertTrue(self.p("screenshots").filtered())
        # "may" and a bare number aren't dates by themselves
        self.assertFalse(self.p("you may call").filtered())
        self.assertFalse(self.p("route 2024").filtered())
        # nothing typed is FTS5 syntax
        self.assertEqual(fi.match_of(self.p('a* OR "b c" NEAR(x) -y')), '"a" "or"* "near"* "x" "y" "b c"')
        for q in ("", '"', "* ^ :", "9" * 500 + " days ago", "last 999 years"):
            fi.match_of(self.p(q))


class Ranking(unittest.TestCase):
    def test_the_name_then_the_newer(self):
        d = 86400
        named = fi.score(0.6, "Invoice March.pdf", ["invoice"], 200 * d)
        inside = fi.score(1.0, "notes.txt", ["invoice"], 200 * d)
        self.assertGreater(named, inside)
        self.assertGreater(fi.score(1.0, "a.txt", ["x"], d), fi.score(1.0, "a.txt", ["x"], 300 * d))

    def test_slips(self):
        for a, b, ok in (("invoice", "invoice", 1), ("invioce", "invoice", 1), ("invoce", "invoice", 1), ("invoicee", "invoice", 1),
                         ("imvoice", "invoice", 1), ("inviceo", "invoice", 0), ("abcd", "badc", 0)):
            self.assertEqual(fi.one_edit(a, b), bool(ok), (a, b))


class Context(unittest.TestCase):
    def test_the_words_are_marked(self):
        body = "First line, and then some.\nPlease pay the invoice for March by Friday, thank you.\n" + "filler " * 50
        text, marks = fi.best_passage(body, ["invoice", "march"])
        self.assertEqual([text[a:b] for a, b in marks], ["invoice", "March"])
        self.assertNotIn("\n", text)
        self.assertTrue(text.startswith("…") and text.endswith("…"))

    def test_starts_of_words_and_accents(self):
        self.assertEqual(fi.places("reinvoice invoices", ["invoice"]), [(10, 17)])
        text, marks = fi.best_passage("Das Café am Eck", ["cafe"])
        self.assertEqual([text[a:b] for a, b in marks], ["Café"])
        # letters whose lower case is longer don't shift the marks
        text, marks = fi.best_passage("İİİİ invoice", ["invoice"])
        self.assertEqual([text[a:b] for a, b in marks], ["invoice"])

    def test_passages_dont_overlap(self):
        body = " ".join(f"part{i} rent " + "x " * 200 for i in range(20))
        got = fi.passages(body, ["rent"])
        self.assertEqual(len(got), 8)
        self.assertEqual(len({g["text"] for g in got}), 8)


class LeftOut(unittest.TestCase):
    def test_names(self):
        for n in ("id_rsa", "id_ed25519.pub", "server.pem", "Vault.kdbx", "passwords.csv", "my-password.txt", "Recovery Codes.pdf", "prod.env", "AWS credentials.txt",
                  "bitwarden_export_2026.json", "api_keys.md", ".hidden", "film.mkv.part", "~$letter.docx", "seed phrase.txt"):
            self.assertTrue(fi.skip_file(n), n)
        for n in ("Invoice.pdf", "keyboard.md", "secretary.txt", "notes", "main.rs", "monkey.txt"):
            self.assertFalse(fi.skip_file(n), n)
        for n in (".git", "node_modules", "target", "Build", ".password-store", "cmake-build-debug"):
            self.assertTrue(fi.skip_dir(n), n)
        self.assertFalse(fi.skip_dir("Invoices"))

    def test_folders(self):
        self.assertEqual(fi.usable_roots(["/", "/proc/1", "relative", "/etc/ssl", 5, "/srv/none/a", "/srv/none"], set()), ["/srv/none"])
        self.assertEqual(fi.usable_roots(["/srv/none/nas/docs"], {"/srv/none/nas"}), [])
        info = "36 35 98:0 / /mnt/my\\040nas rw - cifs //x/y rw\n37 35 0:1 / /home rw - ext4 /dev/a rw\n38 1 0:2 / /run/u/doc rw - fuse.portal portal rw\n"
        self.assertEqual(fi.remote_mounts(info), {"/mnt/my nas", "/run/u/doc"})


class Reading(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def read(self, name, data=None):
        p = self.d / name
        if data is not None:
            p.write_bytes(data)
        e = fi.ext_of(name)
        return fi.text_of(str(p), fi.KIND_OF.get(e, "other"), e)

    def test_plain_text(self):
        self.assertEqual(self.read("a.txt", b"one  two\r\n\r\n three\x02\x07"), "one two\nthree")
        self.assertEqual(self.read("b.txt", "naïve".encode("utf-16")), "naïve")
        self.assertEqual(self.read("c.txt", b"caf\xe9 caf\xe9 caf\xe9 caf\xe9"), "café café café café")
        self.assertEqual(self.read("bin.txt", b"\0\1\2" * 100), "")
        self.assertLessEqual(len(self.read("big.txt", b"word " * 2_000_000)), fi.MAX_TEXT)
        self.assertEqual(self.read("k.txt", b"-----BEGIN OPENSSH PRIVATE KEY-----\nabc"), "")

    def test_a_pipe_or_a_link_is_never_opened(self):
        os.mkfifo(self.d / "pipe.txt")
        (self.d / "real.txt").write_text("x")
        os.symlink(self.d / "real.txt", self.d / "link.txt")
        t = time.monotonic()
        self.assertEqual(self.read("pipe.txt"), "")
        self.assertIsNone(self.read("link.txt"))
        self.assertLess(time.monotonic() - t, 2)

    def office(self, name, member, xml):
        with zipfile.ZipFile(self.d / name, "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr(member, xml)
        return self.read(name)

    def test_office_files(self):
        self.assertEqual(self.office("a.docx", "word/document.xml", "<w:document><w:p><w:r><w:t>Rent &amp; bills</w:t></w:r></w:p><w:p><w:t>Second</w:t></w:p></w:document>"), "Rent & bills\nSecond")
        self.assertEqual(self.office("a.xlsx", "xl/sharedStrings.xml", "<sst><si><t>Total</t></si><si><t>Tax</t></si></sst>"), "Total\nTax")
        self.assertEqual(self.office("a.pptx", "ppt/slides/slide1.xml", "<p:sld><a:p><a:t>Plan</a:t></a:p></p:sld>"), "Plan")
        self.assertEqual(self.office("a.odt", "content.xml", "<office:text><text:p>Hello</text:p></office:text>"), "Hello")
        self.assertEqual(self.read("a.html", b"<title>T</title><script>var x</script><p>Body</p>"), "T\nBody")

    def test_malformed_ones_end(self):
        self.assertIsNone(self.read("broken.docx", b"PK\3\4 nonsense"))
        t = time.monotonic()
        # a zip that swells to 200 MB, and entities that would to far more
        self.assertIsNotNone(self.office("bomb.docx", "word/document.xml", "<w:t>" + "a " * 100_000_000))
        self.assertIsNotNone(self.office("lol.docx", "word/document.xml", '<!DOCTYPE x [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;">]><w:t>&b;</w:t>'))
        with mock.patch.object(fi, "HELPER_TIME", 2):
            self.read("open.html", b"<script" * 140_000)
        self.assertLess(time.monotonic() - t, 60)

    def test_helpers_have_limits(self):
        py = [sys.executable, "-I", "-c"]
        t = time.monotonic()
        self.assertIsNone(fi.limited([*py, "import time; time.sleep(60)"], seconds=1))
        self.assertIsNone(fi.limited([*py, "while True: pass"], seconds=1))
        self.assertLess(time.monotonic() - t, 10)
        self.assertEqual(len(fi.limited([*py, "while True: print('x' * 1000)"], seconds=10, most=5000)), 5000)
        self.assertIsNone(fi.limited([*py, "x = bytearray(3 << 30)"], seconds=10))
        self.assertIsNone(fi.limited(["/no/such/program"]))
        # (what's in a name is an argument, never a command)
        self.assertEqual(fi.limited(["/bin/echo", "$(id); x"]).strip(), "$(id); x")

    @unittest.skipUnless(shutil.which("pdftotext"), "pdftotext isn't installed")
    def test_a_pdf(self):
        s = b"BT /F1 24 Tf 72 700 Td (Quarterly invoice) Tj ET"
        objs = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
                b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
                b"<</Length %d>>stream\n%s\nendstream" % (len(s), s), b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
        out, at = b"%PDF-1.4\n", []
        for i, o in enumerate(objs, 1):
            at.append(len(out))
            out += b"%d 0 obj%s endobj\n" % (i, o)
        x = len(out)
        out += b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % a for a in at) + b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % x
        self.assertEqual(self.read("q.pdf", out), "Quarterly invoice")
        self.assertIsNone(self.read("bad.pdf", b"%PDF-1.4 rubbish"))


class Upkeep(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = Path(self.tmp.name).resolve()
        self.docs, self.shots, self.db = t / "Documents", t / "Screenshots", str(t / "cache/search/index.db")
        self.words = t / "screenshot-text.json"
        self.docs.mkdir()
        self.shots.mkdir()
        self.old = time.time() - 3600

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, name, text="", age=0, folder=None):
        p = (folder or self.docs) / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        os.utime(p, (self.old - age, self.old - age))
        return p

    def test_no_place_for_it_is_said(self):
        r = subprocess.run([sys.executable, "-I", str(SCRIPT), "run"], input=json.dumps({"db": "/proc/none/i.db", "folders": []}), capture_output=True, text=True)
        self.assertEqual(json.loads(r.stdout), {"error": "other"})

    def run_it(self, changed=None, held=False, **req):
        r = {"db": self.db, "folders": [str(self.docs)], "shots": str(self.shots), "shot_text": str(self.words),
             "changed": None if changed is None else [str(c) for c in changed], **req}
        said = []
        out = fi.Indexer(r, say=said.append, held=lambda: held).run()
        return {**said[0], **out}

    def finder(self):
        f = fi.Finder({"db": self.db})
        self.addCleanup(f.close)
        return f

    def names(self, q):
        return [h["name"] for h in self.answer(q)]

    def answer(self, q):
        # (closed at once, as Search does: an index someone reads isn't tidied)
        f = fi.Finder({"db": self.db})
        try:
            return f.answer(q)
        finally:
            f.close()

    def read_calls(self):
        return mock.patch.object(fi, "text_of", wraps=fi.text_of)

    def test_found_by_words_and_by_name(self):
        self.put("letter.txt", "The rent invoice for March", age=5)
        self.put("Invoice.md", "nothing", age=9)
        self.put("deep/er/plan.txt", "rent and food")
        self.put("node_modules/x.txt", "invoice")
        self.put("repo/.git/x.txt", "invoice")
        self.put("store/a.txt", "invoice")
        self.put("store/.gpg-id", "me")
        self.put("passwords.txt", "invoice")
        r = self.run_it()
        self.assertEqual((r["status"]["files"], r["status"]["read"], r["status"]["left"]), (3, 3, 0))
        self.assertEqual(self.names("invoice"), ["Invoice.md", "letter.txt"])
        self.assertEqual(self.names("rent"), ["plan.txt", "letter.txt"])
        self.assertEqual(self.names("rent invoice"), ["letter.txt"])
        hit = self.answer("invo")[1]
        self.assertEqual([hit["text"][a:b] for a, b in hit["marks"]], ["invo"])
        # a slip is put right, only when nothing has the word as typed
        self.assertEqual(self.names("invioce"), ["Invoice.md", "letter.txt"])
        self.assertEqual(self.names("xylophone"), [])
        self.assertEqual(self.names("in"), [])

    def test_yours_alone(self):
        self.put("a.txt", "x")
        self.run_it()
        self.assertEqual(stat.S_IMODE(os.stat(self.db).st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(os.stat(os.path.dirname(self.db)).st_mode), 0o700)

    def test_changed_moved_and_deleted(self):
        a = self.put("a.txt", "apples")
        self.put("b.txt", "bananas")
        self.put("sub/c.txt", "cherries")
        self.run_it()
        # changed: read again; the others aren't
        self.put("a.txt", "apricots now", age=-60)
        with self.read_calls() as t:
            self.run_it(changed=[self.docs])
            self.assertEqual(t.call_count, 1)
        self.assertEqual((self.names("apples"), self.names("apricots")), ([], ["a.txt"]))
        # renamed, then its folder moved: found under the new name, not read again
        a.rename(self.docs / "z.txt")
        (self.docs / "sub").rename(self.docs / "moved")
        with self.read_calls() as t:
            self.run_it(changed=[self.docs])
            self.assertEqual(t.call_count, 0)
        self.assertEqual(self.names("apricots"), ["z.txt"])
        self.assertEqual([h["path"] for h in self.answer("cherries")], [str(self.docs / "moved/c.txt")])
        # deleted: gone, and its words with it, out of the file too
        (self.docs / "b.txt").unlink()
        shutil.rmtree(self.docs / "moved")
        r = self.run_it(changed=[self.docs, self.docs / "moved"])
        self.assertEqual((r["status"]["files"], self.names("bananas"), self.names("cherries")), (1, [], []))
        self.assertEqual(r["dirs"], sorted([str(self.docs), str(self.shots)], key=lambda p: (p.count("/"), p)))
        self.assertNotIn(b"bananas", Path(self.db).read_bytes())
        # a whole look finds the same as the small ones
        self.assertEqual(self.run_it()["status"]["files"], 1)

    def test_a_move_between_folders(self):
        p = self.put("one/a.txt", "apples")
        (self.docs / "two").mkdir()
        self.run_it()
        p.rename(self.docs / "two/a.txt")
        for changed in ([self.docs / "one", self.docs / "two"], None):
            self.run_it(changed=changed)
            self.assertEqual([h["path"] for h in self.answer("apples")], [str(self.docs / "two/a.txt")])

    def test_a_new_folder_and_one_not_allowed(self):
        self.run_it()
        self.put("new/deep/a.txt", "apples")
        self.put("node_modules/b.txt", "apples")
        self.run_it(changed=[self.docs, self.docs / "node_modules", "/etc"])
        self.assertEqual(self.names("apples"), ["a.txt"])

    def test_a_folder_taken_off_the_list_goes(self):
        self.put("a.txt", "apples")
        self.run_it()
        self.assertEqual(self.run_it(folders=[], read=False)["status"]["files"], 0)
        self.assertEqual(self.names("apples"), [])

    def test_screenshots_by_their_words(self):
        p = self.put("Shot 1.png", "x", folder=self.shots)
        self.words.write_text(json.dumps({"v": 1, "shots": {str(p): {"m": 1, "t": "Invoice total 40"}, "/gone.png": {"t": 5}}}))
        self.put("invoice.txt", "x")
        r = self.run_it()
        self.assertEqual(r["status"]["shots"], 1)
        self.assertEqual([(h["src"], h["name"]) for h in self.answer("invoice")], [("file", "invoice.txt"), ("shot", "Shot 1.png")])
        self.assertEqual([h["name"] for h in self.answer("screenshot invoice")][0], "Shot 1.png")
        # (the setting for them off: their words go)
        self.run_it(changed=[], shot_text=None)
        self.assertEqual(self.names("total"), [])

    def test_through_a_link(self):
        # (Pictures and Downloads on another disk, linked from home)
        p = self.put("s.png", "x", folder=self.shots)
        self.put("a.txt", "apples")
        t = self.docs.parent
        os.symlink(self.shots, t / "Shots")
        os.symlink(self.docs, t / "Loads")
        self.words.write_text(json.dumps({"shots": {str(t / "Shots/s.png"): {"t": "Invoice"}}}))
        self.run_it(shots=str(t / "Shots"), folders=[str(t / "Loads")])
        self.assertEqual(self.names("invoice"), [p.name])
        f = fi.Finder({"db": self.db, "downloads": str(t / "Loads")})
        self.addCleanup(f.close)
        self.assertEqual([h["name"] for h in f.answer("downloaded apples")], ["a.txt"])

    def test_held_then_goes_on(self):
        self.put("a.txt", "apples")
        r = self.run_it(held=True)
        self.assertEqual((r["held"], r["more"], r["status"]["left"]), (True, True, 1))
        # (names are found meanwhile)
        self.assertEqual((self.names("a.txt"), self.names("apples")), (["a.txt"], []))
        self.assertEqual(self.run_it(changed=[])["status"]["left"], 0)
        self.assertEqual(self.names("apples"), ["a.txt"])

    def test_one_that_took_the_indexer_down_isnt_tried_again(self):
        p = self.put("poison.txt", "apples")
        with mock.patch.object(fi, "text_of", side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            self.run_it()  # (its connection is closed as the process ends)
        with self.read_calls() as t:
            self.run_it()
            self.assertEqual(t.call_count, 0)
        os.utime(p, (self.old + 9, self.old + 9))
        self.run_it()
        self.assertEqual(self.names("apples"), ["poison.txt"])

    def test_limits(self):
        for i in range(5):
            self.put(f"n{i}.txt", "apples")
        with mock.patch.object(fi, "MAX_FILES", 3):
            self.assertLessEqual(self.run_it()["status"]["files"], 3)
        fi.remove_db(self.db)
        with mock.patch.object(fi, "MAX_DB", 1):
            s = self.run_it()["status"]
        self.assertEqual((s["files"], s["read"], s["left"], s["full"]), (5, 0, 0, True))

    def test_deleted_while_search_is_open(self):
        self.put("a.txt", "apples")
        self.run_it()
        f = self.finder()
        self.assertEqual(len(f.answer("apples")), 1)
        fi.remove_db(self.db)
        self.assertEqual(f.answer("apples"), [])
        self.run_it()
        self.assertEqual(len(f.answer("apples")), 1)

    def test_a_broken_index_is_begun_again(self):
        self.put("a.txt", "apples")
        os.makedirs(os.path.dirname(self.db))
        Path(self.db).write_bytes(b"not a database at all" * 100)
        self.run_it()
        self.assertEqual(self.names("apples"), ["a.txt"])

    def test_filters(self):
        self.put("a.pdf", "")
        self.put("apples.txt", "x")
        self.put("apples old.md", "x", age=400 * 86400)
        self.run_it()
        self.assertEqual(self.names("pdf"), ["a.pdf"])
        self.assertEqual(self.names("markdown apples")[0], "apples old.md")
        self.assertEqual(self.names("apples past week")[0], "apples.txt")
        self.assertNotIn("apples old.md", self.names("apples past week"))

    def test_quick_enough(self):
        con = fi.open_db(self.db)
        con.execute("BEGIN")
        for i in range(20_000):
            con.execute("INSERT INTO docs(id, path, dir, kind, ext, size, mtime, ino, state) VALUES(?,?,?,?,?,1,?,?,1)", (i + 1, f"/d/f{i}.txt", "/d", "text", "txt", int((self.old - i) * 1e9), i))
            con.execute("INSERT INTO words(rowid, name, body) VALUES(?,?,?)", (i + 1, f"f{i}.txt", f"common words here number{i} " + "more of the same text " * 20))
        con.execute("COMMIT")
        con.close()
        f = self.finder()
        f.answer("warm up")
        for q in ("common", "number777", "the text more", "nunber777"):
            t = time.monotonic()
            self.assertTrue(f.answer(q), q)
            took = time.monotonic() - t
            print(f"\n  {q!r}: {took * 1000:.0f} ms", end="", file=sys.stderr)
            self.assertLess(took, 0.4, q)


class Busy(unittest.TestCase):
    def test_heat_saver_and_a_low_battery(self):
        with tempfile.TemporaryDirectory() as d:
            t = Path(d)

            def put(rel, text):
                (t / rel).parent.mkdir(parents=True, exist_ok=True)
                (t / rel).write_text(text + "\n")
            busy = lambda: fi.too_busy(str(t / "power"), str(t / "thermal"), str(t / "hwmon"), str(t / "profile"))
            self.assertFalse(busy())
            put("thermal/z0/type", "x86_pkg_temp")
            put("thermal/z0/temp", "55000")
            for k, v in (("type", "Battery"), ("status", "Discharging"), ("capacity", "60")):
                put("power/BAT0/" + k, v)
            self.assertFalse(busy())
            put("power/BAT0/capacity", "20")
            self.assertTrue(busy())
            put("power/BAT0/status", "Charging")
            self.assertFalse(busy())
            put("thermal/z0/temp", "91000")
            self.assertTrue(busy())
            put("thermal/z0/temp", "50000")
            put("hwmon/h0/name", "k10temp")
            put("hwmon/h0/temp1_input", "95000")
            self.assertTrue(busy())
            put("hwmon/h0/temp1_input", "45000")
            self.assertFalse(busy())
            put("profile", "low-power")
            self.assertTrue(busy())


CLIPHIST = r'''#!/usr/bin/env python3
import sys
rows = {"9": "https://example.org/rent", "8": "a long note about the lease " + "x" * 100 + " deposit", "7": "[[ binary data 12 KiB png 640x480 ]]"}
if sys.argv[3] == "list":
    for i, t in rows.items():
        print(i + "\t" + (t[:100] + "…" if len(t) > 100 else t))
else:
    sys.stdout.write(rows[sys.argv[4]])
'''


class Clipboard(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = Path(self.tmp.name)
        (self.t / "bin").mkdir()
        (self.t / "bin/cliphist").write_text(CLIPHIST)
        (self.t / "bin/cliphist").chmod(0o755)
        yesterday = int((time.time() - 86400) * 1000)
        (self.t / "times.json").write_text(json.dumps({"9": yesterday, "8": 0}))
        (self.t / "state.json").write_text(json.dumps({"clipPins": [{"text": "pinned rent\naddress"}, {"image": "/x.png"}, 5]}))
        self.setup = {"db": str(self.t / "none.db"), "cliphist": str(self.t / "clip.db"), "times": str(self.t / "times.json"), "state": str(self.t / "state.json")}
        self.env = {**os.environ, "PATH": f"{self.t}/bin:{os.environ['PATH']}"}

    def tearDown(self):
        self.tmp.cleanup()

    def test_history_and_pins_in_memory_only(self):
        with mock.patch.dict(os.environ, self.env):
            f = fi.Finder(self.setup)
            self.addCleanup(f.close)
            got = f.answer("rent")
            self.assertEqual({(h["src"], h.get("id"), h.get("copy")) for h in got}, {("clip", "9", None), ("clip", None, "pinned rent\naddress")})
            self.assertEqual([h["id"] for h in f.answer("copied yesterday")], ["9"])
            # the end of a long one, once it's read whole
            self.assertEqual(f.answer("deposit"), [])
            while f.clips.whole():
                pass
            self.assertEqual([h["id"] for h in f.answer("deposit")], ["8"])
        self.assertEqual(sorted(p.name for p in self.t.iterdir()), ["bin", "state.json", "times.json"])

    def test_served(self):
        p = subprocess.Popen([sys.executable, "-I", str(SCRIPT), "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=self.env)
        self.addCleanup(p.stdout.close)
        p.stdin.write(json.dumps(self.setup) + "\nnonsense\n")
        p.stdin.flush()
        time.sleep(0.3)
        p.stdin.write(json.dumps({"id": 4, "q": "rent"}) + "\n")
        p.stdin.flush()
        v = json.loads(p.stdout.readline())
        self.assertEqual((v["id"], len(v["hits"])), (4, 2))
        # it ends with Search
        p.stdin.close()
        self.assertEqual(p.wait(5), 0)


class Commands(unittest.TestCase):
    def ask(self, what, req):
        r = subprocess.run([sys.executable, "-I", str(SCRIPT), what], input=json.dumps(req), capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def test_run_passages_and_text(self):
        with tempfile.TemporaryDirectory() as d:
            d = os.path.realpath(d)
            p = Path(d, "in/a.txt")
            p.parent.mkdir()
            p.write_text("The rent is due.\nPay the rent.")
            os.utime(p, (1e9, 1e9))
            db = d + "/x/i.db"
            out = self.ask("run", {"db": db, "folders": [d + "/in"], "shots": None, "shot_text": None, "changed": None})
            last = json.loads(out.splitlines()[-1])
            self.assertTrue(last["done"])
            self.assertEqual(json.loads(out.splitlines()[0])["dirs"], [d + "/in"])
            # (this computer may be hot or saving power now: read here, not held)
            fi.Indexer({"db": db, "folders": [d + "/in"]}, held=lambda: False).run()
            got = json.loads(self.ask("passages", {"path": str(p), "q": "text rent"}))
            self.assertEqual([got[0]["text"][a:b] for a, b in got[0]["marks"]], ["rent", "rent"])
            self.assertEqual(self.ask("said", {"db": db, "path": str(p)}), "The rent is due.\nPay the rent.")

    def test_nothing_here_reaches_the_network(self):
        src = SCRIPT.read_text()
        for word in ("import socket", "urllib.request", "http.client", "shell=True", "os.system"):
            self.assertNotIn(word, src)


if __name__ == "__main__":
    unittest.main()
