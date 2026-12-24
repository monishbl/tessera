#!/usr/bin/env python3
"""Search's index of your own files, on this computer only: file names, the
text inside documents, the words shot-index.py read in screenshots, and
(in memory only, while Search is open) the clipboard history. Nothing here
opens a network connection, and nothing is written but the index.

  file-index.py run        brings the index up to date. The request is JSON
                           on stdin: {"db", "folders": [path], "shots": the
                           screenshot folder or null, "shot_text": its
                           words' file (shot-index.py's) or null, "changed":
                           [folder] or null (look at everything), "read":
                           false (names and removals only)}. Prints JSON
                           lines: {"dirs", "unwatched", "status"} first,
                           {"status"} now and then, at the end {"done",
                           "held", "more", "status"}; {"error"} if it can't
  file-index.py serve      answers Search. First line {"db", "cliphist",
                           "times", "state", "downloads"}, then {"id", "q"}
                           a line; prints {"id", "hits"} for the newest
  file-index.py passages   {"path", "q"} on stdin: where a file says it
  file-index.py said       {"db", "path"} on stdin: the text kept for it
  file-index.py text PATH  (its own helper) the text of an office or HTML file

The index is SQLite with FTS5, through Python's own sqlite3 module: the
shell needs Python already, a bundled SQLite would be a new C build for every
install, and a file that breaks a reader ends a helper here, never the shell.

What's left out: hidden files and folders, code and build folders, network
drives, links, keys, password stores and files named as passwords
(`skip_dir`, `secret_name`), text with a private key in it. PDFs (pdftotext,
when it's installed), office files and HTML are read by a helper with limits
on its time, memory and output. A file being read when the indexer died isn't
tried again until it changes.
"""
import html
import json
import os
import re
import resource
import selectors
import shutil
import signal
import stat
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.parse
import zipfile
from datetime import date, datetime, timedelta

try:
    import sqlite3
except ImportError:  # (Python without the sqlite package: said in Settings)
    sqlite3 = None

VERSION = 1
MAX_READ = 1024 * 1024  # bytes read of a text file
MAX_TEXT = 200_000  # characters kept of one file
MAX_PDF = 64 * 1024 * 1024  # bigger documents: their names only
MAX_FILES = 60_000
MAX_DIRS = 4000  # folders the shell is asked to watch
MAX_DEPTH = 12
MAX_DB = 400 * 1024 * 1024  # past this, names only
HELPER_TIME = 20
HELPER_MEMORY = 1024 * 1024 * 1024
RUN_TIME = 600  # then the rest in the next run
SETTLE = 3  # seconds a new file is left alone
TOO_HOT = 80  # °C

# a document's state
NAME_ONLY, READ, TRYING, FAILED, PENDING = range(5)

KINDS = {
    "text": "txt text log org rst tex csv tsv srt vtt",
    "markdown": "md markdown mdx",
    "code": "py rs c h cc cpp hpp go js ts jsx tsx java kt swift rb php pl lua sh bash fish zsh sql css scss qml slint "
            "json yaml yml toml ini conf cfg xml svelte vue nix r jl hs ml cs dart gradle cmake diff patch ipynb",
    "web": "html htm xhtml",
    "pdf": "pdf",
    "document": "docx odt doc rtf pages",
    "spreadsheet": "xlsx ods xls numbers",
    "presentation": "pptx odp ppt key",
    "image": "png jpg jpeg webp gif bmp svg avif heic heif tif tiff xcf psd raw",
    "video": "mp4 mkv webm mov avi m4v",
    "audio": "mp3 flac ogg wav m4a opus aac",
    "archive": "zip tar gz xz zst bz2 7z rar",
}
KIND_OF = {e: k for k, v in KINDS.items() for e in v.split()}
PLAIN = {"text", "markdown", "code"}
OFFICE = {"docx", "xlsx", "pptx", "odt", "ods", "odp"}

SKIP_DIRS = {"node_modules", "target", "build", "_build", "dist", "out", "obj", "venv", "env", "__pycache__", "site-packages", "vendor",
             "pods", "deriveddata", "bower_components", "password-store", "gnupg", "keyrings", "keepass", "lost+found", "$recycle.bin"}
SKIP_DIR_STARTS = ("cmake-build-", "bazel-")
SECRET_EXTS = {"pem", "p12", "pfx", "jks", "keystore", "kdbx", "kdb", "gpg", "pgp", "asc", "ovpn", "ppk", "age", "agekey", "1pux", "1pif",
               "agilekeychain", "opvault", "env", "netrc", "wallet", "der", "crt", "cer", "csr", "mobileconfig", "nmconnection"}
SECRET_NAMES = re.compile(r"^(id_(rsa|dsa|ecdsa|ed25519).*|wallet\.dat|.*_history|known_hosts|authorized_keys|credentials?|htpasswd|shadow|\d*bitwarden.*|1password.*|lastpass.*|keepass.*)$")
SECRET_WORDS = re.compile(r"(?<![a-z])(passwords?|passwd|passphrases?|credentials?|secrets?|(recovery|backup|2fa)[ _.-]*(codes?|keys?|phrases?)|seed[ _.-]*phrase|private[ _.-]*key|api[ _.-]*keys?)(?![a-z])")
PRIVATE_KEY = re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY( BLOCK)?-----")
REMOTE_FS = {"nfs", "nfs4", "cifs", "smb3", "smbfs", "9p", "virtiofs", "ceph", "afs", "coda", "lustre", "beegfs", "orangefs", "autofs"}


# ── What's left out ─────────────────────────────────────────────────────

def skip_dir(name):
    n = name.lower()
    return n.startswith(".") or n in SKIP_DIRS or n.startswith(SKIP_DIR_STARTS)


def ext_of(name):
    return name.rsplit(".", 1)[1].lower() if "." in name.lstrip(".") else ""


def secret_name(name):
    """Keys, password stores and what's named as passwords"""
    n = name.lower()
    e = ext_of(n)
    # (Keynote's .key is a key file's name too: left out)
    return e in SECRET_EXTS or e == "key" or bool(SECRET_NAMES.match(n)) or bool(SECRET_WORDS.search(n))


def skip_file(name):
    return name.startswith((".", "~$", ".~")) or name.endswith(("~", ".part", ".crdownload", ".tmp", ".swp")) or secret_name(name)


def kept_apart(names):
    """A folder that says what it is: a pass store, a cache"""
    return ".gpg-id" in names or "CACHEDIR.TAG" in names or "pyvenv.cfg" in names


