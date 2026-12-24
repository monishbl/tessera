"""Nearby Sharing: what Quick Share does over a Nearby connection.

Both sides first exchange PairedKeyEncryption and PairedKeyResult frames.
Those prove "this is one of my contacts' devices" with keys tied to a
Google account; Tessera has none, so it sends random data and answers
UNABLE, as for any stranger with visibility set to Everyone. Then:
  sender    INTRODUCTION: the files (name, size, type, payload id), texts
            and Wi-Fi networks on offer
  receiver  asks you (showing the PIN both screens share), then RESPONSE:
            ACCEPT, or REJECT / NOT_ENOUGH_SPACE / UNSUPPORTED_ATTACHMENT_TYPE
  sender    one payload per item: files as FILE payloads, texts and Wi-Fi
            passwords as BYTES payloads with the announced ids
Either side can send CANCEL. Nearby Sharing's own frames travel as small
BYTES payloads (connection.py).
"""
import asyncio
import mimetypes
import os
import shutil
import time

from . import sharing_enums, sharing_pb
from .connection import Connection, ProtocolError, new_payload_id
from .files import FileSink, safe_name
from .transport import TransportClosed

F = sharing_pb.V1Frame
RESP = sharing_pb.ConnectionResponseFrame
FILE_TYPES = {"image": sharing_pb.FileMetadata.IMAGE, "video": sharing_pb.FileMetadata.VIDEO,
              "audio": sharing_pb.FileMetadata.AUDIO, "text": sharing_pb.FileMetadata.DOCUMENT,
              "application": sharing_pb.FileMetadata.DOCUMENT}
TEXT_KINDS = {sharing_pb.TextMetadata.URL: "url", sharing_pb.TextMetadata.ADDRESS: "address",
              sharing_pb.TextMetadata.PHONE_NUMBER: "phone"}
DECISION_TIMEOUT = 60  # Android gives up waiting for an answer at about a minute
MAX_ITEMS = 1000


STALL_TIMEOUT = 120  # seconds without a byte before a transfer gives up


class Cancelled(Exception):
    """The other side cancelled, or we did."""


# How long the receiver may take to hang up once it has every byte, and how
# long none of the last bytes may move before it counts as gone
CONFIRM_WAIT = 30


class Unconfirmed(Exception):
    """Everything went out, but the receiver vanished before hanging up."""


class Declined(Exception):
    """The receiver said no (reason in args[0])."""


def sharing_frame(kind, **fields):
    f = sharing_pb.Frame(version=sharing_pb.Frame.V1)
    f.v1.type = kind
    for name, value in fields.items():
        getattr(f.v1, name).CopyFrom(value)
    return f.SerializeToString()


def parse_sharing(data):
    f = sharing_pb.Frame()
    try:
        f.ParseFromString(data)
    except Exception as e:
        raise ProtocolError("unreadable Quick Share message") from e
    return f.v1


def file_type(name):
    mime = mimetypes.guess_type(name)[0] or "application/octet-stream"
    return mime, FILE_TYPES.get(mime.split("/")[0], sharing_pb.FileMetadata.UNKNOWN)


class Pace:
    """When a progress event is due: the first, the last (done == total),
    and in between at most every `every` seconds (a 512 KiB chunk at 10 MB/s
    is 20 a second, each one a line the shell reads and a redraw)."""

    def __init__(self, every=0.1, clock=time.monotonic):
        self.every = every
        self.clock = clock
        self.last = None

    def due(self, done, total):
        now = self.clock()
        if self.last is None or done >= total or now - self.last >= self.every:
            self.last = now
            return True
        return False


