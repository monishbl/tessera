"""Quick Share transfers end to end, over real sockets on 127.0.0.1.

A stand-in phone (quickshare_peer.py, written from the protocol side)
sends to Tessera's receiver and receives from Tessera's sender: accepting,
declining, cancelling halfway, hostile file names, name clashes and a file
large enough to span many chunks.
"""
import asyncio
import hashlib
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import quickshare_peer as qp  # noqa: E402

from nearby import sharing_pb  # noqa: E402
from nearby.service import QuickShareService  # noqa: E402

SF = sharing_pb.V1Frame
FILE = qp.PT.PayloadHeader.FILE


SLOW_END = 1536 * 1024  # (under WRITE_HIGH: all of it handed over at once)


class SlowWrite(unittest.IsolatedAsyncioTestCase):
    async def test_a_write_whose_bytes_arrive_isnt_given_up(self):
        # (24 Dec: only asyncio's buffer was looked at. It stands still until
        # a third of the kernel's, megabytes, is free again)
        import socket
        from nearby import transport
        end = asyncio.Event()

        async def phone(r, w):
            for _ in range(40):
                await r.read(16 * 1024)
                await asyncio.sleep(0.1)
            while not end.is_set() and await r.read(1 << 20):
                pass
            w.close()
        server = await asyncio.start_server(phone, "127.0.0.1", 0, limit=1024)
        server.sockets[0].setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 32 * 1024)
        t = await transport.StreamTransport.connect("127.0.0.1", server.sockets[0].getsockname()[1])
        t._writer.get_extra_info("socket").setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1024 * 1024)
        with mock.patch.object(transport, "WRITE_STALL", 0.5):
            for _ in range(12):
                await t.write_frame(bytes(512 * 1024))
        end.set()
        await t.close()
        server.close()


class Events:
    def __init__(self):
        self.items = []
        self.changed = asyncio.Event()

    def __call__(self, ev):
        self.items.append(ev)
        self.changed.set()

    async def wait(self, kind, timeout=10, **match):
        async def find():
            while True:
                for ev in self.items:
                    if ev.get("ev") == kind and all(ev.get(k) == v for k, v in match.items()):
                        return ev
                self.changed.clear()
                await self.changed.wait()
        return await asyncio.wait_for(find(), timeout)


def intro_file(name, size, pid):
    m = sharing_pb.FileMetadata(name=name, size=size, payload_id=pid, mime_type="application/octet-stream")
    return m


class FixedPort(unittest.IsolatedAsyncioTestCase):
    async def test_a_taken_port_is_waited_for_then_reported(self):
        import socket
        holder = socket.socket()
        holder.bind(("0.0.0.0", 0))
        holder.listen()
        taken = holder.getsockname()[1]
        events = Events()
        svc = QuickShareService(events, None, name="Test laptop")
        svc.preferred_port, svc.port_tries = taken, 2
        try:
            await svc.configure(visible=True)
            self.assertNotEqual(svc.port, taken)
            err = await events.wait("error")
            self.assertIn(f"port {taken} is taken", err["message"])
            # (plain words, not asyncio's "[errno 98] error while attempting to bind on address (…)")
            self.assertNotIn("errno", err["message"].lower())
            self.assertNotIn("attempting to bind", err["message"])
        finally:
            await svc.close()
            holder.close()

    async def test_the_port_frees_up_in_time(self):
        import socket
        holder = socket.socket()
        holder.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        holder.bind(("0.0.0.0", 0))
        holder.listen()
        port = holder.getsockname()[1]
        asyncio.get_running_loop().call_later(0.2, holder.close)  # (the old helper exits)
        svc = QuickShareService(Events(), None, name="Test laptop")
        svc.preferred_port = port
        try:
            await svc.configure(visible=True)
            self.assertEqual(svc.port, port)
        finally:
            await svc.close()