def remote_mounts(text=None):
    """Mount points on the network or FUSE: they may never answer"""
    if text is None:
        try:
            with open("/proc/self/mountinfo", encoding="utf-8", errors="replace") as f:
                text = f.read()
        except OSError:
            return set()
    out = set()
    for line in text.splitlines():
        left, _, right = line.partition(" - ")
        a, b = left.split(), right.split()
        if len(a) > 4 and b and (b[0] in REMOTE_FS or b[0].startswith("fuse")):
            out.add(re.sub(r"\\([0-7]{3})", lambda m: chr(int(m.group(1), 8)), a[4]))
    return out


def under(path, folder):
    return path == folder or path.startswith(folder.rstrip("/") + "/")


def usable_roots(folders, remote):
    """The folders to look in: whole paths, none inside another, not the
    system's own or a drive on the network"""
    out = []
    for f in folders:
        if not isinstance(f, str) or not f.startswith("/") or "\0" in f:
            continue
        f = os.path.normpath(f)
        if f in ("/", "//") or any(under(f, s) for s in ("/proc", "/sys", "/dev", "/etc", "/boot", "/root")):
            continue
        if any(under(f, m) for m in remote):
            continue
        out.append(os.path.realpath(f))
    out = sorted(set(out), key=len)
    keep = []
    for f in out:
        if f != "/" and not any(under(f, k) for k in keep):
            keep.append(f)
    return keep


# ── Reading a file ──────────────────────────────────────────────────────

def clean(text):
    """Without control characters (the marks' own too) and runs of spaces"""
    text = re.sub(r"[\x00-\x08\x0b-\x1f\x7f]+", " ", text[:MAX_TEXT * 2].replace("\r\n", "\n"))
    text = re.sub(r"[ \t\u00a0]+", " ", text)
    return re.sub(r" ?\n[ \n]*", "\n", text).strip()[:MAX_TEXT]


def decode(data):
    """A text file's bytes as text; None: it isn't text"""
    if data[:2] in (b"\xff\xfe", b"\xfe\xff"):
        return data.decode("utf-16", "replace")
    if b"\0" in data[:8192]:
        return None
    text = data.decode("utf-8", "replace")
    if text.count("\ufffd") > max(3, len(text) // 200):
        text = data.decode("cp1252", "replace")
    return text


def read_plain(path):
    # (never a link, a pipe or a device: opening one can wait for ever)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return None
        return decode(f.read(MAX_READ))


def office_text(path):
    """The words in an office file's XML. No XML parser: tags are cut out, so
    entities expand to nothing and half a file reads as half a file"""
    out, room = [], 16 * 1024 * 1024
    with zipfile.ZipFile(path) as z:
        names = [i.filename for i in z.infolist()[:5000]]
        want = [n for n in names if re.fullmatch(r"word/(document|footnotes|endnotes)\.xml|xl/sharedStrings\.xml|ppt/(slides/slide|notesSlides/notesSlide)\d+\.xml|content\.xml", n)]
        want.sort(key=lambda n: (n.rsplit("/", 1)[0], len(n), n))
        for n in want[:400]:
            with z.open(n) as f:
                data = f.read(min(room, 8 * 1024 * 1024))
            room -= len(data)
            out.append(strip_tags(data.decode("utf-8", "replace")))
            if room <= 0 or sum(map(len, out)) > MAX_TEXT:
                break
    return "\n".join(out)


def strip_tags(x):
    x = re.sub(r"</(?:w:p|a:p|si|text:p|text:h|p|div|li|tr|h[1-6]|title)\s*>|<(?:w:br|w:tab|text:tab|text:line-break|br)\s*/?>", "\n", x)
    return html.unescape(re.sub(r"<[^<>]*>", "", x))


def html_text(path):
    text = read_plain(path) or ""
    return strip_tags(re.sub(r"(?is)<(script|style)\b.*?</\1\s*>", " ", text))


def limited(argv, seconds=None, most=MAX_TEXT * 4):
    """What a helper prints (no shell): at most `most` bytes in `seconds`,
    then it and what it started are killed. None: it failed or took too long"""
    seconds = seconds or HELPER_TIME

    def limits():
        resource.setrlimit(resource.RLIMIT_AS, (HELPER_MEMORY, HELPER_MEMORY))
        resource.setrlimit(resource.RLIMIT_CPU, (seconds, seconds))
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    env = {"PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": "/nonexistent"}
    try:
        p = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True, preexec_fn=limits, env=env, cwd="/")
    except OSError:
        return None
    end, got, size, full = time.monotonic() + seconds, [], 0, False
    try:
        with selectors.DefaultSelector() as sel:
            sel.register(p.stdout, selectors.EVENT_READ)
            while size < most:
                left = end - time.monotonic()
                if left <= 0 or not sel.select(left):
                    return None
                b = os.read(p.stdout.fileno(), 65536)
                if not b:
                    break
                got.append(b)
                size += len(b)
            else:
                full = True
        if not full:
            try:
                p.wait(max(0.1, end - time.monotonic()))
            except subprocess.TimeoutExpired:
                return None
    finally:
        # (its group is its own number until it's waited for)
        if p.returncode is None:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except OSError:
                pass
        p.stdout.close()
        p.wait()
    if not full and p.returncode != 0:
        return None
    return b"".join(got)[:most].decode("utf-8", "replace")


def has_text(kind, ext):
    """Whether there's something to read in it"""
    if kind in PLAIN or kind == "web" or ext in OFFICE:
        return True
    if kind == "pdf":
        return shutil.which("pdftotext") is not None
    return kind == "other" and ext == ""


def text_of(path, kind, ext):
    """A file's text ("" none in it); None: it couldn't be read"""
    try:
        size = os.lstat(path).st_size
        if kind in PLAIN or kind == "other":
            t = read_plain(path)
            t = "" if t is None else t
        elif size > MAX_PDF:
            return ""
        elif kind == "pdf":
            t = limited([shutil.which("pdftotext") or "pdftotext", "-q", "-l", "100", "-enc", "UTF-8", path, "-"])
        else:
            t = limited([sys.executable, "-I", os.path.abspath(__file__), "text", path])
    except (OSError, ValueError):
        return None
    if t is None:
        return None
    return "" if PRIVATE_KEY.search(t) else clean(t)


# ── The index ───────────────────────────────────────────────────────────

SCHEMA = """
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v);
CREATE TABLE IF NOT EXISTS dirs(path TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS docs(id INTEGER PRIMARY KEY, path TEXT UNIQUE, dir TEXT, kind TEXT, ext TEXT, size INTEGER, mtime INTEGER, ino INTEGER, state INTEGER);
CREATE INDEX IF NOT EXISTS docs_dir ON docs(dir);
CREATE INDEX IF NOT EXISTS docs_ino ON docs(ino);
CREATE INDEX IF NOT EXISTS docs_time ON docs(mtime);
CREATE INDEX IF NOT EXISTS docs_state ON docs(state);
CREATE VIRTUAL TABLE IF NOT EXISTS words USING fts5(name, body, tokenize = "unicode61 remove_diacritics 2", prefix = '2 3');
CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5vocab(words, 'row');
"""


