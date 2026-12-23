#!/usr/bin/env python3
"""Read aloud (host/desktop tts.rs): text to speech on this computer, with
sherpa-onnx's offline TTS and one of its voice models. Nothing leaves the
computer: the runtime and the models are downloaded once, then it runs
offline on the CPU.

  tts.py status                 JSON: {"runtime": bool, "dir", "models": {id: bool}}
  tts.py install                the runtime (sherpa-onnx, pinned) into its own
                                venv: JSON lines {"words"}, ending {"ok", "error"}
  tts.py download MODEL         a voice model: JSON lines {"done", "total"}
                                (bytes), ending {"ok", "error"}
  tts.py remove MODEL           {"ok", "error"}
  tts.py serve                  the worker, the model kept loaded: JSON lines in,
                                {"say": text, "id": n, "seq": n, "model", "sid",
                                "speed", "pause": ms, "lang"}, {"cancel": n}
                                (every id up to n), {"ping": 1} (still wanted) or
                                {"warm": model, "sid", "speed"} (loaded and run
                                once: {"warm", "ok"});
                                out, one line a piece: {"id", "seq", "pcm" (raw
                                s16le mono), "rate", "ms", "synth_ms", "levels":
                                [0..1 a 50 ms]} or {"id", "seq", "error"}. It
                                ends by itself after IDLE_S without a request.
  tts.py bench OUTDIR           a sample of each downloaded model, and its
                                real-time factor: JSON lines

Everything lives in $XDG_DATA_HOME/tessera/tts ($TESSERA_TTS_DIR when set): venv/ (the runtime) and
models/<archive>/ (each kept only when its size and SHA-256 match SUMS).
"""
import hashlib
import json
import math
import os
import queue
import shutil
import struct
import subprocess
import sys
import tarfile
import threading
import time
import urllib.request
import wave

