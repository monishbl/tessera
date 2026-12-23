#!/usr/bin/env python3
"""Voice commands' speech recognition (host/desktop screen/voice.rs), on this
computer: sherpa-onnx (the same runtime as Read aloud, tts.py) with a
recognizer model, Silero's voice detection for the end of speech, and a
small keyword spotter for the wake word "Hey Tessera". Nothing leaves the
computer and nothing heard is kept: the audio lives in memory while it's
listened to, then it's gone.

  stt.py status                 JSON: {"runtime": bool, "dir", "models": {id: bool}}
  stt.py install                the runtime (tts.py install: the same venv)
  stt.py download MODEL         a recognizer (with the voice detector and the
                                spotter): JSON lines {"done", "total"} (bytes),
                                ending {"ok", "error"}
  stt.py remove MODEL           {"ok", "error"}
  stt.py serve                  the worker. JSON lines in:
      {"warm": model}                          load it ahead
      {"listen": id, "model", "partials": bool, "wake": bool}
                                               open the microphone and listen (wake:
                                               begin with what followed the wake word)
      {"stop": id}                             stop listening: the final words
      {"cancel": id}                           stop listening: nothing more
      {"spot": bool}                           listen for the wake word (the mic stays
                                               open while it's on and nothing else listens)
      {"ping": 1}                              still wanted
    out:
      {"ready": model, "ms"}                   loaded
      {"id", "l": level 0..1, "v": 0|1}        each 50 ms while listening (v: speech)
      {"id", "partial": text}                  the words so far
      {"id", "final": text, "ms", "audio_ms"}  the words (ms: how long they took after the stop)
      {"wake": "hey tessera"}                  the wake word was heard
      {"id"?, "error": text}                   it couldn't (the mic, the model)
    It ends by itself after IDLE_S without a request while not listening;
    while it spots, the recognizer goes after MODEL_IDLE_S.

Everything lives in $XDG_DATA_HOME/tessera/stt ($TESSERA_STT_DIR when set):
models/<id>/ (each file kept only when its size and SHA-256 match), and
the runtime is tts.py's venv.
"""
import hashlib
import json
import math
import os
import queue
import shutil
import subprocess
import sys
import tarfile
import threading
import time
import urllib.request