def remove_db(db):
    for s in ("", "-wal", "-shm", "-journal"):
        try:
            os.unlink(db + s)
        except FileNotFoundError:
            pass


def open_db(db):
    """The index to write to: yours alone (0600), a broken or older one
    begun again"""
    folder = os.path.dirname(db)
    os.makedirs(folder, mode=0o700, exist_ok=True)
    os.chmod(folder, 0o700)
    for again in (False, True):
        if again:
            remove_db(db)
        # (made here, so it's never readable by others even for a moment;
        # SQLite gives its -wal and -shm the same bits)
        os.close(os.open(db, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600))
        os.chmod(db, 0o600)
        con = sqlite3.connect(db, timeout=5, isolation_level=None)
        try:
            v = con.execute("PRAGMA user_version").fetchone()[0]
            if v not in (0, VERSION):
                raise sqlite3.DatabaseError("another version")
            con.execute("PRAGMA journal_mode=WAL")
            con.execute("PRAGMA synchronous=NORMAL")
            # (what's removed is overwritten, not left in the file)
            con.execute("PRAGMA secure_delete=ON")
            con.execute("PRAGMA journal_size_limit=8388608")
            con.executescript(SCHEMA)
            try:
                con.execute("INSERT INTO words(words, rank) VALUES('secure-delete', 1)")
            except sqlite3.Error:
                pass  # (SQLite before 3.42)
            con.execute(f"PRAGMA user_version={VERSION}")
            return con
        except sqlite3.OperationalError as e:
            con.close()
            if again or "locked" in str(e):
                raise
        except sqlite3.DatabaseError:
            con.close()
            if again:
                raise
    raise sqlite3.DatabaseError("no index")


def inside(folder):
    """SQL bounds for the paths in a folder ("0" is the letter after "/")"""
    return folder.rstrip("/") + "/", folder.rstrip("/") + "0"


def drop(con, ids):
    for i in ids:
        con.execute("DELETE FROM words WHERE rowid=?", (i,))
        con.execute("DELETE FROM docs WHERE id=?", (i,))


def list_dir(folder):
    """(files [(name, stat)], subfolders [name]) that may be indexed; None:
    it's gone, or keeps itself apart"""
    try:
        with os.scandir(folder) as it:
            entries = list(it)
    except OSError:
        return None
    if kept_apart({e.name for e in entries}):
        return None
    files, dirs = [], []
    for e in entries:
        try:
            e.name.encode("utf-8")
            if e.is_symlink():
                continue
            if e.is_dir(follow_symlinks=False):
                if not skip_dir(e.name):
                    dirs.append(e.name)
            elif e.is_file(follow_symlinks=False) and not skip_file(e.name):
                files.append((e.name, e.stat(follow_symlinks=False)))
        except (OSError, UnicodeError):
            continue
    return files, sorted(dirs)


