#!/usr/bin/env python3
"""Dictation (services/Dictation.qml): speech to text on this computer.
Nothing leaves it. Two engines:
  tinyasr   TinyASR, built into tessera-ui (vendor/tinyasr; run as a program
            of its own, `tessera-ui --listen`: host/desktop's listen.rs), with
            one small file for each few languages ("packs"). The usual one:
            quicker than Whisper's small models and right more often.
  the rest  whisper.cpp (the whisper-cpp package) and one of its models:
            languages TinyASR doesn't have, and the large ones.

  dictate.py status                JSON: {"binary": path | null, "dir",
                                   "models": {name: bool (downloaded)},
                                   "engine": bool (TinyASR can run here),
                                   "packs": [downloaded], "langs": {code: pack},
                                   "sizes": {pack: MB}}
  dictate.py download MODEL [LANG] fetches a model (tinyasr: LANG's pack; "auto"
                                   English's): JSON lines {"done", "total"}
                                   (bytes), ending with {"ok", "error"}
  dictate.py remove MODEL          deletes a downloaded model: {"ok", "error"}
  dictate.py transcribe WAV MODEL LANG
                                   the words in a recording (16 kHz mono WAV):
                                   {"ok", "text", "error"}; LANG is a code
                                   ("en") or "auto". The recording is deleted.

Models live in $XDG_DATA_HOME/tessera/whisper (ggml-MODEL.bin), downloaded
from whisper.cpp's own Hugging Face repository at a pinned revision and
kept only when their size and SHA-256 match (SUMS). TinyASR's packs live in
$XDG_DATA_HOME/tessera/speech, the same way (PACKS).
"""
import hashlib
import json
import os
import re
import signal
import shutil
import subprocess
import sys
import urllib.request
import zlib


def app_dir(base):
    """Tessera's folder under base."""
    return os.path.join(base, "tessera")

# name: (label, size in MB)
MODELS = {
    "tiny": ("Tiny", 75),
    "base": ("Base", 142),
    "small": ("Small", 466),
    "medium": ("Medium", 1500),
    "large-v3-turbo": ("Large (turbo)", 1620),
}
# Each model's exact size and SHA-256 at the pinned revision below (Hugging
# Face's own LFS ids): a changed or damaged file is refused, never kept and
# handed to whisper.cpp's parser (#991). A new revision means new sums here.
REVISION = "5359861c739e955e79d9a303bcbc70fb988958b1"
SUMS = {
    "tiny": (77691713, "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"),
    "base": (147951465, "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"),
    "small": (487601967, "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"),
    "medium": (1533763059, "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208"),
    "large-v3-turbo": (1624555275, "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69"),
}
URL = "https://huggingface.co/ggerganov/whisper.cpp/resolve/" + REVISION + "/ggml-{}.bin"
# TinyASR's language packs (https://huggingface.co/TelegramMessenger/TinyASR,
# Apache-2.0): each pack's download, its size and SHA-256 at the pinned
# revision. The same version as vendor/tinyasr reads (its format changes):
# a new revision means trying it with that source first.
TINY = "tinyasr"
TINY_REVISION = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239"
TINY_URL = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/" + TINY_REVISION + "/models/{}.gz"
PACKS = {
    "am": (36730123, "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827"),
    "ar": (31288180, "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3"),
    "be": (36771925, "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744"),
    "bg-sr-hr-bs-sl-mk": (36792910, "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189"),
    "bn": (35834382, "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791"),
    "el": (35845004, "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361"),
    "en-es-it-pt": (32201841, "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"),
    "en-km": (30127841, "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590"),
    "en-ru-uk": (33400935, "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"),
    "fa": (35815690, "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f"),
    "fr-de": (32274593, "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226"),
    "gu-bn-pa-si-or-as": (38290793, "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d"),
    "he": (37799563, "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365"),
    "hi-mr-ur": (31845582, "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed"),
    "hu-fi-et": (37774766, "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353"),
    "id-ms": (31307736, "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac"),
    "ja": (38764152, "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7"),
    "ka-hy": (36813389, "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b"),
    "kk-ky": (37766858, "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12"),
    "ko": (37771646, "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0"),
    "ku": (36787158, "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8"),
    "lt-lv": (36807639, "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991"),
    "mn": (36715471, "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295"),
    "my": (35838550, "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce"),
    "nl-sv-no-da-is-af": (38278216, "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234"),
    "pl-cs-sk": (31813763, "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd"),
    "ro-sq": (36809390, "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91"),
    "ta-te-kn-ml": (38749394, "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853"),
    "tg": (36742394, "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69"),
    "th-lo": (36804870, "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8"),
    "tk": (36778359, "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967"),
    "tr-az": (31313496, "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78"),
    "tt-ba": (37754681, "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052"),
    "uz": (34192838, "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546"),
    "vi": (36794068, "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe"),
    "yue": (39728127, "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e"),
    "zh": (37248428, "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"),
}
# What every pack needs beside it: where speech is, and which language
TINY_WITH = {
    "silero_vad.onnx": (1936861, "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"),
    "tinylid.bin": (3877996, "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"),
}
# Languages in two packs: the one to use (else the first with it)
PREFER = {"en": "en-ru-uk", "bn": "bn"}
# Codes as systems give them, and what the packs call them
ALIASES = {"nb": "no", "nn": "no", "iw": "he", "in": "id", "ckb": "ku"}
# whisper.cpp's command-line tool, by the names packages give it
BINARIES = ["whisper-cli", "whisper-cpp", "whisper.cpp"]
MAGIC = b"lmgg"  # a ggml model file's first bytes


