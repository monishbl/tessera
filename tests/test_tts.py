"""tts.py (Read aloud's worker): where it keeps things, a voice's archive
checked before it's kept (size, SHA-256, no path or link out of its
folder), the loudness a 50 ms, the WAV it writes (with the pause after),
and the worker's protocol with a stand-in engine (no sherpa-onnx, no
network)."""
import hashlib
import importlib.util
import io
import json
import os
import tarfile
import tempfile
import unittest
import wave
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/tts.py"
spec = importlib.util.spec_from_file_location("tts", SCRIPT)
tp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tp)


def lines(f, *a):
    buf = io.StringIO()
    with redirect_stdout(buf):
        f(*a)
    return [json.loads(x) for x in buf.getvalue().splitlines() if x.strip()]


class Places(unittest.TestCase):
    def test_dir(self):
        with mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": "/x/tts"}):
            self.assertEqual(tp.base_dir(), "/x/tts")
            self.assertEqual(tp.model_dir("kokoro"), "/x/tts/models/kokoro-multi-lang-v1_0")
        with mock.patch.dict(os.environ, {"XDG_DATA_HOME": "/d"}, clear=False):
            os.environ.pop("TESSERA_TTS_DIR", None)
            self.assertEqual(tp.base_dir(), "/d/tessera/tts")

    def test_status_nothing_yet(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": d}):
            [s] = lines(tp.status)
            self.assertFalse(s["runtime"])
            self.assertEqual(s["models"], {"kokoro": False, "kitten": False, "piper": False})


class Archive(unittest.TestCase):
    def make(self, d, name, members):
        p = os.path.join(d, "a.tar.bz2")
        with tarfile.open(p, "w:bz2") as t:
            for n, kind in members:
                ti = tarfile.TarInfo(n)
                if kind == "link":
                    ti.type = tarfile.SYMTYPE
                    ti.linkname = "/etc/passwd"
                    t.addfile(ti)
                else:
                    data = b"x"
                    ti.size = len(data)
                    t.addfile(ti, io.BytesIO(data))
        return p

    def test_only_its_own_folder(self):
        with tempfile.TemporaryDirectory() as d:
            ok = self.make(d, "m", [("m/tokens.txt", "f")])
            with tarfile.open(ok) as t:
                self.assertEqual(len(list(tp.safe_members(t, "m"))), 1)
            for bad in ([("../evil", "f")], [("other/x", "f")], [("m/l", "link")], [("/abs", "f")]):
                p = self.make(d, "m", bad)
                with tarfile.open(p) as t, self.assertRaises(ValueError):
                    list(tp.safe_members(t, "m"))

    def test_a_damaged_download_is_not_kept(self):
        body = b"not the model"
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": d}), \
                mock.patch.dict(tp.MODELS, {"piper": ("vits-piper-x", len(body), "0" * 64)}), \
                mock.patch.object(tp.urllib.request, "urlopen", return_value=io.BytesIO(body)):
            out = lines(tp.download, "piper")
            self.assertEqual(out[-1]["ok"], False)
            self.assertFalse(os.listdir(os.path.join(d, "models")))

    def test_a_good_download_is_kept(self):
        with tempfile.TemporaryDirectory() as d, tempfile.TemporaryDirectory() as src:
            p = self.make(src, "vits-piper-x", [("vits-piper-x/tokens.txt", "f")])
            body = open(p, "rb").read()
            sha = hashlib.sha256(body).hexdigest()
            with mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": d}), \
                    mock.patch.dict(tp.MODELS, {"piper": ("vits-piper-x", len(body), sha)}), \
                    mock.patch.object(tp.urllib.request, "urlopen", return_value=io.BytesIO(body)):
                out = lines(tp.download, "piper")
                self.assertEqual(out[-1], {"ok": True, "error": ""})
                self.assertTrue(tp.have_model("piper"))
                [r] = lines(tp.remove, "piper")
                self.assertTrue(r["ok"])
                self.assertFalse(tp.have_model("piper"))

    def test_unknown_model(self):
        self.assertEqual(lines(tp.download, "nope")[-1]["ok"], False)


class CutOff(unittest.TestCase):
    """24 Dec: what an install or a download stopped halfway leaves."""

    def test_an_unpack_that_fails_leaves_no_voice(self):
        import urllib.request
        name = tp.MODELS["piper"][0]
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:bz2") as t:
            for f in ("tokens.txt", "voice.onnx"):
                info = tarfile.TarInfo(name + "/" + f)
                info.size = 3
                t.addfile(info, io.BytesIO(b"abc"))
        blob = buf.getvalue()
        real = tarfile.TarFile.extractall

        def cut(self, path, members=None, **kw):
            real(self, path, members=members[:1], **kw)
            raise OSError("No space left on device")
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": d}), \
                mock.patch.dict(tp.MODELS, {"piper": (name, len(blob), hashlib.sha256(blob).hexdigest())}), \
                mock.patch.object(urllib.request, "urlopen", side_effect=lambda *a, **k: io.BytesIO(blob)):
            with mock.patch.object(tarfile.TarFile, "extractall", cut):
                self.assertFalse(lines(tp.download, "piper")[-1]["ok"])
            self.assertFalse(tp.have_model("piper"))
            self.assertEqual(os.listdir(os.path.join(d, "models")), [])
            self.assertTrue(lines(tp.download, "piper")[-1]["ok"])
            self.assertTrue(tp.have_model("piper"))
            self.assertEqual(os.listdir(os.path.join(d, "models")), [name])

    def test_a_half_made_environment_is_made_again(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"TESSERA_TTS_DIR": d}):
            py = Path(tp.venv_python())
            py.parent.mkdir(parents=True)
            py.write_text("#!/bin/sh\nexit 1\n")
            py.chmod(0o755)
            ran = []

            def run(cmd, **kw):
                ran.append(cmd)
                return mock.Mock(returncode=1 if "--version" in cmd else 0, stderr="")
            with mock.patch.object(tp.subprocess, "run", run):
                lines(tp.install)
            self.assertTrue(any("venv" in c and "--clear" in c for c in ran), ran)