class Indexer:
    def __init__(self, req, say=None, held=None):
        self.remote = remote_mounts()
        self.roots = usable_roots(req.get("folders") or [], self.remote)
        shots = req.get("shots")
        self.shots = (usable_roots([shots], self.remote) or [None])[0] if shots else None
        self.shots_as = str(shots or "").rstrip("/")  # (as shot-index.py writes it: perhaps through a link)
        self.shot_text = req.get("shot_text")
        self.changed = req.get("changed")
        self.may_read = req.get("read", True)
        self.say = say or (lambda v: None)
        self.held = held or too_busy
        self.con = open_db(req["db"])
        self.db = req["db"]
        self.count = 0

    # Which folders to look in, and what's in them now

    def allowed(self, folder):
        """A folder the indexer would have come to by itself"""
        if self.shots and folder == self.shots:
            return True
        for r in self.roots:
            if under(folder, r):
                rest = folder[len(r):].strip("/")
                parts = rest.split("/") if rest else []
                return len(parts) <= MAX_DEPTH and not any(skip_dir(p) for p in parts) and not any(under(folder, m) for m in self.remote)
        return False

    def walk(self, root, depth=0):
        """Every folder from `root` down: (folder, its files)"""
        todo = [(root, depth)]
        while todo:
            folder, d = todo.pop(0)
            if folder in self.remote:
                continue
            got = list_dir(folder)
            if got is None:
                continue
            yield folder, got[0]
            # (the screenshot folder: its own pictures, as shot-index.py)
            if d < MAX_DEPTH and not (folder == self.shots and not any(under(folder, r) for r in self.roots)):
                todo += [(os.path.join(folder, n), d + 1) for n in got[1]]

    def look(self):
        """What there is now against what's known: gone ones out, moved ones
        renamed, new and changed ones to be read"""
        con = self.con
        self.count = con.execute("SELECT count(*) FROM docs").fetchone()[0]
        found, folders, gone_dirs, whole = {}, [], [], self.changed is None

        def take(folder, files):
            folders.append(folder)
            for name, st in files:
                found[os.path.join(folder, name)] = st

        if whole:
            for root in dict.fromkeys(self.roots + ([self.shots] if self.shots else [])):
                for folder, files in self.walk(root):
                    take(folder, files)
                    if len(found) > MAX_FILES:
                        break
            known = {p: (i, s, m) for i, p, s, m in con.execute("SELECT id, path, size, mtime FROM docs")}
        else:
            known = {}
            for folder in dict.fromkeys(self.changed):
                if not isinstance(folder, str) or not self.allowed(folder):
                    continue
                for i, p, s, m in con.execute("SELECT id, path, size, mtime FROM docs WHERE dir=?", (folder,)):
                    known[p] = (i, s, m)
                got = list_dir(folder)
                if got is None:
                    gone_dirs.append(folder)
                    continue
                take(folder, got[0])
                if folder == self.shots and not any(under(folder, r) for r in self.roots):
                    continue
                a, b = inside(folder)
                was = {p[len(a):].split("/")[0] for (p,) in con.execute("SELECT path FROM dirs WHERE path>? AND path<?", (a, b))}
                now = set(got[1])
                gone_dirs += [a + n for n in was - now]
                for n in sorted(now - was):
                    for f, files in self.walk(a + n, a.count("/")):
                        take(f, files)
            for d in gone_dirs:
                a, b = inside(d)
                for i, p, s, m in con.execute("SELECT id, path, size, mtime FROM docs WHERE path>? AND path<?", (a, b)):
                    known[p] = (i, s, m)

        con.execute("BEGIN")
        for path, st in found.items():
            old = known.pop(path, None)
            if old is None and not whole:
                r = con.execute("SELECT id, size, mtime FROM docs WHERE path=?", (path,)).fetchone()
                old = tuple(r) if r else None
            if old is None:
                # (a moved file's old row is this one now: it doesn't go)
                known.pop(self.add(path, st), None)
            elif old[1:] != (st.st_size, st.st_mtime_ns):
                self.reread(old[0], path, st)
        drop(con, [v[0] for v in known.values()])
        if whole:
            con.execute("DELETE FROM dirs")
        for d in gone_dirs:
            con.execute("DELETE FROM dirs WHERE path=? OR (path>? AND path<?)", (d, *inside(d)))
        con.executemany("INSERT OR IGNORE INTO dirs VALUES(?)", [(f,) for f in folders])
        con.execute("COMMIT")

    def kind(self, path):
        e = ext_of(os.path.basename(path))
        k = KIND_OF.get(e, "other")
        if k == "image" and self.shots and os.path.dirname(path) == self.shots:
            k = "shot"
        return k, e

    def add(self, path, st):
        k, e = self.kind(path)
        name, folder = os.path.basename(path), os.path.dirname(path)
        # (moved or renamed: the same file, its old place empty; its text stays)
        for i, old in self.con.execute("SELECT id, path FROM docs WHERE ino=? AND mtime=? AND size=?", (st.st_ino, st.st_mtime_ns, st.st_size)).fetchall():
            if not os.path.lexists(old) and ext_of(os.path.basename(old)) == e:
                self.con.execute("UPDATE docs SET path=?, dir=?, kind=? WHERE id=?", (path, folder, k, i))
                self.con.execute("UPDATE words SET name=? WHERE rowid=?", (name, i))
                return old
        if self.count >= MAX_FILES:
            return None
        self.count += 1
        state = PENDING if k != "shot" and has_text(k, e) else NAME_ONLY
        i = self.con.execute("INSERT INTO docs(path, dir, kind, ext, size, mtime, ino, state) VALUES(?,?,?,?,?,?,?,?)", (path, folder, k, e, st.st_size, st.st_mtime_ns, st.st_ino, state)).lastrowid
        self.con.execute("INSERT INTO words(rowid, name, body) VALUES(?,?,'')", (i, name))
        return None

    def reread(self, i, path, st):
        k, e = self.kind(path)
        state = PENDING if k != "shot" and has_text(k, e) else NAME_ONLY
        self.con.execute("UPDATE docs SET size=?, mtime=?, ino=?, kind=?, state=? WHERE id=?", (st.st_size, st.st_mtime_ns, st.st_ino, k, state, i))

    def shot_words(self):
        """Screenshots' words, from the file shot-index.py keeps (tesseract
        reads each once, there); none with that search turned off"""
        shots = {}
        if self.shots and self.shot_text:
            try:
                with open(self.shot_text, encoding="utf-8") as f:
                    shots = json.load(f).get("shots") or {}
            except (OSError, ValueError, AttributeError):
                shots = {}
        self.con.execute("BEGIN")
        for i, path, state in self.con.execute("SELECT id, path, state FROM docs WHERE kind='shot'").fetchall():
            e = shots.get(path) or shots.get(self.shots_as + "/" + os.path.basename(path))
            t = clean(e["t"]) if isinstance(e, dict) and isinstance(e.get("t"), str) else ""
            was = self.con.execute("SELECT body FROM words WHERE rowid=?", (i,)).fetchone()
            if was is None or was[0] != t:
                self.con.execute("UPDATE words SET body=? WHERE rowid=?", (t, i))
            if state != (READ if t else NAME_ONLY):
                self.con.execute("UPDATE docs SET state=? WHERE id=?", (READ if t else NAME_ONLY, i))
        self.con.execute("COMMIT")

    # Reading, a little at a time

    def full(self):
        n = self.con.execute("PRAGMA page_count").fetchone()[0] - self.con.execute("PRAGMA freelist_count").fetchone()[0]
        return n * self.con.execute("PRAGMA page_size").fetchone()[0] > MAX_DB

    def read(self):
        """The files still to be read, newest first: (held, more)"""
        con = self.con
        con.execute("UPDATE docs SET state=? WHERE state=?", (FAILED, TRYING))
        end, said, checked = time.monotonic() + RUN_TIME, time.monotonic(), 0.0
        more = False
        for i, path, k, e, mtime in con.execute("SELECT id, path, kind, ext, mtime FROM docs WHERE state=? ORDER BY mtime DESC", (PENDING,)).fetchall():
            now = time.monotonic()
            if now > end:
                return False, True
            if now - checked > 5:
                checked = now
                if self.held():
                    return True, True
                if self.full():
                    con.execute("UPDATE docs SET state=? WHERE state=?", (NAME_ONLY, PENDING))
                    return False, False
            if 0 <= time.time() - mtime / 1e9 < SETTLE:
                more = True
                continue
            # (noted first: if it takes the indexer down, it isn't tried again)
            con.execute("UPDATE docs SET state=? WHERE id=?", (TRYING, i))
            t = text_of(path, k, e)
            con.execute("BEGIN")
            con.execute("UPDATE words SET body=? WHERE rowid=?", (t or "", i))
            con.execute("UPDATE docs SET state=? WHERE id=?", (FAILED if t is None else READ if t else NAME_ONLY, i))
            con.execute("COMMIT")
            if now - said > 10:
                said = now
                self.say({"status": self.status()})
            time.sleep(min(2.0, max(0.005, 2 * (time.monotonic() - now))))
        return False, more

    def status(self):
        one = lambda q, *a: self.con.execute(q, a).fetchone()[0]
        size = 0
        for s in ("", "-wal"):
            try:
                size += os.stat(self.db + s).st_size
            except OSError:
                pass
        return {"files": one("SELECT count(*) FROM docs WHERE kind!='shot'"), "read": one("SELECT count(*) FROM docs WHERE kind!='shot' AND state=?", READ),
                "shots": one("SELECT count(*) FROM docs WHERE kind='shot' AND state=?", READ), "left": one("SELECT count(*) FROM docs WHERE state=?", PENDING),
                "bytes": size, "updated": int(time.time()), "full": self.full(), "pdf": shutil.which("pdftotext") is not None}

    def run(self):
        try:
            return self.up_to_date()
        finally:
            self.con.close()

    def up_to_date(self):
        self.look()
        self.shot_words()
        held, more = (False, False)
        # (the folders at once: watched while the reading goes on)
        self.say({**self.watched(), "status": self.status()})
        if self.may_read:
            held, more = self.read()
        return {"done": True, "held": held, "more": more, "status": self.status()}

    def watched(self):
        dirs = [p for (p,) in self.con.execute("SELECT path FROM dirs ORDER BY length(path) - length(replace(path, '/', '')), path LIMIT ?", (MAX_DIRS + 1,))]
        return {"dirs": dirs[:MAX_DIRS], "unwatched": len(dirs) > MAX_DIRS}