def model_dir():
    base = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    return os.path.join(app_dir(base), "whisper")


def model_path(name):
    return os.path.join(model_dir(), f"ggml-{name}.bin")


def binary():
    for b in BINARIES:
        p = shutil.which(b)
        if p:
            return p
    return None


# ── TinyASR ─────────────────────────────────────────────────────────────
def speech_dir():
    base = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    return os.path.join(app_dir(base), "speech")


def pack_path(name):
    return os.path.join(speech_dir(), name if name in TINY_WITH else name + ".tzf")


def languages():
    """{language code: its pack}"""
    out = {}
    for pack in PACKS:
        for code in pack.split("-"):
            out.setdefault(code, pack)
    out.update(PREFER)
    for code, as_ in ALIASES.items():
        out[code] = out[as_]
    return out


def pack_for(lang):
    """The pack for a language as set ("en", "pt-br", "auto": English's),
    "" when TinyASR doesn't have it."""
    lang = (lang or "auto").lower().replace("_", "-").split("-")[0]
    return languages().get("en" if lang == "auto" else lang, "")


def packs_here():
    if not all(os.path.isfile(pack_path(n)) for n in TINY_WITH):
        return []
    return [p for p in PACKS if os.path.isfile(pack_path(p))]


def engine():
    """tessera-ui, whose --listen runs TinyASR (the shell says which one it
    is; run by hand, the installed one)."""
    for p in (os.environ.get("TESSERA_UI_EXE"),
              os.path.join(os.path.dirname(speech_dir()), "bin", "tessera-ui"),
              shutil.which("tessera-ui")):
        if p and os.access(p, os.X_OK):
            return p
    return None


def listen_request(wav, lang):
    """What `tessera-ui --listen` is asked for a recording: the language's
    pack, or for "auto" every language of the packs here (it hears which)."""
    here = packs_here()
    lang = (lang or "auto").lower().replace("_", "-").split("-")[0]
    lang = ALIASES.get(lang, lang)
    if lang == "auto":
        return {"wav": wav, "langs": {c: pack_path(p) for c, p in languages().items() if p in here and c not in ALIASES}}
    pack = pack_for(lang)
    return {"wav": wav, "langs": {lang: pack_path(pack)} if pack in here else {}}