class Sound(unittest.TestCase):
    def test_levels(self):
        quiet = tp.levels_of([0.0] * 2400, 24000)
        self.assertEqual(quiet, [0.0, 0.0])
        loud = tp.levels_of([0.5, -0.5] * 1200, 24000)
        self.assertTrue(all(0.9 <= x <= 1.0 for x in loud))

    def test_the_models_own_silence_trimmed(self):
        rate = 1000
        s = [0.0] * 300 + [0.5] * 100 + [0.0] * 400
        t = tp.trim(s, rate)
        # (20 ms before, 60 ms after the sound)
        self.assertEqual(len(t), 20 + 100 + 60)
        self.assertEqual(tp.trim([0.0] * 10, rate), [0.0] * 10)

    def test_raw_pcm_with_its_pause(self):
        data, ms = tp.pcm([0.5, -0.5], 1000, 3)
        self.assertEqual(len(data), 2 * 5)
        self.assertEqual(ms, 5)

    def test_wav_with_its_pause(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "s.wav")
            ms = tp.write_wav(p, [0.1] * 2400, 24000, 200)
            self.assertEqual(ms, 300)
            with wave.open(p) as w:
                self.assertEqual((w.getnchannels(), w.getframerate(), w.getnframes()), (1, 24000, 7200))


class Worker(unittest.TestCase):
    def test_sentences_in_cancelled_out(self):
        class Audio:
            samples = [0.2] * 2400
            sample_rate = 24000

        class Engine:
            def __init__(self):
                self.said = []

            def generate(self, text, sid=0, speed=1.0):
                self.said.append((text, sid, round(speed, 2)))
                return Audio()

        eng = Engine()
        reqs = [
            {"say": "Hello there.", "id": 1, "seq": 0, "model": "kokoro", "sid": 3, "speed": 1.0, "pause": 100},
            {"cancel": 1},
            {"say": "Dropped.", "id": 1, "seq": 1, "model": "kokoro", "sid": 3},
            {"say": "New one.", "id": 2, "seq": 0, "model": "kokoro", "sid": 3, "speed": 0.9},
        ]
        stdin = io.StringIO("".join(json.dumps(r) + "\n" for r in reqs))
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d}), \
                mock.patch.object(tp, "load", return_value=eng), mock.patch.object(tp.sys, "stdin", stdin):
            # (the reader thread reads everything before the first is made: the
            # cancel drops the first id's sentences still waiting)
            out = lines(tp.serve)
        ids = [(o["id"], o["seq"]) for o in out if "pcm" in o]
        self.assertIn((2, 0), ids)
        self.assertNotIn((1, 1), ids)
        self.assertIn(("New one.", 3, 0.9), eng.said)


if __name__ == "__main__":
    unittest.main()