class Receiving(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.folder = self.dir.name
        self.events = Events()
        self.svc = QuickShareService(self.events, None, folder=self.folder, name="Test laptop")
        self.svc.preferred_port = 0  # (any free port: tests mustn't clash with a running helper)
        await self.svc.configure(visible=True)
        self.port = self.svc.port

    async def asyncTearDown(self):
        await self.svc.close()
        self.dir.cleanup()

    def leftovers(self):
        return [n for n in os.listdir(self.folder) if n.endswith(".quickshare-part")]

    async def phone(self):
        p = await qp.open_peer(self.port, "Pixel 8")
        await p.connect_as_sender()
        await p.paired_keys()
        return p

    async def test_accepted_files_text_and_wifi_arrive_safely(self):
        Path(self.folder, "photo.jpg").write_bytes(b"already here")
        p = await self.phone()
        a = os.urandom(70000)
        b = b"evil"
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("photo.jpg", len(a), 11))
        intro.file_metadata.append(intro_file("../../.bashrc", len(b), 12))
        t = intro.text_metadata.add()
        t.type, t.payload_id, t.text_title, t.size = sharing_pb.TextMetadata.URL, 21, "Link", 22
        w = intro.wifi_credentials_metadata.add()
        w.ssid, w.payload_id = "Home", 31
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)

        offer = await self.events.wait("incoming")
        self.assertEqual(offer["from"], "Pixel 8")
        self.assertEqual(offer["pin"], p.pin)  # both screens show the same code
        self.assertEqual([f["name"] for f in offer["files"]], ["photo.jpg", "bashrc"])
        self.assertEqual(offer["texts"], [{"kind": "url", "title": "Link"}])
        self.assertEqual(offer["wifi"], ["Home"])
        self.svc.answer(offer["session"], True)

        resp = await p.recv_sharing()
        self.assertEqual(resp.type, SF.RESPONSE)
        self.assertEqual(resp.connection_response.status, sharing_pb.ConnectionResponseFrame.ACCEPT)
        for off in range(0, len(a), 30000):
            await p.chunk(11, FILE, len(a), off, a[off:off + 30000], False, "photo.jpg")
        await p.chunk(11, FILE, len(a), len(a), b"", True, "photo.jpg")
        await p.chunk(12, FILE, len(b), 0, b, False, "../../.bashrc")
        await p.chunk(12, FILE, len(b), len(b), b"", True, "../../.bashrc")
        await p.send_bytes(b"https://example.com/x", pid=21)
        await p.send_bytes(sharing_pb.WifiCredentials(password="hunter22").SerializeToString(), pid=31)

        done = await self.events.wait("finished", dir="in")
        names = sorted(os.path.basename(x) for x in done["paths"])
        self.assertEqual(names, ["bashrc", "photo (2).jpg"])
        self.assertEqual(Path(self.folder, "photo.jpg").read_bytes(), b"already here")  # never replaced
        self.assertEqual(Path(self.folder, "photo (2).jpg").read_bytes(), a)
        self.assertFalse(Path(self.folder).parent.joinpath(".bashrc").exists())
        self.assertEqual(done["texts"], [{"kind": "url", "text": "https://example.com/x"}])
        self.assertEqual(done["wifi"], [{"ssid": "Home", "password": "hunter22", "hidden": False}])
        self.assertEqual(self.leftovers(), [])
        await p.disconnect()

    async def test_declining_saves_nothing(self):
        p = await self.phone()
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("a.bin", 5, 1))
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)
        offer = await self.events.wait("incoming")
        self.svc.answer(offer["session"], False)
        resp = await p.recv_sharing()
        self.assertEqual(resp.connection_response.status, sharing_pb.ConnectionResponseFrame.REJECT)
        await self.events.wait("ended", reason="declined")
        self.assertEqual(os.listdir(self.folder), [])

    async def test_a_cancel_halfway_leaves_no_partial_file(self):
        p = await self.phone()
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("big.bin", 100000, 7))
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)
        offer = await self.events.wait("incoming")
        self.svc.answer(offer["session"], True)
        await p.recv_sharing()
        await p.chunk(7, FILE, 100000, 0, os.urandom(40000), False, "big.bin")
        await self.events.wait("progress", dir="in", done=40000)
        await p.send_sharing(SF.CANCEL)
        await self.events.wait("failed", dir="in")
        self.assertEqual(os.listdir(self.folder), [])

    async def test_cancelling_here_tells_the_phone_and_cleans_up(self):
        p = await self.phone()
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("big.bin", 100000, 7))
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)
        offer = await self.events.wait("incoming")
        self.svc.answer(offer["session"], True)
        await p.recv_sharing()
        await p.chunk(7, FILE, 100000, 0, os.urandom(40000), False, "big.bin")
        await self.events.wait("progress", dir="in", done=40000)
        await self.svc.cancel(offer["session"])
        told = await asyncio.wait_for(p.recv_sharing(), 5)
        self.assertEqual(told.type, SF.CANCEL)
        await asyncio.sleep(0.2)
        self.assertEqual(os.listdir(self.folder), [])

    async def test_an_unannounced_file_is_refused(self):
        p = await self.phone()
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("a.bin", 4, 1))
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)
        offer = await self.events.wait("incoming")
        self.svc.answer(offer["session"], True)
        await p.recv_sharing()
        await p.chunk(999, FILE, 4, 0, b"sneak", False, "x.sh")  # not the announced payload
        await self.events.wait("failed", dir="in")
        self.assertEqual(os.listdir(self.folder), [])

    async def test_more_data_than_announced_is_refused(self):
        p = await self.phone()
        intro = sharing_pb.IntroductionFrame()
        intro.file_metadata.append(intro_file("a.bin", 4, 1))
        await p.send_sharing(SF.INTRODUCTION, introduction=intro)
        offer = await self.events.wait("incoming")
        self.svc.answer(offer["session"], True)
        await p.recv_sharing()
        await p.chunk(1, FILE, 4, 0, b"too long", False, "a.bin")
        await self.events.wait("failed", dir="in")
        self.assertEqual(os.listdir(self.folder), [])

    async def test_invisible_means_no_connection(self):
        await self.svc.configure(visible=False)
        with self.assertRaises((ConnectionError, OSError)):
            r, w = await asyncio.open_connection("127.0.0.1", self.port)
            w.write(b"\x00\x00\x00\x01x")
            await w.drain()
            await asyncio.wait_for(r.readexactly(1), 2)