class Timeline:
    """When each step of one transfer happened, for the line that splits its
    time: setup (connecting and pairing, the person deciding, moving to a
    faster link) apart from the data itself, and the wait for the other side
    to hang up after. Marks (first one wins): paired, offered, accepted,
    first (byte of a file), last (byte), done."""

    def __init__(self, clock=time.monotonic):
        self.clock = clock
        self.start = clock()
        self.marks = {}

    def mark(self, name):
        self.marks.setdefault(name, self.clock())

    def summary(self, nbytes, medium=""):
        t = self.marks
        at = lambda k, d=None: t.get(k, d)
        first, last = at("first"), at("last")
        accepted = at("accepted", first)
        def secs(a, b):
            return f"{max(0.0, b - a):.1f} s" if a is not None and b is not None else "?"
        parts = [f"setup {secs(self.start, first or at('done') or self.clock())}"]
        steps = [("connect", self.start, at("paired")), ("decide", at("offered"), accepted),
                 ("link", accepted, first)]
        detail = ", ".join(f"{k} {secs(a, b)}" for k, a, b in steps if a is not None and b is not None)
        if detail:
            parts[0] += f" ({detail})"
        if first is not None and last is not None:
            d = max(last - first, 1e-6)
            parts.append(f"data {nbytes / 1e6:.1f} MB in {d:.1f} s = {nbytes / 1e6 / d:.1f} MB/s")
        if last is not None and at("done") is not None:
            parts.append(f"end {secs(last, at('done'))}")
        return ", ".join(parts) + (f", over {medium}" if medium else "")


class Session:
    """What both directions share: the paired-key exchange and a frame queue."""

    def __init__(self, conn):
        self.conn = conn
        self.frames = asyncio.Queue()
        self.texts = {}  # payload id -> bytes, BYTES payloads we were told to expect
        self._expected_bytes = set()
        self.cancelled = False
        conn.on_bytes = self._bytes
        self._pump = None
        # (the service may hand it the one it started before connecting)
        self.timeline = Timeline()

    def _bytes(self, pid, data):
        if pid in self._expected_bytes:
            self.texts[pid] = data
            self._expected_bytes.discard(pid)
            self.frames.put_nowait(("payload", pid))
        else:
            self.frames.put_nowait(("frame", data))

    def start(self):
        self._pump = asyncio.ensure_future(self._run())

    async def _run(self):
        try:
            await self.conn.run()
            self.frames.put_nowait(("closed", None))
        except (ProtocolError, TransportClosed, OSError, ValueError) as e:
            self.frames.put_nowait(("error", e))

    async def next_frame(self, timeout=None):
        """The next Nearby Sharing frame; raises when the link ends."""
        while True:
            kind, value = await asyncio.wait_for(self.frames.get(), timeout)
            if kind == "frame":
                v1 = parse_sharing(value)
                if v1.type == F.CANCEL:
                    raise Cancelled("cancelled by the other device")
                return v1
            if kind == "closed":
                raise TransportClosed("the other device disconnected", hung_up=True)
            if kind == "error":
                raise value
            # a text payload arriving: whoever waits on payloads checks .texts

    async def paired_keys(self):
        """Exchanges PairedKeyEncryption/Result, the stranger's way."""
        pke = sharing_pb.PairedKeyEncryptionFrame(secret_id_hash=os.urandom(6), signed_data=os.urandom(72))
        await self.conn.send_bytes(sharing_frame(F.PAIRED_KEY_ENCRYPTION, paired_key_encryption=pke))
        sent_result = got_result = False
        while not (sent_result and got_result):
            v1 = await self.next_frame(30)
            if v1.type == F.PAIRED_KEY_ENCRYPTION and not sent_result:
                res = sharing_pb.PairedKeyResultFrame(status=sharing_pb.PairedKeyResultFrame.UNABLE,
                                                      os_type=sharing_enums.UNKNOWN_OS_TYPE)
                await self.conn.send_bytes(sharing_frame(F.PAIRED_KEY_RESULT, paired_key_result=res))
                sent_result = True
            elif v1.type == F.PAIRED_KEY_RESULT:
                got_result = True
            else:
                raise ProtocolError(f"unexpected message {v1.type} before the introduction")
        self.timeline.mark("paired")

    async def cancel(self):
        self.cancelled = True
        try:
            # (not waited for long: a phone that's gone takes no more)
            await asyncio.wait_for(self.conn.send_bytes(sharing_frame(F.CANCEL)), 2)
        except (TransportClosed, OSError, asyncio.TimeoutError):
            pass

    async def close(self):
        if self._pump:
            self._pump.cancel()
        await self.conn.close()