def transcribe_tiny(wav, lang, run=subprocess.run):
    exe = engine()
    if not exe:
        return {"ok": False, "text": "", "error": "Speech recognition is missing from this install. Update Tessera in Settings → Software Update."}
    ask = listen_request(wav, lang)
    if not ask["langs"]:
        return {"ok": False, "text": "", "error": "Download the speech model in Settings → Dictation."}
    try:
        r = run([exe, "--listen", speech_dir()], input=json.dumps(ask) + "\n", capture_output=True, text=True, timeout=180)
    except subprocess.TimeoutExpired:
        return {"ok": False, "text": "", "error": "That took too long. Try again."}
    try:
        said = json.loads(r.stdout.strip().splitlines()[-1])
    except (IndexError, ValueError):
        return {"ok": False, "text": "", "error": "Speech recognition stopped. Try again."}
    return {"ok": bool(said.get("ok")), "text": re.sub(r"\s+", " ", said.get("text") or "").strip(), "error": said.get("error") or ""}


def download_tiny(lang, opener=urllib.request.urlopen):
    """A language's pack, and what every pack needs, one progress for all."""
    pack = pack_for(lang)
    if not pack:
        emit({"ok": False, "error": "This speech model doesn't have that language. Choose a Whisper model for it."})
        return 1
    want = {n: v for n, v in {**TINY_WITH, pack: PACKS[pack]}.items() if not os.path.isfile(pack_path(n))}
    total, before, shown = sum(v[0] for v in want.values()), 0, -1
    os.makedirs(speech_dir(), exist_ok=True)
    part = ""
    try:
        for name, (size, sha) in want.items():
            dest = pack_path(name)
            part = dest + ".part"
            req = urllib.request.Request(TINY_URL.format(os.path.basename(dest)), headers={"User-Agent": "Tessera"})
            got, sum_, unzip = 0, hashlib.sha256(), zlib.decompressobj(31)
            with opener(req, timeout=30) as r, open(part, "wb") as f:
                while True:
                    chunk = r.read(1 << 18)
                    if not chunk:
                        break
                    got += len(chunk)
                    if got > size:
                        raise Mismatch()
                    sum_.update(chunk)
                    try:
                        f.write(unzip.decompress(chunk))
                    except zlib.error:
                        raise Mismatch() from None
                    pct = (before + got) * 100 // total
                    if pct != shown:
                        shown = pct
                        emit({"done": before + got, "total": total})
                f.write(unzip.flush())
            if got < size:
                raise Incomplete()
            if sum_.hexdigest() != sha:
                raise Mismatch()
            os.replace(part, dest)
            before += size
    except Exception as e:  # noqa: BLE001
        emit({"ok": False, "error": why_not(e)})
        return 1
    finally:
        try:
            os.unlink(part)
        except OSError:
            pass
    emit({"ok": True, "error": ""})
    return 0


def remove_tiny():
    """Every pack (one row in Settings)."""
    try:
        for n in [*PACKS, *TINY_WITH]:
            if os.path.isfile(pack_path(n)):
                os.unlink(pack_path(n))
    except OSError as e:
        return {"ok": False, "error": str(e)}
    return {"ok": True, "error": ""}


def status():
    here = packs_here()
    return {"binary": binary(), "dir": model_dir(),
            "models": {TINY: bool(here), **{m: os.path.isfile(model_path(m)) for m in MODELS}},
            "engine": bool(engine()), "packs": here, "langs": languages(),
            "sizes": {p: round(v[0] / 1e6) for p, v in PACKS.items()}}


def why_not(e):
    """A download's failure, said plainly"""
    if isinstance(e, Incomplete):
        return "The download didn't finish. Try again."
    if isinstance(e, Mismatch):
        return "The downloaded model wasn't the expected file, so it wasn't kept. Try again later."
    return "Couldn't download the model. Check your internet connection, then try again."


def emit(obj):
    print(json.dumps(obj), flush=True)


class Incomplete(Exception):
    pass


class Mismatch(Exception):
    """Whole, but not the file whose checksum is pinned."""