class Sending(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.events = Events()
        self.svc = QuickShareService(self.events, None, folder=self.dir.name, name="Test laptop")
        self.received = asyncio.get_running_loop().create_future()

    async def asyncTearDown(self):
        await self.svc.close()
        self.server.close()
        self.dir.cleanup()

    async def phone_receiver(self, answer):
        """A phone that's visible: accepts the connection, answers `answer`."""
        async def handle(r, w):
            p = qp.Peer(r, w, "Galaxy S24")
            try:
                await p.accept_as_receiver()
                await p.paired_keys()
                intro = await p.recv_sharing()
                assert intro.type == SF.INTRODUCTION
                self.pin_seen = p.pin
                await p.send_sharing(SF.RESPONSE, connection_response=sharing_pb.ConnectionResponseFrame(status=answer))
                files = {}
                if answer == sharing_pb.ConnectionResponseFrame.ACCEPT:
                    want = {m.payload_id: m for m in intro.introduction.file_metadata}
                    while len(files) < len(want) or any(len(files[k]) < want[k].size for k in files):
                        item = await p.recv_sharing()
                        if item is None:
                            break
                        _, pt = item
                        files.setdefault(pt.payload_header.id, b"")
                        assert pt.payload_chunk.offset == len(files[pt.payload_header.id])
                        files[pt.payload_header.id] += pt.payload_chunk.body
                    files = {want[k].name: v for k, v in files.items()}
                await p.disconnect()
                self.received.set_result(files)
            except Exception as e:  # noqa: BLE001
                if not self.received.done():
                    self.received.set_exception(e)

        self.server = await asyncio.start_server(handle, "127.0.0.1", 0)
        return self.server.sockets[0].getsockname()[1]

    async def test_files_arrive_whole_and_the_pins_match(self):
        port = await self.phone_receiver(sharing_pb.ConnectionResponseFrame.ACCEPT)
        big = os.urandom(3 * 1024 * 1024 + 123)  # several 512 KiB chunks
        a = Path(self.dir.name, "holiday.mp4")
        a.write_bytes(big)
        b = Path(self.dir.name, "note.txt")
        b.write_bytes(b"hi")
        await self.svc.send("phone", [str(a), str(b)], host="127.0.0.1", port=port)
        connected = await self.events.wait("connected")
        files = await asyncio.wait_for(self.received, 20)
        self.assertEqual(hashlib.sha256(files["holiday.mp4"]).digest(), hashlib.sha256(big).digest())
        self.assertEqual(files["note.txt"], b"hi")
        self.assertEqual(connected["pin"], self.pin_seen)
        await self.events.wait("finished", dir="out", timeout=20)
        progress = [e for e in self.events.items if e.get("ev") == "progress" and e.get("dir") == "out"]
        self.assertEqual(progress[-1]["done"], len(big) + 2)

    async def test_cancelling_a_send_stops_it(self):
        stalled = asyncio.Event()

        async def handle(r, w):
            p = qp.Peer(r, w, "Galaxy S24")
            await p.accept_as_receiver()
            await p.paired_keys()
            await p.recv_sharing()
            await p.send_sharing(SF.RESPONSE, connection_response=sharing_pb.ConnectionResponseFrame(
                status=sharing_pb.ConnectionResponseFrame.ACCEPT))
            got = []
            while True:
                item = await p.recv_sharing()
                if item is None:
                    break
                if isinstance(item, tuple):
                    got.append(item[1])
                    stalled.set()
                    if item[1].packet_type == qp.PT.CONTROL:
                        break
                elif item.type == SF.CANCEL:
                    break
            self.received.set_result(got)

        self.server = await asyncio.start_server(handle, "127.0.0.1", 0)
        port = self.server.sockets[0].getsockname()[1]
        f = Path(self.dir.name, "huge.bin")
        f.write_bytes(os.urandom(40 * 1024 * 1024))
        sid = await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
        await asyncio.wait_for(stalled.wait(), 10)
        await self.svc.cancel(sid)
        got = await asyncio.wait_for(self.received, 10)
        self.assertLess(sum(len(x.payload_chunk.body) for x in got), 40 * 1024 * 1024)  # stopped early
        await self.events.wait("failed", dir="out", message="Cancelled")

    async def deaf_phone(self, after_accept):
        """A phone that accepts, then does what after_accept(peer, reader,
        writer) does (24 Dec: one that walks away)."""
        async def handle(r, w):
            p = qp.Peer(r, w, "Galaxy S24")
            await p.accept_as_receiver()
            await p.paired_keys()
            await p.recv_sharing()
            await p.send_sharing(SF.RESPONSE, connection_response=sharing_pb.ConnectionResponseFrame(
                status=sharing_pb.ConnectionResponseFrame.ACCEPT))
            await after_accept(p, r, w)
        self.server = await asyncio.start_server(handle, "127.0.0.1", 0, limit=1024)
        return self.server.sockets[0].getsockname()[1]

    async def test_cancel_ends_a_send_the_phone_no_longer_reads(self):
        gone = asyncio.Event()

        async def walk_away(p, r, w):
            w.transport.pause_reading()
            await gone.wait()
            w.transport.abort()
        port = await self.deaf_phone(walk_away)
        f = Path(self.dir.name, "huge.bin")
        f.write_bytes(bytes(40 * 1024 * 1024))
        sid = await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
        await self.events.wait("connected")
        await asyncio.sleep(0.5)  # (every buffer between them full)
        await self.svc.cancel(sid)
        await self.events.wait("failed", timeout=8, dir="out", message="Cancelled")
        for _ in range(60):
            if not self.svc.sessions:
                break
            await asyncio.sleep(0.1)
        self.assertEqual(self.svc.sessions, {})
        gone.set()

    async def test_a_stalled_write_gives_up(self):
        from nearby import transport
        gone = asyncio.Event()

        async def walk_away(p, r, w):
            w.transport.pause_reading()
            await gone.wait()
            w.transport.abort()
        port = await self.deaf_phone(walk_away)
        f = Path(self.dir.name, "huge.bin")
        f.write_bytes(bytes(40 * 1024 * 1024))
        with mock.patch.object(transport, "WRITE_STALL", 0.5):
            await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
            ev = await self.events.wait("failed", timeout=8, dir="out")
        self.assertIn("stopped responding", ev["message"])
        gone.set()

    async def test_a_phone_that_vanishes_at_the_end_isnt_shown_as_sent(self):
        async def read_then_reset(p, r, w):
            while True:
                item = await p.recv_sharing()
                if isinstance(item, tuple) and item[1].payload_chunk.flags & 1:
                    break
            await asyncio.sleep(0.2)
            w.transport.abort()
        port = await self.deaf_phone(read_then_reset)
        f = Path(self.dir.name, "a.bin")
        f.write_bytes(b"x" * 1000)
        from nearby.transport import StreamTransport, TransportClosed
        real = StreamTransport.read_frame

        async def lost(t, timeout=None):
            try:
                return await real(t, timeout)
            except TransportClosed:
                raise TransportClosed("connection reset by peer") from None
        with mock.patch.object(StreamTransport, "read_frame", lost):
            await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
            ev = await self.events.wait("failed", timeout=8, dir="out")
        self.assertIn("didn't confirm", ev["message"])
        self.assertFalse([e for e in self.events.items if e.get("ev") == "finished"])

    async def slow_end(self, read):
        """A send whose last megabytes are still on their way when it's
        handed over; `read`(reader, writer, total) is the phone's side"""
        import socket
        from nearby import sharing

        async def phone(p, r, w):
            await read(p, r, w)
        port = await self.deaf_phone(phone)
        for s in self.server.sockets:  # (little fits in the phone's own buffer)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 32 * 1024)
        f = Path(self.dir.name, "end.bin")
        f.write_bytes(bytes(SLOW_END))
        return mock.patch.object(sharing, "CONFIRM_WAIT", 0.7), port, str(f)

    async def test_a_slow_end_is_waited_for(self):
        # (24 Dec: after 30 s it said "sent" and dropped what was left)
        got = 0

        async def slowly(p, r, w):
            nonlocal got
            while data := await r.read(16 * 1024):
                got += len(data)
                if got >= SLOW_END:
                    break
                await asyncio.sleep(0.02)
            w.close()
        patched, port, f = await self.slow_end(slowly)
        with patched:
            await self.svc.send("phone", [f], host="127.0.0.1", port=port)
            await self.events.wait("finished", timeout=20, dir="out")
        self.assertGreaterEqual(got, SLOW_END)

    async def test_a_phone_that_stops_reading_the_end_isnt_shown_as_sent(self):
        gone = asyncio.Event()

        async def stop_but_talk(p, r, w):
            w.transport.pause_reading()
            while not gone.is_set():  # (its app is alive: heard all along)
                await p.send_sharing(SF.PAIRED_KEY_RESULT)
                await asyncio.sleep(0.1)
        patched, port, f = await self.slow_end(stop_but_talk)
        with patched:
            await self.svc.send("phone", [f], host="127.0.0.1", port=port)
            ev = await self.events.wait("failed", timeout=8, dir="out")
        self.assertIn("stopped responding", ev["message"])
        gone.set()

    async def test_a_phone_that_hangs_up_before_the_end_isnt_shown_as_sent(self):
        async def leave(p, r, w):
            w.transport.pause_reading()
            await asyncio.sleep(0.6)
            await p.disconnect()
            await asyncio.sleep(1)
        patched, port, f = await self.slow_end(leave)
        with patched:
            await self.svc.send("phone", [f], host="127.0.0.1", port=port)
            ev = await self.events.wait("failed", timeout=8, dir="out")
        self.assertIn("before it confirmed that everything arrived", ev["message"])

    async def test_a_cancel_never_cuts_off_the_clean_up(self):
        # (24 Dec: 2 s after Cancel the send was ended even while it was
        # putting the computer's own Wi-Fi back)
        restored = asyncio.Event()

        class Paused:
            async def restore(self):
                await asyncio.sleep(2.6)
                restored.set()

        async def read_all(p, r, w):
            while await r.read(1 << 20):
                await asyncio.sleep(0.01)
            w.close()
        port = await self.deaf_phone(read_all)
        f = Path(self.dir.name, "huge.bin")
        f.write_bytes(bytes(200 * 1024 * 1024))
        sid = await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
        self.svc.sessions[sid]["nm"] = Paused()
        await self.events.wait("connected")
        await asyncio.sleep(0.3)
        await self.svc.cancel(sid)
        await asyncio.wait_for(restored.wait(), 10)

    async def test_a_decline_is_reported(self):
        port = await self.phone_receiver(sharing_pb.ConnectionResponseFrame.REJECT)
        f = Path(self.dir.name, "a.txt")
        f.write_bytes(b"x")
        await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
        ev = await self.events.wait("declined")
        self.assertEqual(ev["reason"], "declined")

    async def test_unreachable_device_says_what_to_do(self):
        self.server = await asyncio.start_server(lambda r, w: None, "127.0.0.1", 0)
        port = self.server.sockets[0].getsockname()[1]
        self.server.close()
        await self.server.wait_closed()
        f = Path(self.dir.name, "a.txt")
        f.write_bytes(b"x")
        await self.svc.send("phone", [str(f)], host="127.0.0.1", port=port)
        ev = await self.events.wait("failed", dir="out")
        self.assertIn("Couldn't reach phone over this Wi-Fi", ev["message"])
        self.assertIn("devices reach each other", ev["message"])  # (no Bluetooth here: the way that's left)

    async def test_a_link_goes_as_a_url_the_phone_opens(self):
        async def handle(r, w):
            p = qp.Peer(r, w, "Galaxy S24")
            try:
                await p.accept_as_receiver()
                await p.paired_keys()
                intro = await p.recv_sharing()
                assert intro.type == SF.INTRODUCTION
                await p.send_sharing(SF.RESPONSE, connection_response=sharing_pb.ConnectionResponseFrame(
                    status=sharing_pb.ConnectionResponseFrame.ACCEPT))
                want = {t.payload_id: t for t in intro.introduction.text_metadata}
                got, whole = {}, set()
                while len(whole) < len(want):
                    f = await p.recv()
                    if f.v1.type != qp.V1.PAYLOAD_TRANSFER:
                        continue
                    pt = f.v1.payload_transfer
                    if pt.payload_header.id in want:
                        got[pt.payload_header.id] = got.get(pt.payload_header.id, b"") + pt.payload_chunk.body
                        if pt.payload_chunk.flags & 1:
                            whole.add(pt.payload_header.id)
                await p.disconnect()
                self.received.set_result((intro.introduction, {want[k].type: v for k, v in got.items()}))
            except Exception as e:  # noqa: BLE001
                if not self.received.done():
                    self.received.set_exception(e)

        self.server = await asyncio.start_server(handle, "127.0.0.1", 0)
        port = self.server.sockets[0].getsockname()[1]
        url = "https://example.com/a/story?x=1"
        await self.svc.send("phone", [], host="127.0.0.1", port=port, texts=[{"kind": "url", "text": url}])
        intro, got = await asyncio.wait_for(self.received, 20)
        self.assertEqual(len(intro.file_metadata), 0)
        self.assertEqual(intro.text_metadata[0].type, sharing_pb.TextMetadata.URL)
        self.assertEqual(intro.text_metadata[0].text_title, "example.com")
        self.assertEqual(got[sharing_pb.TextMetadata.URL], url.encode())
        done = await self.events.wait("finished", dir="out", timeout=20)
        self.assertEqual(done["texts"], [{"kind": "url", "text": url}])

    async def test_nothing_to_send_is_said(self):
        self.server = await asyncio.start_server(lambda r, w: None, "127.0.0.1", 0)
        await self.svc.send("phone", [], host="127.0.0.1", port=1, texts=[{"kind": "url", "text": "  "}])
        ev = await self.events.wait("failed", dir="out")
        self.assertIn("sends files", ev["message"])


if __name__ == "__main__":
    unittest.main()
