"""dictate.py: whisper-cli's output to plain words, model downloads (checked
before they're kept), and a transcription run (with stand-ins for the network
and for whisper-cli)."""
import gzip
import hashlib
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/dictate.py"
spec = importlib.util.spec_from_file_location("dictate", SCRIPT)
dp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dp)


class Clean(unittest.TestCase):
    def test_segments_joined(self):
        self.assertEqual(dp.clean(" Hello there.\n How are you?\n"), "Hello there. How are you?")

    def test_noise_dropped(self):
        self.assertEqual(dp.clean("[BLANK_AUDIO]\n"), "")
        self.assertEqual(dp.clean(" (music) Okay, *laughs* send it. [ Silence ]"), "Okay, send it.")

    def test_spaces(self):
        self.assertEqual(dp.clean("a   b\n\n  c"), "a b c")


class Response(io.BytesIO):
    def __init__(self, data, length=None):
        super().__init__(data)
        self.headers = {"Content-Length": str(len(data) if length is None else length)}

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


class Data(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.env = mock.patch.dict(os.environ, {"XDG_DATA_HOME": self.tmp.name})
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def run_download(self, data, length=None, pinned=None):
        """pinned: the bytes whose size and SHA-256 stand in for the real
        model's (default: data itself)."""
        pin = data if pinned is None else pinned
        sums = dict(dp.SUMS, base=(len(pin), hashlib.sha256(pin).hexdigest()))
        out = io.StringIO()
        with redirect_stdout(out), mock.patch.object(dp, "SUMS", sums):
            code = dp.download("base", opener=lambda req, timeout: Response(data, length))
        return code, [json.loads(x) for x in out.getvalue().splitlines()]


class Download(Data):
    def test_kept_when_whole(self):
        code, lines = self.run_download(dp.MAGIC + b"x" * 5000)
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], {"ok": True, "error": ""})
        self.assertTrue(dp.status()["models"]["base"])
        self.assertFalse(dp.status()["models"]["tiny"])

    def test_not_a_model(self):
        code, lines = self.run_download(b"<html>not found</html>")
        self.assertEqual(code, 1)
        self.assertFalse(lines[-1]["ok"])
        self.assertFalse(os.path.exists(dp.model_path("base")))
        self.assertFalse(os.path.exists(dp.model_path("base") + ".part"))

    def test_cut_short(self):
        code, lines = self.run_download(dp.MAGIC + b"x" * 10, length=99999)
        self.assertEqual(code, 1)
        self.assertIn("didn't finish", lines[-1]["error"])
        self.assertFalse(os.path.exists(dp.model_path("base")))

    def test_a_changed_file_is_refused(self):
        # (#991: whole and a ggml file, but not the one whose sum is pinned)
        code, lines = self.run_download(dp.MAGIC + b"y" * 5000, pinned=dp.MAGIC + b"x" * 5000)
        self.assertEqual(code, 1)
        self.assertIn("expected file", lines[-1]["error"])
        self.assertFalse(os.path.exists(dp.model_path("base")))
        self.assertFalse(os.path.exists(dp.model_path("base") + ".part"))

    def test_short_without_a_length_is_unfinished(self):
        code, lines = self.run_download(dp.MAGIC + b"x" * 10, length=0, pinned=dp.MAGIC + b"x" * 5000)
        self.assertEqual(code, 1)
        self.assertIn("didn't finish", lines[-1]["error"])

    def test_every_model_is_pinned(self):
        self.assertEqual(set(dp.SUMS), set(dp.MODELS))
        for size, sha in dp.SUMS.values():
            self.assertGreater(size, 1 << 20)
            self.assertRegex(sha, r"^[0-9a-f]{64}$")
        self.assertIn("/resolve/" + dp.REVISION + "/", dp.URL)
        self.assertRegex(dp.REVISION, r"^[0-9a-f]{40}$")

    def test_network_error(self):
        def fail(req, timeout):
            raise OSError("no route")
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(dp.download("base", opener=fail), 1)
        self.assertIn("internet", json.loads(out.getvalue().splitlines()[-1])["error"])

    def test_unknown_model(self):
        with redirect_stdout(io.StringIO()):
            self.assertEqual(dp.download("../../etc/passwd"), 1)

    def test_remove(self):
        self.run_download(dp.MAGIC + b"x")
        self.assertTrue(dp.remove("base")["ok"])
        self.assertFalse(os.path.exists(dp.model_path("base")))
        self.assertTrue(dp.remove("base")["ok"])  # (already gone)