def too_busy(power="/sys/class/power_supply", thermal="/sys/class/thermal", hwmon="/sys/class/hwmon", profile="/sys/firmware/acpi/platform_profile"):
    """Now isn't the time: hot, in power saver, or a low battery in use"""
    def read(*p):
        try:
            with open(os.path.join(*p), encoding="utf-8", errors="replace") as f:
                return f.read().strip()
        except OSError:
            return ""

    def names(d):
        try:
            return sorted(os.listdir(d))
        except OSError:
            return []
    if read(profile) in ("low-power", "quiet"):
        return True
    for z in names(thermal):
        kind, t = read(thermal, z, "type"), read(thermal, z, "temp")
        if any(w in kind for w in ("pkg", "cpu", "x86")) and t.lstrip("-").isdigit() and TOO_HOT * 1000 <= int(t) < 150_000:
            return True
    # (AMD's is a sensor, not a thermal zone)
    for m in names(hwmon):
        t = read(hwmon, m, "temp1_input")
        if read(hwmon, m, "name") in ("k10temp", "zenpower", "coretemp") and t.isdigit() and TOO_HOT * 1000 <= int(t) < 150_000:
            return True
    for b in names(power):
        if read(power, b, "type") == "Battery" and read(power, b, "scope") != "Device" and read(power, b, "status") == "Discharging":
            c = read(power, b, "capacity")
            if c.isdigit() and int(c) < 30:
                return True
    return False


# ── What's typed ────────────────────────────────────────────────────────

IMAGES = {"image", "shot"}
TYPES = {
    "pdf": {"pdf"}, "pdfs": {"pdf"},
    "document": {"document", "pdf", "text", "markdown"}, "documents": {"document", "pdf", "text", "markdown"}, "doc": {"document"}, "docs": {"document"},
    "word": {"document"}, "docx": {"document"},
    "spreadsheet": {"spreadsheet"}, "spreadsheets": {"spreadsheet"}, "excel": {"spreadsheet"}, "xlsx": {"spreadsheet"},
    "presentation": {"presentation"}, "presentations": {"presentation"}, "slides": {"presentation"}, "powerpoint": {"presentation"}, "pptx": {"presentation"},
    "image": IMAGES, "images": IMAGES, "picture": IMAGES, "pictures": IMAGES, "photo": IMAGES, "photos": IMAGES,
    "video": {"video"}, "videos": {"video"}, "audio": {"audio"}, "music": {"audio"},
    "text": {"text", "markdown"}, "markdown": {"markdown"}, "code": {"code"}, "archive": {"archive"}, "zip": {"archive"},
}
SHOTS = {"screenshot", "screenshots"}
CLIPS = {"copied", "clipboard"}
FILLERS = {"a", "an", "the", "in", "on", "from", "of", "my", "with", "about", "file", "files", "that", "says", "saying", "containing", "since", "i", "to"}
# one word that's a filter by itself (else it's looked for as a word)
ALONE = SHOTS | CLIPS | {"pdf", "pdfs"}
DAYS = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"]
MONTHS = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"]


class Want:
    """What a search asks for: words (all of them), phrases, and filters"""

    def __init__(self, words=(), phrases=()):
        self.words, self.phrases = list(words), list(phrases)
        self.kinds = None
        self.source = None  # "shot", "clip" or None (anywhere)
        self.downloads = False
        self.after = self.before = None  # seconds; before isn't included

    def filtered(self):
        return bool(self.kinds or self.source or self.downloads or self.after is not None or self.before is not None)

    def terms(self):
        out = []
        for w in self.words:
            out += tokens(w)
        return out


def tokens(text):
    return re.findall(r"[^\W_]+", text.lower())