class Receive(Session):
    """An incoming share. ask(offer) → True to accept, False to decline.

    offer: {"from", "type", "pin", "files": [{"name", "size", "mime"}],
            "texts": [{"kind", "title"}], "wifi": [ssid…], "total"}
    Returns {"paths": [...], "texts": [{"kind", "text"}], "wifi": [{"ssid", "password"}]}."""

    def __init__(self, conn, folder, ask, progress=None, max_total=None):
        super().__init__(conn)
        self.folder = folder
        self.ask = ask
        self.progress = progress or (lambda done, total: None)
        self.max_total = max_total
        self.total = 0  # bytes of files on offer, once introduced
        self.on_accepted = None  # called once we've said yes (the service upgrades a Bluetooth link then)

    async def run(self):
        self.start()
        await self.paired_keys()
        # (newer phones may send other frames first: skip a few)
        for _ in range(16):
            intro = await self.next_frame(30)
            if intro.type == F.INTRODUCTION:
                break
        else:
            raise ProtocolError("expected an introduction")
        self.timeline.mark("offered")
        i = intro.introduction
        files = list(i.file_metadata)
        texts = list(i.text_metadata)
        wifi = list(i.wifi_credentials_metadata)
        if not files and not texts and not wifi:
            await self._respond(RESP.UNSUPPORTED_ATTACHMENT_TYPE)
            raise Declined("only shares apps or streams, which Tessera can't receive")
        if len(files) + len(texts) + len(wifi) > MAX_ITEMS or any(f.size < 0 for f in files):
            await self._respond(RESP.REJECT)
            raise Declined("too many items")
        total = sum(f.size for f in files)
        self.total = total  # (the service weighs a faster link by it)
        free = shutil.disk_usage(self._existing(self.folder)).free
        if total > free - 64 * 1024 * 1024 or (self.max_total and total > self.max_total):
            await self._respond(RESP.NOT_ENOUGH_SPACE)
            raise Declined("not enough space")
        offer = {"from": self.conn.remote.get("name") or "A nearby device", "type": self.conn.remote.get("type"),
                 "pin": self.conn.pin, "total": total,
                 "files": [{"name": safe_name(f.name), "size": f.size, "mime": f.mime_type} for f in files],
                 "texts": [{"kind": TEXT_KINDS.get(t.type, "text"), "title": t.text_title} for t in texts],
                 "wifi": [w.ssid for w in wifi]}
        try:
            accepted = await asyncio.wait_for(self.ask(offer), DECISION_TIMEOUT)
        except asyncio.TimeoutError:
            await self._respond(RESP.TIMED_OUT)
            raise Declined("no answer in time")
        if not accepted:
            await self._respond(RESP.REJECT)
            raise Declined("declined")

        sinks = {}
        try:
            # (inside the cleanup: one that fails midway leaves no part
            # files behind; two files with one payload id are refused)
            for f in files:
                if f.payload_id in sinks:
                    raise ProtocolError("two files with the same payload id")
                sinks[f.payload_id] = FileSink(self.folder, f.name, f.size)
            for pid, sink in sinks.items():
                self.conn.expect_file(pid, sink)
            self._expected_bytes = {t.payload_id for t in texts} | {w.payload_id for w in wifi}
            pending = set(sinks) | set(self._expected_bytes)
            done = {}
            loop = asyncio.get_running_loop()
            heard = [loop.time()]

            def file_progress(pid, d, t):
                heard[0] = loop.time()
                self.timeline.mark("first")
                self.progress(sum(s.written for s in sinks.values()), total)
            self.conn.on_file_progress = file_progress
            self.conn.on_file_done = lambda pid: (done.__setitem__(pid, True), self.frames.put_nowait(("payload", pid)))
            self.conn.on_payload_cancelled = lambda pid: self.frames.put_nowait(("error", Cancelled("the sender cancelled")))
            await self._respond(RESP.ACCEPT)
            self.timeline.mark("accepted")
            if self.on_accepted:
                self.on_accepted()
            while pending:
                # (silence, not the whole file, is what times out: a 5 GB
                # file takes minutes and is fine while it keeps arriving)
                try:
                    kind, value = await asyncio.wait_for(self.frames.get(), STALL_TIMEOUT)
                except asyncio.TimeoutError:
                    if loop.time() - heard[0] < STALL_TIMEOUT:
                        continue
                    raise TransportClosed(f"nothing arrived for {STALL_TIMEOUT} seconds") from None
                if kind == "payload":
                    pending.discard(value)
                elif kind == "frame":
                    v1 = parse_sharing(value)
                    if v1.type == F.CANCEL:
                        raise Cancelled("cancelled by the other device")
                elif kind == "closed":
                    raise TransportClosed("the other device disconnected before sending everything")
                elif kind == "error":
                    raise value
        except BaseException:
            for s in sinks.values():
                if s.path is None:
                    s.fail()
            raise
        self.timeline.mark("last")
        self.timeline.mark("done")
        result_texts = []
        for t in texts:
            body = self.texts.get(t.payload_id, b"").decode("utf-8", "replace")
            result_texts.append({"kind": TEXT_KINDS.get(t.type, "text"), "text": body})
        result_wifi = []
        for w in wifi:
            cred = sharing_pb.WifiCredentials()
            try:
                cred.ParseFromString(self.texts.get(w.payload_id, b""))
            except Exception:
                pass
            result_wifi.append({"ssid": w.ssid, "password": cred.password, "hidden": cred.hidden_ssid})
        return {"paths": [s.path for s in sinks.values()], "texts": result_texts, "wifi": result_wifi}

    @staticmethod
    def _existing(path):
        while path and not os.path.exists(path):
            path = os.path.dirname(path)
        return path or "/"

    async def _respond(self, status):
        await self.conn.send_bytes(sharing_frame(F.RESPONSE, connection_response=RESP(status=status)))