def download(name, opener=urllib.request.urlopen):
    if name not in MODELS:
        emit({"ok": False, "error": "unknown model"})
        return 1
    os.makedirs(model_dir(), exist_ok=True)
    dest = model_path(name)
    part = dest + ".part"
    try:
        req = urllib.request.Request(URL.format(name), headers={"User-Agent": "Tessera"})
        with opener(req, timeout=30) as r, open(part, "wb") as f:
            total = int(r.headers.get("Content-Length") or 0)
            done, shown = 0, -1
            first = b""
            sha = hashlib.sha256()
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                if not first:
                    first = chunk[:4]
                f.write(chunk)
                sha.update(chunk)
                done += len(chunk)
                pct = done * 100 // total if total else done >> 24
                if pct != shown:
                    shown = pct
                    emit({"done": done, "total": total})
        size, want = SUMS[name]
        if (total and done != total) or (first == MAGIC and done < size):
            raise Incomplete()
        if first != MAGIC or done != size or sha.hexdigest() != want:
            raise Mismatch()
        os.replace(part, dest)
    except Exception as e:  # noqa: BLE001
        emit({"ok": False, "error": why_not(e)})
        return 1
    finally:
        # (also when cancelled: Stopped below; a part can be 1.6 GB)
        try:
            os.unlink(part)
        except OSError:
            pass
    emit({"ok": True, "error": ""})
    return 0


def remove(name):
    if name not in MODELS:
        return {"ok": False, "error": "unknown model"}
    try:
        os.unlink(model_path(name))
    except FileNotFoundError:
        pass
    except OSError as e:
        return {"ok": False, "error": str(e)}
    return {"ok": True, "error": ""}


# Whisper's notes about sounds, not words: "[BLANK_AUDIO]", "(music)",
# "[ Silence ]", "*laughs*"
NOISE = re.compile(r"\[[^\]]*\]|\([^)]*\)|\*[^*]*\*")


def clean(out):
    """The words in whisper-cli's output (one segment per line)."""
    parts = []
    for line in out.splitlines():
        line = NOISE.sub("", line).strip()
        if line:
            parts.append(line)
    text = " ".join(parts)
    return re.sub(r"\s+", " ", text).strip()


def transcribe(wav, name, lang, run=subprocess.run):
    try:
        if name == TINY:
            return transcribe_tiny(wav, lang, run)
        exe = binary()
        if not exe:
            return {"ok": False, "text": "", "error": "Dictation needs whisper-cpp. Install it in Settings → Dictation."}
        if name not in MODELS or not os.path.isfile(model_path(name)):
            return {"ok": False, "text": "", "error": "Download a speech model in Settings → Dictation."}
        threads = str(max(1, min(8, (os.cpu_count() or 4) - 1)))
        cmd = [exe, "-m", model_path(name), "-f", wav, "-l", lang or "auto", "-t", threads, "-nt", "-np"]
        try:
            r = run(cmd, capture_output=True, text=True, timeout=180)
        except subprocess.TimeoutExpired:
            return {"ok": False, "text": "", "error": "That took too long. Try a smaller model."}
        if r.returncode != 0:
            last = (r.stderr or "").strip().splitlines()[-1:] or ["whisper-cli failed"]
            return {"ok": False, "text": "", "error": last[0]}
        return {"ok": True, "text": clean(r.stdout), "error": ""}
    finally:
        try:
            os.unlink(wav)  # (the recording isn't kept)
        except OSError:
            pass


class Stopped(BaseException):
    """SIGTERM (Cancel): raised so the `finally`s run, and subprocess.run
    ends whisper-cli instead of leaving it working."""


def stopped(*_):
    raise Stopped()


def main(argv):
    signal.signal(signal.SIGTERM, stopped)
    if argv[:1] == ["status"]:
        print(json.dumps(status()))
        return 0
    if len(argv) in (2, 3) and argv[:2] == ["download", TINY]:
        return download_tiny(argv[2] if len(argv) == 3 else "auto")
    if argv == ["remove", TINY]:
        r = remove_tiny()
        print(json.dumps(r))
        return 0 if r["ok"] else 1
    if len(argv) == 2 and argv[0] == "download":
        return download(argv[1])
    if len(argv) == 2 and argv[0] == "remove":
        r = remove(argv[1])
        print(json.dumps(r))
        return 0 if r["ok"] else 1
    if len(argv) == 4 and argv[0] == "transcribe":
        r = transcribe(argv[1], argv[2], argv[3])
        print(json.dumps(r))
        return 0 if r["ok"] else 1
    print(json.dumps({"ok": False, "error": "usage: dictate.py status | download MODEL [LANG] | remove MODEL | transcribe WAV MODEL LANG"}))
    return 2


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Stopped:
        sys.exit(143)
