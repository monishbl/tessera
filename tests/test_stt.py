"""stt.py (voice commands' recognizer worker, voice2): where it keeps
things, a model's files kept only when their size and SHA-256 match (a
file, an archive of which only the named files are kept), the voice's
level a frame, what a listening hands the recognizer (a little before the
first speech, the silence after the last cut), and the keyword line (no
sherpa-onnx, no network, no microphone)."""
import hashlib
import importlib.util
import io
import json
import os
import tarfile
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/stt.py"
spec = importlib.util.spec_from_file_location("stt", SCRIPT)
st = importlib.util.module_from_spec(spec)
spec.loader.exec_module(st)


def lines(f, *a):
    buf = io.StringIO()
    with redirect_stdout(buf):
        f(*a)
    return [json.loads(x) for x in buf.getvalue().splitlines() if x.strip()]


class Places(unittest.TestCase):
    def test_dirs(self):
        with mock.patch.dict(os.environ, {"TESSERA_STT_DIR": "/x/stt", "TESSERA_TTS_DIR": "/x/tts"}):
            self.assertEqual(st.model_dir("parakeet"), "/x/stt/models/parakeet")
            # (the runtime is Read aloud's)
            self.assertEqual(st.venv_python(), "/x/tts/venv/bin/python3")

    def test_status_nothing_yet(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_STT_DIR": d, "TESSERA_TTS_DIR": d}):
            [s] = lines(st.status)
            self.assertFalse(s["runtime"])
            self.assertEqual(s["models"], {"parakeet": False, "moonshine": False})
            self.assertFalse(s["spotter"])

    def test_the_tables(self):
        for mid, spec in list(st.MODELS.items()) + list(st.EXTRAS.items()):
            self.assertTrue(spec["files"], mid)
            for f, (n, sha) in spec["files"].items():
                self.assertGreater(n, 0)
                self.assertRegex(sha, r"^[0-9a-f]{64}$", f"{mid}/{f}")
            if "repo" in spec:
                self.assertRegex(spec["rev"], r"^[0-9a-f]{40}$")
        self.assertIn("@HEY_TESSERA", st.KEYWORDS)
        self.assertNotIn("@KEYWORDS@", st.KEYWORDS)


class Fetch(unittest.TestCase):
    def fake(self, blobs):
        def opener(url, timeout=0):
            return io.BytesIO(blobs[url])
        return mock.patch.object(st.urllib.request, "urlopen", opener)

    def test_files_checked(self):
        data = b"model bytes"
        spec = {"url": "https://example/m.onnx", "files": {"m.onnx": (len(data), hashlib.sha256(data).hexdigest())}}
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_STT_DIR": d}):
            with self.fake({"https://example/m.onnx": data}):
                self.assertEqual(st.fetch("vad", spec, 0, lambda n: None), len(data))
            self.assertTrue(st.have("vad", {"vad": spec}))
            # (here already: not fetched again)
            with self.fake({}):
                self.assertEqual(st.fetch("vad", spec, 5, lambda n: None), 5 + len(data))
            # a damaged download is refused and nothing is kept
            bad = {"url": "https://example/b", "files": {"b.onnx": (3, hashlib.sha256(b"abc").hexdigest())}}
            with self.fake({"https://example/b": b"abd"}), self.assertRaises(ValueError):
                st.fetch("kws", bad, 0, lambda n: None)
            self.assertFalse(os.path.exists(os.path.join(d, "models", "kws", "b.onnx")))
            self.assertFalse(os.path.exists(os.path.join(d, "models", "kws", "b.onnx.part")))

    def test_an_archive_keeps_only_its_files(self):
        tok = b"a 0\nb 1\n"
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:bz2") as t:
            for name, b in [("root/tokens.txt", tok), ("root/README.md", b"x"), ("root/big.onnx", b"y" * 50)]:
                i = tarfile.TarInfo(name)
                i.size = len(b)
                t.addfile(i, io.BytesIO(b))
        arc = buf.getvalue()
        spec = {"archive": ("https://example/a.tar.bz2", len(arc), hashlib.sha256(arc).hexdigest(), "root"),
                "files": {"tokens.txt": (len(tok), hashlib.sha256(tok).hexdigest())}}
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_STT_DIR": d}):
            with self.fake({"https://example/a.tar.bz2": arc}):
                st.fetch("kws", spec, 0, lambda n: None)
            self.assertEqual(sorted(os.listdir(os.path.join(d, "models", "kws"))), ["tokens.txt"])
            # (a file in it that isn't what it should be: refused)
            spec["files"]["tokens.txt"] = (len(tok), "0" * 64)
            os.remove(os.path.join(d, "models", "kws", "tokens.txt"))
            with self.fake({"https://example/a.tar.bz2": arc}), self.assertRaises(ValueError):
                st.fetch("kws", spec, 0, lambda n: None)
            self.assertFalse(os.path.exists(os.path.join(d, "models", "kws", "archive.tar.bz2")))

    def test_download_reports_and_ends(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_STT_DIR": d}), self.fake({}):
            out = lines(st.download, "parakeet")
            self.assertEqual(out[-1]["ok"], False)
            self.assertEqual(lines(st.download, "nope"), [{"ok": False, "error": "unknown model"}])


class Listening(unittest.TestCase):
    def test_level(self):
        m = st.Meter()
        quiet = [0.001] * st.FRAME
        for _ in range(10):
            self.assertEqual(m.frame(quiet), 0.0)
        loud = [0.3 * (1 if i % 2 else -1) for i in range(st.FRAME)]
        self.assertGreater(m.frame(loud), 0.8)
        # (it falls back gently, not at once)
        after = m.frame(quiet)
        self.assertTrue(0.0 < after < 1.0)

    def test_what_the_recognizer_gets(self):
        s = st.Session(1, "parakeet", True)
        f = lambda v: [v] * st.FRAME  # noqa: E731
        for _ in range(20):
            s.add(f(0.0), False)
        self.assertEqual(s.audio(True), [])
        for _ in range(10):
            s.add(f(0.5), True)
        for _ in range(20):
            s.add(f(0.0), False)
        a = s.audio(True)
        # 300 ms before the speech, the speech, 350 ms after it (not the whole second of quiet)
        self.assertEqual(len(a), (st.Session.PRE + 10 + 7) * st.FRAME)
        self.assertEqual(len(s.audio(False)), (st.Session.PRE + 30) * st.FRAME)

    def test_the_recognizer_goes_when_nobody_asks(self):
        self.assertFalse(st.model_rests(False, 1000, 1000 + st.MODEL_IDLE_S))
        self.assertTrue(st.model_rests(False, 1000, 1001 + st.MODEL_IDLE_S))
        # (never while it listens)
        self.assertFalse(st.model_rests(True, 1000, 10**6))

    def test_partials_and_the_final_words_made_ahead(self):
        s = st.Session(1, "parakeet", True)
        f = [0.1] * st.FRAME
        self.assertFalse(s.wants_partial())  # (nothing said yet)
        for _ in range(4):
            s.add(f, True)
        self.assertFalse(s.wants_partial())
        for _ in range(4):
            s.add(f, True)
        # (400 ms of speech: the words so far)
        self.assertTrue(s.wants_partial())
        s.busy, s.since_partial = True, 0
        self.assertFalse(s.wants_partial())
        s.busy, s.made, s.made_upto = False, "open", len(s.frames)
        self.assertFalse(s.reusable())
        # a pause of 250 ms: the partial that may be the final words, once
        for _ in range(st.Session.SETTLE):
            s.add(f, False)
        self.assertTrue(s.wants_partial())
        s.made, s.made_upto = "open firefox", len(s.frames)
        self.assertTrue(s.reusable())
        s.add(f, False)
        self.assertFalse(s.wants_partial())
        # speech again: not any more
        s.add(f, True)
        self.assertFalse(s.reusable())
        # (no partials asked for: none)
        n = st.Session(2, "parakeet", False)
        for _ in range(20):
            n.add(f, True)
        self.assertFalse(n.wants_partial())


class TwoMics(unittest.TestCase):
    def test_a_closed_microphones_end_isnt_the_next_ones(self):
        # (24 Dec: cancel, then listen again at once: the first recorder's
        # last word ended the second listening)
        class Mic:
            def __init__(self, q):
                self.q = q

            def close(self):
                self.q.put(("micgone", self))

        class Stdin:
            def __iter__(self):
                for r in ({"listen": 1}, {"cancel": 1}, {"listen": 2}):
                    yield json.dumps(r) + "\n"
                import time
                time.sleep(0.4)  # (the shell stays a moment, then goes)
        with mock.patch.object(st, "Mic", Mic), mock.patch.object(st, "load_vad", return_value=object()), \
                mock.patch.object(st, "load", return_value=object()), mock.patch.object(st.sys, "stdin", Stdin()):
            buf = io.StringIO()
            with redirect_stdout(buf):
                st.serve()
        self.assertNotIn("microphone stopped", buf.getvalue())


if __name__ == "__main__":
    unittest.main()