def when(w, i, today):
    """A date said at w[i]: (words used, first day, day after the last)"""
    at = lambda k: w[i + k] if i + k < len(w) else ""
    before = w[i - 1] if i else ""
    day = timedelta(days=1)
    x = w[i]
    monday = today - timedelta(days=today.weekday())
    first = today.replace(day=1)

    def month(y, m):
        # ("since March": up to now)
        return date(y, m, 1), today + day if before == "since" else date(y + m // 12, m % 12 + 1, 1)
    named = lambda s: next((k for k, n in enumerate(MONTHS) if s == n or (len(s) == 3 and n.startswith(s)) or s == "sept" and k == 8), None)
    if x == "today":
        return 1, today, today + day
    if x == "yesterday":
        return 1, today - day, today
    unit = {"day": 1, "days": 1, "week": 7, "weeks": 7, "month": 30, "months": 30, "year": 365, "years": 365}
    if x.isdigit() and 0 < len(x) < 4 and at(1) in unit and at(2) == "ago":
        n = int(x) * unit[at(1)]
        d = today - timedelta(days=n)
        # (weeks and months ago: about then)
        s = {1: 0, 7: 3, 30: 15, 365: 182}[unit[at(1)]]
        return 3, d - s * day, d + (s + 1) * day
    if x in ("last", "past", "previous", "this"):
        if x != "this" and at(1).isdigit() and 0 < len(at(1)) < 4 and at(2) in unit:
            return 3, today - timedelta(days=int(at(1)) * unit[at(2)]), today + day
        if at(1) == "week":
            if x == "past":
                return 2, today - 7 * day, today + day
            return (2, monday, monday + 7 * day) if x == "this" else (2, monday - 7 * day, monday)
        if at(1) == "month":
            if x == "past":
                return 2, today - 30 * day, today + day
            if x == "this":
                return 2, *month(today.year, today.month)
            p = first - day
            return 2, *month(p.year, p.month)
        if at(1) == "year":
            if x == "past":
                return 2, today - 365 * day, today + day
            y = today.year - (x != "this")
            return 2, date(y, 1, 1), date(y + 1, 1, 1)
        if at(1) in DAYS:
            back = (today.weekday() - DAYS.index(at(1))) % 7
            d = today - (back or (0 if x == "this" else 7)) * day
            return 2, d, d + day
        if named(at(1)) is not None:
            m = named(at(1))
            return 2, *month(today.year - (m + 1 > today.month or (x != "this" and m + 1 == today.month)), m + 1)
    if x in DAYS:
        d = today - ((today.weekday() - DAYS.index(x)) % 7) * day
        return 1, d, today + day if before == "since" else d + day
    said = before in ("in", "from", "since")
    m = named(x)
    if m is not None:
        if re.fullmatch(r"(19|20)\d\d", at(1)):
            return 2, *month(int(at(1)), m + 1)
        if said or len(x) > 4 and x != "march":
            return 1, *month(today.year - (m + 1 > today.month), m + 1)
    if said and re.fullmatch(r"(19|20)\d\d", x):
        return 1, date(int(x), 1, 1), today + day if before == "since" else date(int(x) + 1, 1, 1)
    return None


def parse(text, now=None):
    """"screenshot invoice", "pdf last week", "copied yesterday" → a Want"""
    now = time.time() if now is None else now
    today = datetime.fromtimestamp(now).date()
    text = text[:300]
    phrases = [p for p in re.findall(r'"([^"]+)"', text) if tokens(p)]
    w = re.sub(r'"[^"]*"?', " ", text.lower()).replace("screen shot", "screenshot").split()
    w = [x.strip(".,;:!?()") for x in w]
    w = [x for x in w if x]
    want = Want(phrases=phrases)
    if len(w) == 1 and not phrases and w[0] not in ALONE:
        want.words = w
        return want
    stamp = lambda d: datetime(d.year, d.month, d.day).timestamp()
    i, rest = 0, []
    while i < len(w):
        x = w[i]
        try:
            d = when(w, i, today) if want.after is None else None
        except (ValueError, OverflowError):
            d = None
        if d:
            i += d[0]
            want.after, want.before = stamp(d[1]), stamp(d[2])
            continue
        if x in SHOTS and want.source is None:
            want.source = "shot"
        elif x in CLIPS and want.source is None:
            want.source = "clip"
        elif x == "downloaded":
            want.downloads = True
        elif x in TYPES and want.kinds is None:
            want.kinds = set(TYPES[x])
        else:
            rest.append(x)
        i += 1
    if want.filtered():
        kept = [x for x in rest if x not in FILLERS]
        rest = kept
    want.words = rest
    return want


def literal(text):
    """Every word as a word"""
    return Want([x for x in re.sub(r'"', " ", text[:300].lower()).split()])


# ── Finding ─────────────────────────────────────────────────────────────

class Late(Exception):
    pass


def match_of(want):
    """The FTS5 query: each word, or a word that starts with it; quoted, so
    nothing typed is syntax"""
    parts = ['"%s"' % t if len(t) < 2 else '"%s"*' % t for t in want.terms()[:12]]
    parts += ['"%s"' % " ".join(tokens(p)) for p in want.phrases[:4]]
    return " ".join(parts)


def rows(con, sql, args, seconds, newer=None):
    """A query's rows, as many as come in time"""
    end = time.monotonic() + seconds
    con.set_progress_handler(lambda: int(time.monotonic() > end or (newer is not None and newer())), 2000)
    out, whole = [], True
    try:
        for r in con.execute(sql, args):
            out.append(r)
    except sqlite3.OperationalError as e:
        if "interrupt" not in str(e):
            raise
        whole = False
    finally:
        con.set_progress_handler(None, 0)
    return out, whole


def recency(age):
    """1 now, about a third in a month and a half"""
    return 2.0 ** (-max(0.0, age) / (30 * 86400))


def score(rel, name, terms, age):
    """How well it matches (rel 0..1 beside the best), more when its name
    has the words, and the newer the better"""
    t = tokens(name)
    in_name = sum(any(x.startswith(q) for x in t) for q in terms) / len(terms) if terms else 0.0
    whole = 0.15 if terms and t[:len(terms)] == terms else 0.0
    return 0.5 * rel + 0.4 * in_name + whole + 0.35 * recency(age)


def words_matcher(con, want, limit, now, newer=None, only=None, budget=0.035):
    """[(score, id, path, kind, mtime s)] for one source ("file", "shot")"""
    cond, args = [], []
    if only == "shot":
        cond.append("d.kind='shot'")
    elif only == "file":
        cond.append("d.kind!='shot'")
    if want.kinds:
        cond.append("d.kind IN (%s)" % ",".join("?" * len(want.kinds)))
        args += sorted(want.kinds)
    if want.downloads and want.downloads is not True:
        a, b = inside(want.downloads)
        cond.append("d.path>? AND d.path<?")
        args += [a, b]
    if want.after is not None:
        cond.append("d.mtime>=?")
        args.append(int(want.after * 1e9))
    if want.before is not None:
        cond.append("d.mtime<?")
        args.append(int(want.before * 1e9))
    m = match_of(want)
    tail = "".join(" AND " + c for c in cond)
    cols = "d.id, d.path, d.kind, d.mtime"
    if not m:
        if not cond or not want.filtered():
            return []
        got, _ = rows(con, f"SELECT {cols}, 0 FROM docs d WHERE 1{tail} ORDER BY d.mtime DESC LIMIT ?", [*args, limit], budget, newer)
        return [(recency(now - t / 1e9), i, p, k, t / 1e9) for i, p, k, t, _ in got]
    base = f"FROM words JOIN docs d ON d.id=words.rowid WHERE words MATCH ?{tail}"
    got, whole = rows(con, f"SELECT {cols}, bm25(words, 6.0, 1.0) r {base} ORDER BY r LIMIT 80", [m, *args], budget, newer)
    if not whole and not got:
        # (a word half your files have: the newest added, unranked, in time)
        got, _ = rows(con, f"SELECT {cols}, -1.0 {base} ORDER BY words.rowid DESC LIMIT 80", [m, *args], budget / 2, newer)
    best = min((r[4] for r in got), default=-1.0) or -1.0
    terms = want.terms()
    out = [(score(r / best, os.path.basename(p), terms, now - t / 1e9), i, p, k, t / 1e9) for i, p, k, t, r in got]
    out.sort(key=lambda x: (-x[0], x[2]))
    return out[:limit]


# Each takes (con, want, limit, now, newer, only) and gives scored rows. A
# search by meaning (a small text-embedding model, its vectors in a table
# beside docs) is one more of these: `find` takes each file's best score.
MATCHERS = [words_matcher]


def find(con, want, limit, now, newer=None, only=None):
    best = {}
    for m in MATCHERS:
        for hit in m(con, want, limit, now, newer, only):
            if hit[1] not in best or hit[0] > best[hit[1]][0]:
                best[hit[1]] = hit
    return sorted(best.values(), key=lambda x: (-x[0], x[2]))[:limit]


def fold(text):
    """Lower case without accents, letter for letter"""
    out = []
    for c in text:
        d = unicodedata.normalize("NFD", c)[0].lower()
        out.append(d if len(d) == 1 else c)
    return "".join(out)


def one_edit(a, b):
    """One letter wrong, missing, extra, or two beside each other swapped"""
    if a == b:
        return True
    if abs(len(a) - len(b)) > 1:
        return False
    i = 0
    while i < min(len(a), len(b)) and a[i] == b[i]:
        i += 1
    if len(a) == len(b):
        return a[i + 1:] == b[i + 1:] or (a[i:i + 2] == b[i:i + 2][::-1] and a[i + 2:] == b[i + 2:])
    return a[i + 1:] == b[i:] if len(a) > len(b) else a[i:] == b[i + 1:]


def near_word(con, term, newer=None):
    """The word you have that's one slip from what was typed (4+ letters,
    the first one right), the most used; None: it's there as it is, or none"""
    t = fold(term)
    if len(t) < 4 or t.isdigit() or ord(t[0]) > 0xFFFF:
        return None
    if rows(con, "SELECT 1 FROM terms WHERE term>=? AND term<? LIMIT 1", (t, t + "\U0010ffff"), 0.01, newer)[0]:
        return None
    got, _ = rows(con, "SELECT term, doc FROM terms WHERE term>=? AND term<? AND length(term) BETWEEN ? AND ?", (t[0], chr(ord(t[0]) + 1), len(t) - 1, len(t) + 1), 0.03, newer)
    near = [(n, w) for w, n in got if one_edit(t, w)]
    return max(near)[1] if near else None


def corrected(con, want, newer=None):
    """The search with slips put right; None: nothing to put right"""
    out, any_ = [], False
    for t in want.terms():
        n = near_word(con, t, newer)
        any_ |= n is not None
        out.append(n or t)
    if not any_:
        return None
    w = Want(out, want.phrases)
    w.kinds, w.source, w.downloads, w.after, w.before = want.kinds, want.source, want.downloads, want.after, want.before
    return w


# ── The words in context ────────────────────────────────────────────────

def places(body, terms, most=200):
    """Where words starting with a term are: [(from, to)] in order"""
    low = body.lower()
    if len(low) != len(body):
        low = "".join(c.lower() if len(c.lower()) == 1 else c for c in body)

    def scan(low):
        out = []
        for t in dict.fromkeys(terms):
            at = low.find(t)
            n = 0
            while at >= 0 and n < most:
                if at == 0 or not (low[at - 1].isalnum()):
                    out.append((at, at + len(t)))
                    n += 1
                at = low.find(t, at + len(t))
        return out
    out = scan(low)
    if not out and not body.isascii():
        out = scan(fold(body[:20_000]))
    out.sort()
    keep = []
    for a, b in out:
        if keep and a < keep[-1][1]:
            continue
        keep.append((a, b))
    return keep


def passage(body, found, at, around=60):
    """A line about found[at], on word boundaries: (text, [[from, to]])"""
    a0, b0 = found[at]
    a, b = max(0, a0 - around // 2), min(len(body), b0 + around)
    if a > 0:
        sp = re.search(r"\s", body[a:a0])
        a = a + sp.end() if sp else a
    if b < len(body):
        cut = max(body.rfind(" ", b0, b), body.rfind("\n", b0, b))
        b = cut if cut > b0 else b
    out, marks, i = "…" if a > 0 else "", [], a
    inside_ = [(x, y) for x, y in found if x >= a and y <= b]
    for x, y in inside_:
        out += re.sub(r"\s", " ", body[i:x])
        s = len(out)
        out += body[x:y]
        marks.append([s, len(out)])
        i = y
    out += re.sub(r"\s", " ", body[i:b]) + ("…" if b < len(body) else "")
    return out, marks


def best_passage(body, terms):
    """The line where most of the words come together"""
    found = places(body, terms)
    if not found:
        return "", []
    best, top = 0, -1
    for i, (a, _) in enumerate(found):
        words = {body[x:y].lower() for x, y in found[i:i + 12] if x < a + 80}
        if len(words) > top:
            best, top = i, len(words)
    return passage(body, found, best)


def passages(body, terms, most=8):
    """Where a file says it: lines that don't overlap"""
    found, out, past = places(body, terms), [], -1
    for i, (a, b) in enumerate(found):
        if a < past:
            continue
        text, marks = passage(body, found, i, 160)
        out.append({"text": text, "marks": marks})
        past = b + 160
        if len(out) == most:
            break
    return out


# ── The clipboard, in memory ────────────────────────────────────────────

class Clips:
    """The clipboard history as it's kept already (cliphist's: it leaves out
    what an app marks as a password), in memory while Search is open: never
    written again anywhere, and what you delete there is gone here"""

    def __init__(self, setup):
        self.con = sqlite3.connect(":memory:", isolation_level=None, check_same_thread=False)
        self.con.executescript(SCHEMA)
        self.ids = {}
        self.later = []
        self.db = setup.get("cliphist") or ""
        times = self.json(setup.get("times"))
        pins = self.json(setup.get("state")).get("clipPins")
        pinned = []
        for p in pins if isinstance(pins, list) else []:
            t = p.get("text") if isinstance(p, dict) else None
            if isinstance(t, str) and t.strip():
                pinned.append(" ".join(t.split()))
                self.add(None, t, 0)
        for line in self.run(["list"]).splitlines()[:200]:
            i, tab, t = line.partition("\t")
            if not tab or not i.isdigit() or t.startswith("[[ binary data"):
                continue
            head = " ".join(t.split())
            if any(p.startswith(head.rstrip("…")) if head.endswith("…") else p == head for p in pinned):
                continue
            ms = times.get(i)
            n = self.add(i, t, ms / 1000 if isinstance(ms, (int, float)) else 0)
            if t.endswith("…"):
                self.later.append((n, i))

    @staticmethod
    def json(path):
        try:
            with open(path, encoding="utf-8") as f:
                v = json.load(f)
            return v if isinstance(v, dict) else {}
        except (OSError, ValueError, TypeError):
            return {}

    def run(self, args):
        if not self.db or not shutil.which("cliphist"):
            return ""
        try:
            r = subprocess.run(["cliphist", "-db-path", self.db, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=3)
            return r.stdout[:2_000_000].decode("utf-8", "replace")
        except (OSError, subprocess.TimeoutExpired):
            return ""

    def add(self, clip, text, at):
        n = len(self.ids) + 1
        # (a pin has no number in the history: copied as it is)
        self.ids[n] = (clip, clean(text[:20_000]), text)
        self.con.execute("INSERT INTO docs(id, path, kind, mtime, state) VALUES(?,?,'clip',?,1)", (n, str(n), int(at * 1e9)))
        self.con.execute("INSERT INTO words(rowid, name, body) VALUES(?,'',?)", (n, self.ids[n][1]))
        return n

    def whole(self):
        """One cut entry's full text (the list has 100 letters): called
        between searches. False: none left"""
        if not self.later:
            return False
        n, i = self.later.pop(0)
        t = self.run(["decode", i])
        if t:
            self.ids[n] = (i, clean(t[:20_000]), t)
            self.con.execute("UPDATE words SET body=? WHERE rowid=?", (self.ids[n][1], n))
        return True


# ── Answering Search ────────────────────────────────────────────────────

class Finder:
    def __init__(self, setup):
        self.db = setup.get("db") or ""
        self.downloads = os.path.realpath(setup["downloads"]) if setup.get("downloads") else ""
        self.con = None
        self.ino = None
        self.clips = Clips(setup)

    def close(self):
        for c in (self.con, self.clips.con):
            if c is not None:
                c.close()
        self.con = None

    def files(self):
        try:
            ino = os.stat(self.db).st_ino
        except OSError:
            ino = None
        # (deleted, or begun again, while Search is open: not found any more)
        if self.con is not None and ino != self.ino:
            self.con.close()
            self.con = None
        if self.con is None and ino is not None:
            self.ino = ino
            try:
                con = sqlite3.connect("file:" + urllib.parse.quote(self.db) + "?mode=ro", uri=True, timeout=0.05, isolation_level=None)
                if con.execute("PRAGMA user_version").fetchone()[0] == VERSION:
                    self.con = con
            except sqlite3.Error:
                self.con = None
        return self.con

    def hits(self, want, now, newer):
        out = []
        one = want.source or (want.kinds is not None)
        if want.downloads is True:
            want.downloads = self.downloads or False
        con = self.files()
        for only, most in (("file", 4), ("shot", 3)):
            if con is None or want.source not in (None, only):
                continue
            for s, i, path, kind, t in find(con, want, 12 if one else most, now, newer, only):
                body = con.execute("SELECT body FROM words WHERE rowid=?", (i,)).fetchone()
                text, marks = best_passage(body[0] if body else "", want.terms() + [x for p in want.phrases for x in tokens(p)])
                out.append({"src": only, "path": path, "name": os.path.basename(path), "kind": kind, "time": int(t), "text": text, "marks": marks, "score": round(s, 4)})
        if want.source in (None, "clip") and not want.kinds and not want.downloads:
            for s, i, _, _, t in find(self.clips.con, want, 12 if one else 2, now, newer):
                clip, body, whole = self.clips.ids[i]
                text, marks = best_passage(body, want.terms())
                hit = {"src": "clip", "time": int(t), "text": text or " ".join(body[:140].split()), "marks": marks, "score": round(s, 4)}
                hit.update({"id": clip} if clip else {"copy": whole})
                out.append(hit)
        return out

    def answer(self, q, now=None, newer=None):
        now = time.time() if now is None else now
        if len(q.strip()) < 3:
            return []
        want = parse(q, now)
        got = self.hits(want, now, newer)
        # (a word that reads as a filter may just be a word: those after)
        if want.filtered() and len(got) < 6:
            key = lambda h: (h["src"], h.get("path") or h.get("id") or h.get("copy"))
            have = {key(h) for h in got}
            got += [h for h in self.hits(literal(q), now, newer) if key(h) not in have]
        if not got and want.terms():
            for con in (self.files(), self.clips.con):
                fixed = corrected(con, want, newer) if con is not None else None
                if fixed:
                    got = self.hits(fixed, now, newer)
                    if got:
                        break
        order = {"file": 0, "shot": 1, "clip": 2}
        return sorted(got, key=lambda h: order[h["src"]])


def serve(lines, say):
    """Search's questions, the newest only; a newer one stops the one being
    answered. Ends when Search does (its stdin closes)"""
    setup = json.loads(next(lines))
    cond, box = threading.Condition(), {"line": None, "end": False}

    def listen():
        for line in lines:
            with cond:
                box["line"] = line
                cond.notify()
        with cond:
            box["end"] = True
            cond.notify()
    finder = Finder(setup)
    threading.Thread(target=listen, daemon=True).start()
    while True:
        with cond:
            idle = box["line"] is None and not box["end"]
        if idle and finder.clips.whole():
            continue
        with cond:
            while box["line"] is None and not box["end"]:
                cond.wait()
            line, box["line"] = box["line"], None
            if line is None:
                return
        try:
            v = json.loads(line)
            hits = finder.answer(str(v["q"]), newer=lambda: box["line"] is not None)
        except sqlite3.Error:
            finder.con, hits = None, []
        except (ValueError, KeyError, TypeError):
            continue
        with cond:
            stale = box["line"] is not None
        if not stale:
            say({"id": v.get("id"), "hits": hits})


def asked_passages(req):
    """Where the file says what was searched for (Quick Look)"""
    path = str(req.get("path") or "")
    if not path.startswith("/") or skip_file(os.path.basename(path)):
        return []
    e = ext_of(os.path.basename(path))
    k = KIND_OF.get(e, "other")
    body = (text_of(path, k, e) or "") if has_text(k, e) else ""
    q = str(req.get("q") or "")
    for want in (parse(q), literal(q)):
        got = passages(body, want.terms() + [x for p in want.phrases for x in tokens(p)])
        if got:
            return got
    return []


def said(req):
    con = sqlite3.connect("file:" + urllib.parse.quote(req["db"]) + "?mode=ro", uri=True, timeout=1)
    r = con.execute("SELECT w.body FROM docs d JOIN words w ON w.rowid=d.id WHERE d.path=?", (req["path"],)).fetchone()
    return r[0] if r else ""


def main(argv):
    def say(v):
        print(json.dumps(v, ensure_ascii=False), flush=True)
    what = argv[0] if argv else ""
    if sqlite3 is None and what != "text":
        say({"error": "sqlite"})
        return 1
    if what == "text" and len(argv) == 2:
        path = argv[1]
        t = office_text(path) if ext_of(os.path.basename(path)) in OFFICE else html_text(path)
        sys.stdout.buffer.write(t[:MAX_TEXT * 2].encode("utf-8", "replace"))
        return 0
    if what == "serve":
        serve(iter(sys.stdin.readline, ""), say)
        return 0
    if what in ("run", "passages", "said"):
        req = json.load(sys.stdin)
        if what == "run":
            try:
                say(Indexer(req, say).run())
            except (sqlite3.Error, OSError) as e:
                say({"error": "sqlite" if "fts5" in str(e) else "other"})
                return 1
        elif what == "passages":
            say(asked_passages(req))
        else:
            sys.stdout.buffer.write(said(req).encode("utf-8", "replace"))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    try:
        code = main(sys.argv[1:])
    except BrokenPipeError:
        code = 0
    sys.stdout.flush()
    os._exit(code)  # (serve's listener may still be reading)