# (1.13.8: the last with espeak-ng inside, which turns the words a lexicon
# lacks into sounds; 2.0 dropped it)
RUNTIME = "sherpa-onnx==1.13.8"
# id: (archive at the sherpa-onnx tts-models release, bytes, SHA-256)
MODELS = {
    # (fp32: int8 is 2.5 times slower on a CPU, measured)
    "kokoro": ("kokoro-multi-lang-v1_0", 349886476, "60703707bc05ccd48d60e1eb723f38b07d6e474795a0b6a588d7220400e0f7a4"),
    "kitten": ("kitten-nano-en-v0_8-fp32", 63815222, "16092117bfe591ddcd58d078e1454603b8e1caea46f85653b2c2efae76bd883e"),
    "piper": ("vits-piper-en_US-amy-medium", 67223746, "9a5d1fc497f85e8022b785bff5f8105203b1e33099ee6265203efc70b0cb0264"),
}
URL = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/{}.tar.bz2"
IDLE_S = 300
FRAME_S = 0.05
THREADS = max(1, min(4, (os.cpu_count() or 2) // 2))


def base_dir():
    if os.environ.get("TESSERA_TTS_DIR"):
        return os.environ["TESSERA_TTS_DIR"]
    d = os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share")
    return os.path.join(d, "tessera", "tts")


def venv_python():
    return os.path.join(base_dir(), "venv", "bin", "python3")


def model_dir(mid):
    return os.path.join(base_dir(), "models", MODELS[mid][0])


def out(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def have_runtime():
    py = venv_python()
    if not os.path.exists(py):
        return False
    r = subprocess.run([py, "-I", "-c", "import sherpa_onnx"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return r.returncode == 0


def have_model(mid):
    d = model_dir(mid)
    return os.path.isfile(os.path.join(d, "tokens.txt"))


def status():
    out({"runtime": have_runtime(), "dir": base_dir(), "models": {m: have_model(m) for m in MODELS}})


def have_pip():
    """Is the environment there and whole (its Python runs, with pip)?"""
    try:
        return subprocess.run([venv_python(), "-I", "-m", "pip", "--version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
    except OSError:
        return False


def install():
    root = os.path.join(base_dir(), "venv")
    os.makedirs(base_dir(), exist_ok=True)
    try:
        if not have_pip():
            out({"words": "Making its own Python environment…"})
            # (--clear: one cut off halfway, or made by a Python since
            # replaced, is made anew; it failed at every try; 24 Dec)
            subprocess.run([sys.executable, "-m", "venv", "--clear", root], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        out({"words": "Downloading the speech runtime…"})
        # (wheels only: nothing is built or run from the download)
        r = subprocess.run([venv_python(), "-m", "pip", "install", "-q", "--disable-pip-version-check", "--only-binary", ":all:", RUNTIME], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        if r.returncode != 0:
            return out({"ok": False, "error": (r.stderr.strip().splitlines() or ["pip failed"])[-1][:200]})
        out({"ok": have_runtime(), "error": "" if have_runtime() else "The runtime didn't load"})
    except Exception as e:  # noqa: BLE001 (any failure is reported, not raised)
        out({"ok": False, "error": str(e)[:200]})


def safe_members(tar, root):
    """The archive's files, none outside its folder, no links (a damaged or
    hostile archive extracts nothing)."""
    for m in tar.getmembers():
        p = os.path.normpath(m.name)
        if p.startswith("..") or os.path.isabs(p) or not (p == root or p.startswith(root + os.sep)):
            raise ValueError("unexpected path in the archive")
        if not (m.isfile() or m.isdir()):
            raise ValueError("unexpected link in the archive")
        yield m


def download(mid):
    if mid not in MODELS:
        return out({"ok": False, "error": "unknown model"})
    name, size, sha = MODELS[mid]
    dest = os.path.join(base_dir(), "models")
    os.makedirs(dest, exist_ok=True)
    part = os.path.join(dest, name + ".tar.bz2.part")
    fresh = os.path.join(dest, "." + name + ".new")
    h = hashlib.sha256()
    done = 0
    try:
        with urllib.request.urlopen(URL.format(name), timeout=30) as r, open(part, "wb") as f:
            last = 0.0
            while True:
                b = r.read(1 << 16)
                if not b:
                    break
                f.write(b)
                h.update(b)
                done += len(b)
                if time.time() - last > 0.25:
                    last = time.time()
                    out({"done": done, "total": size})
        if done != size or h.hexdigest() != sha:
            os.remove(part)
            return out({"ok": False, "error": "The download didn't match: try again"})
        with tarfile.open(part, "r:bz2") as t:
            # (unpacked beside, then renamed: one cut off halfway counted as
            # downloaded, and the voice never spoke; 24 Dec)
            shutil.rmtree(fresh, ignore_errors=True)
            t.extractall(fresh, members=list(safe_members(t, name)))
        shutil.rmtree(model_dir(mid), ignore_errors=True)
        os.rename(os.path.join(fresh, name), model_dir(mid))
        shutil.rmtree(fresh, ignore_errors=True)
        os.remove(part)
        out({"done": size, "total": size})
        out({"ok": True, "error": ""})
    except Exception as e:  # noqa: BLE001
        shutil.rmtree(fresh, ignore_errors=True)
        try:
            os.remove(part)
        except OSError:
            pass
        out({"ok": False, "error": str(e)[:200]})


def remove(mid):
    if mid not in MODELS:
        return out({"ok": False, "error": "unknown model"})
    shutil.rmtree(model_dir(mid), ignore_errors=True)
    out({"ok": not have_model(mid), "error": ""})


# ── Synthesis ───────────────────────────────────────────────────────────

LEXICON = os.environ.get("TESSERA_TTS_LEXICON", "1") == "1"
# a language's espeak-ng voice (Kokoro speaks these)
# (espeak-ng's own names, as its data has them: "en" is British English)
LANGS = {"": "en-us", "en": "en-us", "en-gb": "en", "es": "es", "fr": "fr", "hi": "hi", "it": "it", "pt": "pt-br", "ja": "ja", "zh": "cmn"}
# each engine's natural speed at 1.0 (Kitten's voices are slow: measured 1.7
# times Kokoro's length for the same text)
PACE = {"kokoro": 1.0, "piper": 1.0, "kitten": 1.3}


def load(mid, lang):
    import sherpa_onnx as s  # (only in the venv)

    d = model_dir(mid)
    j = lambda f: os.path.join(d, f)  # noqa: E731
    mc = s.OfflineTtsModelConfig(num_threads=THREADS, provider="cpu")
    if mid == "kokoro":
        # (English: its lexicon, espeak-ng for the words it lacks; the
        # other languages: espeak-ng's own)
        lex = {"en": "lexicon-us-en.txt", "en-gb": "lexicon-gb-en.txt", "zh": "lexicon-zh.txt"}.get(lang or "en", "")
        code = LANGS.get(lang, "en-us")
        mc.kokoro = s.OfflineTtsKokoroModelConfig(model=j("model.onnx"), voices=j("voices.bin"), tokens=j("tokens.txt"), data_dir=j("espeak-ng-data"), dict_dir=j("dict"), lexicon=j(lex) if lex and LEXICON else "", lang=code)
    elif mid == "kitten":
        mc.kitten = s.OfflineTtsKittenModelConfig(model=j("model.fp32.onnx"), voices=j("voices.bin"), tokens=j("tokens.txt"), data_dir=j("espeak-ng-data"))
    else:
        onnx = next(f for f in os.listdir(d) if f.endswith(".onnx"))
        mc.vits = s.OfflineTtsVitsModelConfig(model=j(onnx), tokens=j("tokens.txt"), data_dir=j("espeak-ng-data"))
    tts = s.OfflineTts(s.OfflineTtsConfig(model=mc, max_num_sentences=1, silence_scale=0.2))
    # (one throwaway run: ONNX's first is several times slower than the rest)
    tts.generate("Hello there.", sid=0, speed=1.0)
    return tts


def levels_of(samples, rate):
    """The loudness a 50 ms, 0..1 (for the light and the island's wave)."""
    n = max(1, int(rate * FRAME_S))
    res = []
    for i in range(0, len(samples), n):
        w = samples[i:i + n]
        rms = math.sqrt(sum(x * x for x in w) / len(w)) if w else 0.0
        # (speech sits around 0.05–0.2 RMS: a gentle curve to 0..1)
        res.append(round(min(1.0, (rms * 6.0) ** 0.7), 3))
    return res


def trim(samples, rate):
    """The model's own silence before and after a piece cut down to a breath
    (20 ms before, 60 ms after): the pause after it is ours, by its
    punctuation, and nothing waits before the first word."""
    th = 0.012
    n = len(samples)
    a = next((i for i in range(n) if abs(samples[i]) > th), 0)
    b = next((i for i in range(n - 1, -1, -1) if abs(samples[i]) > th), n - 1)
    return samples[max(0, a - int(0.02 * rate)): min(n, b + 1 + int(0.06 * rate))]


def pcm(samples, rate, pause_ms):
    """16-bit little-endian mono, the pause after it as silence: (bytes, ms)"""
    data = list(samples) + [0.0] * int(rate * pause_ms / 1000)
    return struct.pack("<%dh" % len(data), *(int(max(-1.0, min(1.0, x)) * 32767) for x in data)), len(data) * 1000 // rate


def write_wav(path, samples, rate, pause_ms):
    data, ms = pcm(samples, rate, pause_ms)
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(data)
    return ms


def runtime_dir():
    d = os.path.join(os.environ.get("XDG_RUNTIME_DIR") or "/tmp", "tessera", "tts")
    os.makedirs(d, mode=0o700, exist_ok=True)
    return d


def serve():
    engines = {}
    jobs = queue.Queue()
    state = {"cancel": 0, "at": time.time()}

    def reader():
        for line in sys.stdin:
            try:
                m = json.loads(line)
            except ValueError:
                continue
            if "cancel" in m:
                state["cancel"] = max(state["cancel"], int(m["cancel"]))
            elif "ping" in m:
                state["at"] = time.time()
            else:
                jobs.put(m)
        jobs.put(None)

    def engine(mid, lang):
        key = (mid, lang)
        if key not in engines:
            if len(engines) >= 2:
                engines.pop(next(iter(engines)))
            engines[key] = load(mid, lang)
        return engines[key]

    def make(tts, mid, lang, text, sid, speed):
        a = tts.generate(text, sid=sid, speed=speed * PACE.get(mid, 1.0))
        return trim(list(a.samples), a.sample_rate), a.sample_rate

    threading.Thread(target=reader, daemon=True).start()
    rt = runtime_dir()
    while True:
        try:
            m = jobs.get(timeout=5)
        except queue.Empty:
            if time.time() - state["at"] > IDLE_S:
                return
            continue
        if m is None:
            return
        state["at"] = time.time()
        mid = m.get("model") or m.get("warm") or "kokoro"
        lang = m.get("lang", "") if mid == "kokoro" else ""
        try:
            tts = engine(mid, lang)
            sid, speed = int(m.get("sid", 0)), float(m.get("speed", 1.0))
            if "warm" in m:
                out({"warm": mid, "ok": True})
                continue
            i, seq = int(m.get("id", 0)), int(m.get("seq", 0))
            if i <= state["cancel"]:
                continue
            t0 = time.time()
            samples, rate = make(tts, mid, lang, m.get("say", ""), sid, speed)
            synth = int((time.time() - t0) * 1000)
            if i <= state["cancel"]:
                continue
            if not samples:
                out({"id": i, "seq": seq, "error": "nothing to say"})
                continue
            data, ms = pcm(samples, rate, int(m.get("pause", 0)))
            path = os.path.join(rt, f"say-{os.getpid()}-{i}-{seq}.pcm")
            with open(path, "wb") as f:
                f.write(data)
            out({"id": i, "seq": seq, "pcm": path, "rate": rate, "ms": ms, "synth_ms": synth, "levels": levels_of(samples, rate)})
        except Exception as e:  # noqa: BLE001
            out({"id": m.get("id", 0), "seq": m.get("seq", 0), "error": str(e)[:200]})


BENCH = [
    ("answer", "Sure! It's 18 degrees and sunny in Bengaluru right now, with a light breeze. Later this evening, there's a small chance of rain, so you might want to take an umbrella."),
    ("question", "Do you want me to open Firefox, or would you rather I search the web for it?"),
    ("list", "Here are three things to try. First, restart the router. Second, forget the network and join it again. And third, check that airplane mode is off."),
]


def bench(outdir, sids):
    os.makedirs(outdir, exist_ok=True)
    for mid in MODELS:
        if not have_model(mid):
            continue
        t0 = time.time()
        tts = load(mid, "")
        load_ms = int((time.time() - t0) * 1000)
        sid = int(sids.get(mid, 0))
        for tag, text in BENCH:
            t0 = time.time()
            a = tts.generate(text, sid=sid, speed=1.0)
            el = time.time() - t0
            samples = list(a.samples)
            dur = len(samples) / a.sample_rate
            write_wav(os.path.join(outdir, f"{mid}-{tag}.wav"), samples, a.sample_rate, 0)
            out({"model": mid, "sample": tag, "load_ms": load_ms, "audio_s": round(dur, 2), "synth_s": round(el, 2), "rtf": round(el / dur, 3), "threads": THREADS})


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
    elif cmd in ("serve", "bench"):
        # (the runtime is in the venv: run there, the same script)
        if os.path.realpath(sys.prefix) != os.path.realpath(os.path.join(base_dir(), "venv")):
            if not os.path.exists(venv_python()):
                out({"error": "The speech runtime isn't installed"})
                return 1
            os.execv(venv_python(), [venv_python(), "-I", os.path.abspath(argv[0])] + argv[1:])
        if cmd == "serve":
            serve()
        else:
            bench(argv[2] if len(argv) > 2 else ".", json.loads(argv[3]) if len(argv) > 3 else {})
    else:
        sys.stderr.write(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