TEXT_TYPES = {"url": sharing_pb.TextMetadata.URL, "address": sharing_pb.TextMetadata.ADDRESS,
              "phone": sharing_pb.TextMetadata.PHONE_NUMBER}
MAX_SEND_TEXT = 64 * 1024  # (a link or a note; well under a BYTES payload's limit)


def text_title(kind, text):
    """What the phone's card shows for a text: a link's site, else its start."""
    t = " ".join(text.split())
    if kind == "url":
        rest = t.split("://", 1)[-1]
        return rest.split("/", 1)[0][:80] or "Link"
    return (t[:60] + "…") if len(t) > 60 else (t or "Text")


class Send(Session):
    """An outgoing share of files and texts (a link is kind "url"). Raises
    Declined if the receiver says no. texts: [{"kind": "url"|"text", "text"}]."""

    def __init__(self, conn, paths, progress=None, texts=()):
        super().__init__(conn)
        self.paths = paths
        self.texts = [t for t in texts if t.get("text")]
        self.progress = progress or (lambda done, total: None)
        self.before_files = None  # awaited after the receiver accepts (a Bluetooth link waits to move)

    async def _arrived(self):
        """Returns once the receiver has everything. It hangs up then. One
        that vanished instead (nothing heard since the last byte reached it)
        may not have it: said, not shown as sent. On a slow link the end of a
        file is still on its way out here: waited for as long as any of it
        moves (24 Dec: megabytes of it were dropped after 30 s, as "sent")."""
        out, loop = self.conn.transport, asyncio.get_running_loop()
        mark = out.written
        left, moved, reached = out.unsent(mark), loop.time(), None
        while True:
            now, still = loop.time(), out.unsent(mark)
            if still < left:
                left, moved = still, now
            if not still and reached is None:
                reached = now
            if still and now - moved >= CONFIRM_WAIT:
                raise TransportClosed("the other device stopped responding")
            if reached is not None and now - reached >= CONFIRM_WAIT:
                if self.conn.heard <= reached:
                    raise Unconfirmed()
                return
            try:
                await self.next_frame(0.1)
            except asyncio.TimeoutError:
                continue
            except (TransportClosed, ProtocolError, OSError, ValueError) as e:
                hung_up = getattr(e, "hung_up", False)
                if out.unsent(mark) or (not hung_up and reached is None and left):
                    raise TransportClosed("the connection ended before it confirmed that everything arrived") from e
                if not hung_up and (reached is None or self.conn.heard <= reached):
                    raise Unconfirmed() from e
                return

    async def run(self):
        items = []
        for p in self.paths:
            name = os.path.basename(p)
            mime, kind = file_type(name)
            items.append({"path": p, "name": name, "size": os.stat(p).st_size, "mime": mime, "type": kind,
                          "pid": new_payload_id()})
        texts = []
        for t in self.texts:
            body = t["text"].encode("utf-8")[:MAX_SEND_TEXT]
            kind = t.get("kind") or "text"
            texts.append({"body": body, "type": TEXT_TYPES.get(kind, sharing_pb.TextMetadata.TEXT),
                          "title": text_title(kind, t["text"]), "pid": new_payload_id()})
        total = sum(it["size"] for it in items) + sum(len(t["body"]) for t in texts)
        self.start()
        await self.paired_keys()
        intro = sharing_pb.IntroductionFrame()
        for it in items:
            m = intro.file_metadata.add()
            m.name, m.size, m.mime_type, m.type, m.payload_id = it["name"], it["size"], it["mime"], it["type"], it["pid"]
            m.id = new_payload_id()
        for t in texts:
            m = intro.text_metadata.add()
            m.text_title, m.type, m.payload_id, m.size = t["title"], t["type"], t["pid"], len(t["body"])
            m.id = new_payload_id()
        await self.conn.send_bytes(sharing_frame(F.INTRODUCTION, introduction=intro))
        self.timeline.mark("offered")
        # The receiver may take its time deciding (it's a person)
        while True:
            v1 = await self.next_frame(DECISION_TIMEOUT + 30)
            if v1.type == F.RESPONSE:
                break
        status = v1.connection_response.status
        if status != RESP.ACCEPT:
            reason = {RESP.REJECT: "declined", RESP.NOT_ENOUGH_SPACE: "not enough space on that device",
                      RESP.UNSUPPORTED_ATTACHMENT_TYPE: "that device can't receive these",
                      RESP.TIMED_OUT: "no answer in time"}.get(status, "declined")
            raise Declined(reason)
        self.timeline.mark("accepted")
        if self.before_files:
            await self.before_files()
        self.timeline.mark("first")
        sent = 0
        for it in items:
            base = sent
            ok = await self.conn.send_file(it["pid"], it["path"], it["size"], it["name"],
                                           progress=lambda d, s, base=base: self.progress(base + d, total),
                                           cancelled=lambda: self.cancelled)
            if not ok:
                raise Cancelled("cancelled")
            sent += it["size"]
        # (texts as BYTES payloads with their announced ids, after the files)
        for t in texts:
            if self.cancelled:
                raise Cancelled("cancelled")
            await self.conn.send_bytes(t["body"], payload_id=t["pid"])
            sent += len(t["body"])
            self.progress(sent, total)
        self.timeline.mark("last")
        await self._arrived()
        self.timeline.mark("done")
        return {"paths": self.paths, "texts": [{"kind": t.get("kind") or "text", "text": t["text"]} for t in self.texts],
                "total": total}