RATE = 16000
FRAME = 800  # 50 ms
IDLE_S = 300
# (with the wake word on the worker stays; the recognizer, the most of its
# memory, goes after this long without a listening, as Ollama's models do)
MODEL_IDLE_S = 1800
THREADS = max(1, min(4, (os.cpu_count() or 2) // 2))
HF = "https://huggingface.co/{repo}/resolve/{rev}/{file}"

# id: {repo, rev, files: {name: (bytes, sha256)}} (Hugging Face, pinned)
MODELS = {
    "parakeet": {
        "repo": "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
        "rev": "84b478d541cdbf0c296a7ab5f1e20a6f8f998114",
        "files": {
            "encoder.int8.onnx": (652282309, "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b"),
            "decoder.int8.onnx": (7257753, "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41"),
            "joiner.int8.onnx": (1739080, "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428"),
            "tokens.txt": (9384, "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d"),
        },
    },
    "moonshine": {
        "repo": "csukuangfj/sherpa-onnx-moonshine-base-en-int8",
        "rev": "052b0798ad1bf046a140fdd4efcd9426530fa3f5",
        "files": {
            "preprocess.onnx": (14077290, "ffa630d395c5ccf76f5d4954be5b882df76aaf6491519ec01fd82ea7a3819fb2"),
            "encode.int8.onnx": (50311494, "7e38770f776f2e5583a53b052936005df2ba5c833d7e09c2a5fd796b94bf73e2"),
            "uncached_decode.int8.onnx": (122120451, "c01f4b35093bcac20d352d23a75a539e772964579f9d024a90e5e6f09cae9987"),
            "cached_decode.int8.onnx": (99983837, "2db74e51cedf64a8b1be3c8192e0bb5e4923af0e90bd9e87f8e8771873f8ea03"),
            "tokens.txt": (436688, "1165c2aeb9f72f457a83be2d459a09054f27490acd9b41bd43794dfd25e296ea"),
        },
    },
}
GH = "https://github.com/k2-fsa/sherpa-onnx/releases/download/"
KWS_ROOT = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01"
KWS_N = "epoch-12-avg-2-chunk-16-left-64.int8.onnx"
# the voice detector and the wake word's spotter, with every recognizer
# (sherpa-onnx's own releases: a file, and an archive of which these files are kept)
EXTRAS = {
    "vad": {
        "url": GH + "asr-models/silero_vad.onnx",
        "files": {"silero_vad.onnx": (643854, "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6")},
    },
    "kws": {
        "archive": (GH + "kws-models/" + KWS_ROOT + ".tar.bz2", 17626723, "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a", KWS_ROOT),
        "files": {
            "tokens.txt": (5006, "fd2ded4050a55d2b1578870ba8697d02371980217806b7558bd0a5cc60f3ba53"),
            "encoder-" + KWS_N: (4807159, "1e721676515bcd42a186979733981213c66c80db680e1cc582dfedf3be76e678"),
            "decoder-" + KWS_N: (277985, "e40ff43297abe815e8898494c17e71bba2152d9d40fa3eb803f75d0f7533329a"),
            "joiner-" + KWS_N: (163380, "eae9da0c7e1e6c6a3f4cc42d167899c388f6c6701b94cb96320e4f55df79624c"),
        },
    },
}
# "Hey Tessera" as the spotter's word pieces: each spelling a recognizer
# hears ("Hey Tessara", "He Tessora"…), its three likeliest segmentations
# with the spotter's bpe.model (sentencepiece, once), all one keyword. The
# boost and threshold were tuned on the test phrases: every clean and 15 dB
# one heard, none of 75 other phrases taken for it
# (~/tessera-verify/ai-best/voice2/stt.md)
KWS_SCORE, KWS_THRESHOLD = 2.0, 0.15
KEYWORDS = "\n".join([
    "▁HE Y ▁T ES SE RA @HEY_TESSERA",
    "▁HE Y ▁T ES S ER A @HEY_TESSERA",
    "▁HE Y ▁T ES S E RA @HEY_TESSERA",
    "▁HE Y ▁T ES S AR A @HEY_TESSERA",
    "▁HE Y ▁T ES S A RA @HEY_TESSERA",
    "▁HE Y ▁T E S S AR A @HEY_TESSERA",
    "▁HE Y ▁T ES S OR A @HEY_TESSERA",
    "▁HE Y ▁T ES S O RA @HEY_TESSERA",
    "▁HE Y ▁T E S S OR A @HEY_TESSERA",
    "▁HE Y ▁T ES ER A @HEY_TESSERA",
    "▁HE Y ▁T ES E RA @HEY_TESSERA",
    "▁HE Y ▁T E SE RA @HEY_TESSERA",
    "▁HE ▁T ES SE RA @HEY_TESSERA",
    "▁HE ▁T ES S ER A @HEY_TESSERA",
    "▁HE ▁T ES S E RA @HEY_TESSERA",
    "▁HE ▁T ES S OR A @HEY_TESSERA",
    "▁HE ▁T ES S O RA @HEY_TESSERA",
    "▁HE ▁T E S S OR A @HEY_TESSERA",
    "▁HE Y ▁T ES S RA @HEY_TESSERA",
    "▁HE Y ▁T E S S RA @HEY_TESSERA",
    "▁HE Y ▁ TE S S RA @HEY_TESSERA",
])


def base_dir():
    if os.environ.get("TESSERA_STT_DIR"):
        return os.environ["TESSERA_STT_DIR"]
    d = os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share")
    return os.path.join(d, "tessera", "stt")


def tts_dir():
    if os.environ.get("TESSERA_TTS_DIR"):
        return os.environ["TESSERA_TTS_DIR"]
    d = os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share")
    return os.path.join(d, "tessera", "tts")


def venv_python():
    return os.path.join(tts_dir(), "venv", "bin", "python3")


def model_dir(mid):
    return os.path.join(base_dir(), "models", mid)


def out(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def have_runtime():
    py = venv_python()
    if not os.path.exists(py):
        return False
    r = subprocess.run([py, "-I", "-c", "import sherpa_onnx"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return r.returncode == 0


def have(mid, table=None):
    spec = (table or MODELS)[mid]
    d = model_dir(mid)
    return all(os.path.isfile(os.path.join(d, f)) and os.path.getsize(os.path.join(d, f)) == n for f, (n, _) in spec["files"].items())


def status():
    out({"runtime": have_runtime(), "dir": base_dir(), "models": {m: have(m) and have("vad", EXTRAS) for m in MODELS}, "spotter": have("kws", EXTRAS)})


def install():
    """The runtime is Read aloud's: tts.py install, its lines passed on."""
    here = os.path.dirname(os.path.abspath(__file__))
    r = subprocess.run([sys.executable, "-I", os.path.join(here, "tts.py"), "install"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    lines = [l for l in r.stdout.splitlines() if l.strip()]
    for l in lines:
        sys.stdout.write(l + "\n")
    sys.stdout.flush()
    if not lines:
        out({"ok": False, "error": "The runtime didn't install"})


def get(url, dest, size, sha, report, done):
    """One file to dest, kept only when its size and SHA-256 match."""
    part = dest + ".part"
    h = hashlib.sha256()
    got = 0
    with urllib.request.urlopen(url, timeout=30) as r, open(part, "wb") as w:
        while True:
            b = r.read(1 << 16)
            if not b:
                break
            w.write(b)
            h.update(b)
            got += len(b)
            report(done + got)
    if got != size or h.hexdigest() != sha:
        os.remove(part)
        raise ValueError("The download didn't match: try again")
    os.replace(part, dest)


def spec_bytes(spec):
    if "archive" in spec:
        return spec["archive"][1]
    return sum(n for n, _ in spec["files"].values())


def fetch(mid, spec, done, report):
    """One model's files, checked (a file already here whole is kept); the
    bytes so far"""
    d = model_dir(mid)
    os.makedirs(d, exist_ok=True)
    if have(mid, {mid: spec}):
        return done + spec_bytes(spec)
    if "archive" in spec:
        url, size, sha, root = spec["archive"]
        tmp = os.path.join(d, "archive.tar.bz2")
        get(url, tmp, size, sha, report, done)
        try:
            with tarfile.open(tmp, "r:bz2") as t:
                for f, (n, fsha) in spec["files"].items():
                    m = t.getmember(root + "/" + f)
                    if not m.isfile() or m.size != n:
                        raise ValueError("unexpected file in the archive")
                    data = t.extractfile(m).read()
                    if hashlib.sha256(data).hexdigest() != fsha:
                        raise ValueError("The download didn't match: try again")
                    with open(os.path.join(d, f), "wb") as w:
                        w.write(data)
        finally:
            os.remove(tmp)
        return done + size
    for f, (size, sha) in spec["files"].items():
        dest = os.path.join(d, f)
        if not (os.path.isfile(dest) and os.path.getsize(dest) == size):
            url = spec["url"] if "url" in spec else HF.format(repo=spec["repo"], rev=spec["rev"], file=f)
            get(url, dest, size, sha, report, done)
        done += size
    return done


def download(mid):
    if mid not in MODELS:
        return out({"ok": False, "error": "unknown model"})
    jobs = [(mid, MODELS[mid])] + [(k, v) for k, v in EXTRAS.items()]
    total = sum(spec_bytes(s) for _, s in jobs)
    last = [0.0]

    def report(done):
        if time.time() - last[0] > 0.25:
            last[0] = time.time()
            out({"done": done, "total": total})

    try:
        done = 0
        for k, spec in jobs:
            done = fetch(k, spec, done, report)
        out({"done": total, "total": total})
        out({"ok": True, "error": ""})
    except Exception as e:  # noqa: BLE001 (any failure is reported, not raised)
        for k, spec in jobs:
            for f in list(spec["files"]) + ["archive.tar.bz2"]:
                try:
                    os.remove(os.path.join(model_dir(k), f + ".part"))
                except OSError:
                    pass
        out({"ok": False, "error": str(e)[:200]})


def remove(mid):
    if mid not in MODELS:
        return out({"ok": False, "error": "unknown model"})
    shutil.rmtree(model_dir(mid), ignore_errors=True)
    # (the last recognizer gone: the detector and the spotter go too)
    if not any(have(m) for m in MODELS):
        for k in EXTRAS:
            shutil.rmtree(model_dir(k), ignore_errors=True)
    out({"ok": not have(mid), "error": ""})


# ── Listening ───────────────────────────────────────────────────────────


def load(mid):
    import sherpa_onnx as s  # (only in the venv)

    d = model_dir(mid)
    j = lambda f: os.path.join(d, f)  # noqa: E731
    if mid == "parakeet":
        r = s.OfflineRecognizer.from_transducer(encoder=j("encoder.int8.onnx"), decoder=j("decoder.int8.onnx"), joiner=j("joiner.int8.onnx"), tokens=j("tokens.txt"), num_threads=THREADS, model_type="nemo_transducer")
    else:
        r = s.OfflineRecognizer.from_moonshine(preprocessor=j("preprocess.onnx"), encoder=j("encode.int8.onnx"), uncached_decoder=j("uncached_decode.int8.onnx"), cached_decoder=j("cached_decode.int8.onnx"), tokens=j("tokens.txt"), num_threads=THREADS)
    # (one throwaway run: ONNX's first is several times slower than the rest)
    st = r.create_stream()
    st.accept_waveform(RATE, [0.0] * RATE)
    r.decode_stream(st)
    return r


def load_vad():
    import sherpa_onnx as s

    c = s.VadModelConfig()
    c.silero_vad.model = os.path.join(model_dir("vad"), "silero_vad.onnx")
    c.silero_vad.threshold = 0.5
    c.silero_vad.min_silence_duration = 0.1
    c.silero_vad.min_speech_duration = 0.1
    c.sample_rate = RATE
    c.num_threads = 1
    return s.VadModel.create(c)


def load_spotter():
    import sherpa_onnx as s

    d = model_dir("kws")
    j = lambda f: os.path.join(d, f)  # noqa: E731
    kw = os.path.join(runtime_dir(), "keywords.txt")
    with open(kw, "w") as f:
        f.write(KEYWORDS + "\n")
    return s.KeywordSpotter(tokens=j("tokens.txt"), encoder=j("encoder-" + KWS_N), decoder=j("decoder-" + KWS_N), joiner=j("joiner-" + KWS_N), num_threads=1, keywords_file=kw, keywords_score=KWS_SCORE, keywords_threshold=KWS_THRESHOLD, max_active_paths=4)


def runtime_dir():
    d = os.path.join(os.environ.get("XDG_RUNTIME_DIR") or "/tmp", "tessera", "stt")
    os.makedirs(d, mode=0o700, exist_ok=True)
    return d


def mic_command():
    # (the benchmark's and the tests' stand-in microphone: a command that
    # writes 16 kHz mono s16le, as a JSON list)
    if os.environ.get("TESSERA_STT_MIC"):
        return json.loads(os.environ["TESSERA_STT_MIC"])
    if shutil.which("parec"):
        return ["parec", "--raw", "--format=s16le", "--channels=1", "--rate=16000", "--latency-msec=50", "-d", "@DEFAULT_SOURCE@"]
    if shutil.which("pw-cat"):
        return ["pw-cat", "--record", "--raw", "--rate", "16000", "--channels", "1", "--format", "s16", "-"]
    if shutil.which("arecord"):
        return ["arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"]
    return None


class Meter:
    """The voice's level 0..1 a frame, against the room's own (as the
    shell's VoiceMeter: the floor falls at once and rises slowly)."""

    def __init__(self):
        self.floor = None
        self.out = 0.0

    def frame(self, x):
        rms = math.sqrt(sum(v * v for v in x) / len(x)) if x else 0.0
        db = 20 * math.log10(rms) if rms > 1e-9 else -120.0
        if self.floor is None or db < self.floor:
            self.floor = max(db, -90.0)
        else:
            self.floor += min(db - self.floor, 0.25)
        t = min(1.0, max(0.0, (db - self.floor - 6.0) / 30.0))
        t = t * t * (3 - 2 * t)
        self.out = t if t >= self.out else max(t, self.out * 0.8)
        if self.out < 0.02:
            self.out = 0.0
        return round(self.out, 3)


class Mic:
    """The microphone, 50 ms frames of floats to `q` as ("frame", list)."""

    def __init__(self, q):
        cmd = mic_command()
        if not cmd:
            raise OSError("No recorder (PipeWire, PulseAudio or ALSA)")
        if shutil.which("setpriv"):
            cmd = ["setpriv", "--pdeathsig", "TERM", "--"] + cmd
        self.p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.q = q
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        n = FRAME * 2
        buf = b""
        while True:
            b = self.p.stdout.read(n - len(buf)) if self.p.stdout else b""
            if not b:
                self.q.put(("micgone", self))
                return
            buf += b
            if len(buf) >= n:
                import array
                a = array.array("h")
                a.frombytes(buf[:n])
                if sys.byteorder != "little":
                    a.byteswap()
                buf = buf[n:]
                self.q.put(("frame", [v / 32768.0 for v in a]))

    def close(self):
        try:
            self.p.terminate()
            self.p.wait(timeout=1)
        except Exception:  # noqa: BLE001
            try:
                self.p.kill()
            except Exception:  # noqa: BLE001
                pass


class Session:
    """One listening: the audio since it began (a little before the first
    speech kept), when speech was last heard, the partials: the words so
    far, worked out on a thread of their own while the frames go on (so the
    end of speech is heard on time), the last one as soon as you pause."""

    PRE = 6  # frames before the first speech kept (300 ms)
    TAIL = 8  # frames after the last speech the final words are made from
    SETTLE = 5  # frames of quiet after speech: the partial that may be the final words

    def __init__(self, sid, model, partials):
        self.id = sid
        self.model = model
        self.partials = partials
        self.frames = []
        self.first = None  # the frame where speech began
        self.last = None  # the last frame of speech
        self.partial = ""
        # (the latest partial's words, and the frames it covered)
        self.made, self.made_upto = "", -1
        self.busy = False  # a partial is being worked out…
        self.busy_upto = -1  # …from this many frames
        self.since_partial = 0
        self.decode_s = 0.2

    def wants_partial(self):
        """Time for the words so far: every so often while speaking (twice
        as long as the last took, at least 400 ms), and once as soon as the
        speech pauses (that one may well be the final words)"""
        if not self.partials or self.busy or self.first is None:
            return False
        n = len(self.frames)
        settle = self.last is not None and n - 1 - self.last >= self.SETTLE and self.made_upto <= self.last + self.SETTLE
        return settle or self.since_partial * 0.05 >= max(0.4, 2 * self.decode_s)

    def reusable(self):
        """The final words are already made: a partial covered all the speech
        and the quiet after it"""
        return self.last is not None and self.made_upto >= self.last + self.SETTLE

    def coming(self):
        """…or are being made now (waiting for them is quicker than starting again)"""
        return self.busy and self.last is not None and self.busy_upto >= self.last + self.SETTLE

    def add(self, frame, speech):
        self.frames.append(frame)
        i = len(self.frames) - 1
        if speech:
            if self.first is None:
                self.first = i
            self.last = i
        self.since_partial += 1

    def audio(self, final):
        if self.first is None:
            return []
        a = max(0, self.first - self.PRE)
        b = len(self.frames) if not final else min(len(self.frames), (self.last or 0) + self.TAIL)
        return [v for f in self.frames[a:b] for v in f]


def decode(rec, samples):
    st = rec.create_stream()
    st.accept_waveform(RATE, samples)
    rec.decode_stream(st)
    return st.result.text.strip()


def model_rests(listening, last, now):
    """Nobody has asked anything for so long that the recognizer may go
    (loaded again as the next listening starts)"""
    return not listening and now - last > MODEL_IDLE_S


def serve():
    q = queue.Queue()
    state = {"at": time.time()}
    recs = {}
    vad = None
    spotter = None
    spot_stream = None
    spot_on = False
    mic = None
    meter = Meter()
    sess = None
    # (after the wake word: what followed it, for the listening the host starts)
    after_wake = []
    vad_buf = []
    speech = False
    # (a listening stopped while its final words were being made: (session, when))
    finishing = None
    # (the recorder ended while the wake word listens, as when the sound
    # server restarts: when to open it again, and how long to wait next time)
    again, wait = 0.0, 2.0

    def reader():
        for line in sys.stdin:
            try:
                q.put(("cmd", json.loads(line)))
            except ValueError:
                continue
        q.put(("eof", None))

    def rec_for(mid):
        if mid not in recs:
            t0 = time.time()
            recs.clear()  # (one model loaded at a time)
            recs[mid] = load(mid)
            out({"ready": mid, "ms": int((time.time() - t0) * 1000)})
        return recs[mid]

    def want_mic():
        return sess is not None or spot_on

    def partial_job(rec, sid, upto, samples):
        t0 = time.time()
        try:
            text = decode(rec, samples)
        except Exception:  # noqa: BLE001
            text = None
        q.put(("made", (sid, upto, text, time.time() - t0)))

    threading.Thread(target=reader, daemon=True).start()
    while True:
        if again and time.time() >= again:
            again = 0.0
            if spot_on and mic is None:
                try:
                    mic = Mic(q)
                except OSError:
                    again, wait = time.time() + wait, min(wait * 2, 60.0)
        try:
            kind, m = q.get(timeout=min(5, max(0.05, again - time.time())) if again else 5)
        except queue.Empty:
            if not want_mic() and time.time() - state["at"] > IDLE_S:
                return
            continue
        if kind == "eof":
            if mic:
                mic.close()
            return
        if kind == "made":
            sid, upto, text, secs = m
            # (stopped while the words that are the final ones were being made)
            if finishing is not None and finishing[0].id == sid:
                done, t0 = finishing
                finishing = None
                if text is None:
                    a = done.audio(True)
                    text = decode(rec_for(done.model), a) if a else ""
                out({"id": sid, "final": text, "ms": int((time.time() - t0) * 1000), "audio_ms": len(done.audio(True)) * 1000 // RATE, "reused": True})
                continue
            if sess is not None and sess.id == sid:
                sess.busy = False
                sess.decode_s = secs
                if text is not None:
                    sess.made, sess.made_upto = text, upto
                    if text and text != sess.partial:
                        sess.partial = text
                        out({"id": sid, "partial": text})
            continue
        if kind == "micgone":
            # (only the one in use: one closed a moment ago says so too, and
            # the next listening was ended by it; 24 Dec)
            if mic is not None and m is mic:
                mic.close()
                mic = None
                if sess is not None:
                    out({"id": sess.id, "error": "The microphone stopped"})
                    sess = None
                if spot_on:
                    again, wait = time.time() + wait, min(wait * 2, 60.0)
            continue
        if kind == "cmd":
            state["at"] = time.time()
            try:
                if "warm" in m:
                    if vad is None:
                        vad = load_vad()
                    rec_for(m["warm"])
                elif "listen" in m:
                    if vad is None:
                        vad = load_vad()
                    sess = Session(int(m["listen"]), m.get("model", "parakeet"), bool(m.get("partials", True)))
                    if m.get("wake") and after_wake:
                        for f in after_wake:
                            sess.add(f, True)
                    after_wake = []
                    if mic is None:
                        mic = Mic(q)
                    rec_for(sess.model)
                elif "stop" in m or "cancel" in m:
                    sid = int(m.get("stop", m.get("cancel", 0)))
                    if sess is not None and sess.id == sid:
                        done, sess = sess, None
                        if "stop" in m:
                            t0 = time.time()
                            a = done.audio(True)
                            # (the partial made as you paused covered it all: those are the words)
                            if done.coming():
                                finishing = (done, t0)
                            else:
                                reused = done.reusable()
                                text = done.made if reused else (decode(rec_for(done.model), a) if a else "")
                                out({"id": sid, "final": text, "ms": int((time.time() - t0) * 1000), "audio_ms": len(a) * 1000 // RATE, "reused": reused})
                elif "spot" in m:
                    spot_on = bool(m["spot"])
                    if spot_on and spotter is None:
                        spotter = load_spotter()
                    if spot_on:
                        spot_stream = spotter.create_stream()
                        if mic is None:
                            mic = Mic(q)
            except Exception as e:  # noqa: BLE001
                out({"id": m.get("listen", m.get("stop", 0)), "error": str(e)[:200]})
                if "listen" in m:
                    sess = None
            if not want_mic() and mic is not None:
                mic.close()
                mic = None
            continue
        # a frame of the microphone
        frame = m
        wait = 2.0
        # (spotting for days kept the last recognizer loaded for good, 24 Dec)
        if (recs or vad is not None) and finishing is None and model_rests(sess is not None, state["at"], time.time()):
            recs.clear()
            vad, vad_buf, speech = None, [], False
        if vad is not None:
            vad_buf.extend(frame)
            w = vad.window_size()
            while len(vad_buf) >= w:
                speech = bool(vad.is_speech(vad_buf[:w]))
                del vad_buf[:w]
        if sess is not None:
            sess.add(frame, speech)
            out({"id": sess.id, "l": meter.frame(frame), "v": 1 if speech else 0})
            if sess.wants_partial() and sess.model in recs:
                sess.busy, sess.busy_upto = True, len(sess.frames)
                sess.since_partial = 0
                threading.Thread(target=partial_job, args=(recs[sess.model], sess.id, len(sess.frames), sess.audio(False)), daemon=True).start()
        elif spot_on and spot_stream is not None:
            after_wake.append(frame)
            del after_wake[:-40]
            spot_stream.accept_waveform(RATE, frame)
            while spotter.is_ready(spot_stream):
                spotter.decode_stream(spot_stream)
            r = spotter.get_result(spot_stream)
            if r:
                spotter.reset_stream(spot_stream)
                # (only what came after the word goes on to the listening)
                after_wake = []
                out({"wake": r.replace("_", " ").lower()})


def main(argv):
    cmd = argv[1] if len(argv) > 1 else ""
    if cmd == "status":
        status()
    elif cmd == "install":
        install()
    elif cmd == "download" and len(argv) > 2:
        download(argv[2])
    elif cmd == "remove" and len(argv) > 2:
        remove(argv[2])
    elif cmd == "serve":
        # (the runtime is in the venv: run there, the same script)
        if os.path.realpath(sys.prefix) != os.path.realpath(os.path.join(tts_dir(), "venv")):
            if not os.path.exists(venv_python()):
                out({"error": "The speech runtime isn't installed"})
                return 1
            os.execv(venv_python(), [venv_python(), "-I", os.path.abspath(argv[0])] + argv[1:])
        serve()
    else:
        sys.stderr.write(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