class Transcribe(Data):
    def setUp(self):
        super().setUp()
        self.wav = os.path.join(self.tmp.name, "a.wav")
        Path(self.wav).write_bytes(b"RIFF")

    def model(self):
        os.makedirs(dp.model_dir(), exist_ok=True)
        Path(dp.model_path("base")).write_bytes(dp.MAGIC)

    def test_no_binary(self):
        with mock.patch.object(dp, "binary", return_value=None):
            r = dp.transcribe(self.wav, "base", "en")
        self.assertFalse(r["ok"])
        self.assertIn("whisper-cpp", r["error"])
        self.assertFalse(os.path.exists(self.wav))  # (never kept)

    def test_no_model(self):
        with mock.patch.object(dp, "binary", return_value="/usr/bin/whisper-cli"):
            r = dp.transcribe(self.wav, "base", "en")
        self.assertIn("model", r["error"])

    def test_words(self):
        self.model()
        seen = {}

        def run(cmd, **kw):
            seen["cmd"] = cmd
            return subprocess.CompletedProcess(cmd, 0, " Send the report today.\n", "")
        with mock.patch.object(dp, "binary", return_value="/usr/bin/whisper-cli"):
            r = dp.transcribe(self.wav, "base", "auto", run=run)
        self.assertEqual(r, {"ok": True, "text": "Send the report today.", "error": ""})
        self.assertEqual(seen["cmd"][:5], ["/usr/bin/whisper-cli", "-m", dp.model_path("base"), "-f", self.wav])
        self.assertIn("auto", seen["cmd"])
        self.assertFalse(os.path.exists(self.wav))

    def test_failure(self):
        self.model()
        run = lambda cmd, **kw: subprocess.CompletedProcess(cmd, 1, "", "loading\nfailed to read WAV file\n")
        with mock.patch.object(dp, "binary", return_value="/usr/bin/whisper-cli"):
            r = dp.transcribe(self.wav, "base", "en", run=run)
        self.assertEqual(r["error"], "failed to read WAV file")


class TinyAsr(unittest.TestCase):
    """The recommended engine: which pack a language is in, what the shell's
    --listen is asked, and downloads checked before they're kept."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        p = mock.patch.dict(os.environ, {"XDG_DATA_HOME": self.dir.name})
        p.start()
        self.addCleanup(p.stop)

    def here(self, *packs):
        os.makedirs(dp.speech_dir(), exist_ok=True)
        for n in [*dp.TINY_WITH, *packs]:
            Path(dp.pack_path(n)).write_bytes(b"x")

    def test_a_languages_pack(self):
        self.assertIn("en", dp.pack_for("en").split("-"))
        self.assertIn("hi", dp.pack_for("hi_IN").split("-"))
        self.assertEqual(dp.pack_for("auto"), dp.pack_for("en"))
        self.assertEqual(dp.pack_for("xx"), "")
        self.assertTrue(all(p in dp.PACKS for p in dp.languages().values()))

    def test_packs_need_the_shared_files_too(self):
        self.here(dp.pack_for("en"))
        self.assertEqual(dp.packs_here(), [dp.pack_for("en")])
        os.unlink(dp.pack_path(next(iter(dp.TINY_WITH))))
        self.assertEqual(dp.packs_here(), [])

    def test_what_is_asked(self):
        self.here(dp.pack_for("hi"))
        self.assertEqual(dp.listen_request("a.wav", "hi-IN"), {"wav": "a.wav", "langs": {"hi": dp.pack_path(dp.pack_for("hi"))}})
        self.assertEqual(dp.listen_request("a.wav", "de")["langs"], {})
        self.assertIn("hi", dp.listen_request("a.wav", "auto")["langs"])

    def test_a_recording(self):
        self.here(dp.pack_for("en"))
        def run(cmd, input, **_):
            self.assertEqual(cmd, ["/x/tessera-ui", "--listen", dp.speech_dir()])
            self.assertIn("en", json.loads(input)["langs"])
            return subprocess.CompletedProcess(cmd, 0, "noise\n" + json.dumps({"ok": True, "text": " Hello \n there. "}) + "\n", "")
        with mock.patch.object(dp, "engine", return_value="/x/tessera-ui"):
            self.assertEqual(dp.transcribe_tiny("a.wav", "en", run), {"ok": True, "text": "Hello there.", "error": ""})
            self.assertIn("Download", dp.transcribe_tiny("a.wav", "de", run)["error"])
            died = lambda *a, **k: subprocess.CompletedProcess(a, 1, "", "")
            self.assertFalse(dp.transcribe_tiny("a.wav", "en", died)["ok"])
        with mock.patch.object(dp, "engine", return_value=None):
            self.assertIn("missing from this install", dp.transcribe_tiny("a.wav", "en", run)["error"])

    def download(self, good=True):
        files = {n: gzip.compress(("data of " + n).encode()) for n in [*dp.TINY_WITH, dp.pack_for("en")]}
        sums = {n: (len(b), hashlib.sha256(b if good else b"other").hexdigest()) for n, b in files.items()}
        def opener(req, timeout=0):
            name = next(n for n in files if req.full_url.split("/")[-1].startswith(os.path.basename(dp.pack_path(n))))
            return io.BytesIO(files[name])
        out = io.StringIO()
        with mock.patch.object(dp, "TINY_WITH", {n: sums[n] for n in dp.TINY_WITH}), \
             mock.patch.object(dp, "PACKS", {**dp.PACKS, dp.pack_for("en"): sums[dp.pack_for("en")]}), redirect_stdout(out):
            code = dp.download_tiny("en", opener)
            return code, dp.packs_here(), out.getvalue()

    def test_downloaded_and_checked(self):
        code, here, _ = self.download()
        self.assertEqual((code, here), (0, [dp.pack_for("en")]))

    def test_a_wrong_file_is_not_kept(self):
        code, here, _ = self.download(good=False)
        self.assertEqual((code, here), (1, []))
        self.assertEqual(os.listdir(dp.speech_dir()), [])

    def test_removed(self):
        self.here(dp.pack_for("en"), dp.pack_for("hi"))
        with redirect_stdout(io.StringIO()):
            dp.remove_tiny()
        self.assertEqual(dp.packs_here(), [])


if __name__ == "__main__":
    unittest.main()
