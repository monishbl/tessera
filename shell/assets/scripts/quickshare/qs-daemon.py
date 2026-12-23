#!/usr/bin/env python3
"""Tessera's Quick Share helper (services/QuickShare.qml), over stdin/stdout.

Commands, one JSON object per line on stdin:
  {"cmd": "config", "visible": bool, "name": str, "folder": str, "pause_wifi": bool}
  {"cmd": "discover", "on": bool}
  {"cmd": "send", "to": device id, "files": [paths], "texts": [{"kind": "url"|"text", "text"}]}
                            (texts: a link the phone opens, or a note; either may be empty)
  {"cmd": "answer", "session": id, "accept": bool}
  {"cmd": "cancel", "session": id}
  {"cmd": "bluetooth_on"}   the user's "Turn on Bluetooth" (nothing else powers it)
Events, one per line on stdout: status, devices, incoming, connected,
progress, finished, declined, ended, failed, error, bluetooth (adapter
state), transport (which link a session uses, as it changes), link (how
the link is going, shown quietly with the transfer: "slow" when it stays on
Bluetooth, "auth" when a password prompt is coming) — see
nearby/service.py.

TESSERA_QS_DEBUG=1 logs what happens (frames by kind and size, no secrets) to
$XDG_RUNTIME_DIR/tessera-quickshare.log (nearby/debuglog.py).

It ends when stdin closes: the shell quit, restarted, or no longer needs it
(nothing visible, nothing being sent). It's started only for that long.
"""
import asyncio
import json
import os
import signal
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

try:
    from nearby import debuglog
    from nearby.service import QuickShareService
except ImportError as e:
    print(json.dumps({"ev": "error", "message": str(e) if "Quick Share" in str(e) else
                      f"Quick Share needs python-cryptography and python-protobuf ({e}). Install them, then try again."}),
          flush=True)
    sys.exit(1)


# The longest command line read (a send's file list is one line)
COMMAND_LIMIT = 16 * 1024 * 1024


def emit(obj):
    try:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()
    except (BrokenPipeError, ValueError):
        os._exit(0)  # the shell is gone


async def main():
    loop = asyncio.get_running_loop()
    discovery = None
    # (TESSERA_QS_NO_MDNS=1: tests, which mustn't announce on the real network)
    try:
        if os.environ.get("TESSERA_QS_NO_MDNS") == "1":
            raise ImportError
        from nearby.avahi import Avahi, AvahiUnavailable
        try:
            discovery = Avahi(loop)
        except AvahiUnavailable as e:
            emit({"ev": "error", "message": f"Finding devices needs avahi-daemon ({e}). Install avahi and start it: "
                                            "sudo systemctl enable --now avahi-daemon"})
        except (AttributeError, ValueError) as e:
            # gi present but not PyGObject (or without Gio): no discovery,
            # but receiving by address and the rest still work
            emit({"ev": "error", "message": f"Finding devices needs python-gobject ({e}). Install it, then try again."})
    except ImportError:
        pass
    # Bluetooth LE (TESSERA_QS_NO_BLE=1, and the tests' TESSERA_QS_NO_MDNS=1: off)
    ble = bus = None
    if os.environ.get("TESSERA_QS_NO_BLE") != "1" and os.environ.get("TESSERA_QS_NO_MDNS") != "1":
        try:
            from nearby.bluez import Bluetooth
            from nearby.gbus import BusUnavailable, GioBus
            try:
                bus = GioBus(loop)
                ble = Bluetooth(bus, scan_uuids=os.environ.get("TESSERA_QS_BLE_SCAN") == "uuids")
                if not await ble.start():
                    debuglog.log("daemon", "no Bluetooth adapter (yet)")
            except BusUnavailable as e:
                debuglog.log("daemon", f"no Bluetooth: {e}")
                ble = None
        except ImportError:
            pass
    from nearby.wifi import NmWifi, WifiHelper
    # (a run that ended mid-transfer may have left the Wi-Fi on its link)
    await NmWifi.recover()
    from nearby.links import LinkMemory
    from nearby import identity
    me, how = identity.load()
    # (to the shell's log: whether phones see the same device as before)
    print(f"quickshare: identity {how}; mDNS {'on' if discovery else 'off'}, Bluetooth LE {'on' if ble else 'off'}",
          file=sys.stderr, flush=True)
    service = QuickShareService(emit, discovery, ble=ble, helper=WifiHelper(), memory=LinkMemory(), identity=me,
                               renew=identity.renew)
    service.emit_bluetooth()

    # (a command is one line: thousands of files make a long one, and past
    # asyncio's own 64 KiB readline raised and no command was read again; 24 Dec)
    reader = asyncio.StreamReader(limit=COMMAND_LIMIT)
    await loop.connect_read_pipe(lambda: asyncio.StreamReaderProtocol(reader), sys.stdin)
    stop = asyncio.Event()
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, stop.set)

    async def commands():
        # (however this ends, the helper does too: the shell starts it again)
        try:
            await read_commands()
        finally:
            stop.set()

    async def read_commands():
        while True:
            try:
                line = await reader.readline()
            except ValueError:
                emit({"ev": "error", "message": "Quick Share: that's too many files at once. Send fewer at a time."})
                continue
            if not line:
                break
            try:
                c = json.loads(line)
            except ValueError:
                continue
            if not isinstance(c, dict):
                continue
            kind = c.get("cmd")
            try:
                if kind == "config":
                    await service.configure(c.get("visible"), c.get("name"), c.get("folder"), c.get("pause_wifi"))
                elif kind == "discover":
                    await service.discover(bool(c.get("on")))
                elif kind == "send":
                    await service.send(c.get("to", ""), [str(p) for p in c.get("files", [])],
                                       texts=[t for t in c.get("texts", []) if isinstance(t, dict)])
                elif kind == "answer":
                    service.answer(c.get("session"), bool(c.get("accept")))
                elif kind == "cancel":
                    await service.cancel(c.get("session"))
                elif kind == "bluetooth_on":
                    await service.bluetooth_on()
            except Exception as e:  # noqa: BLE001 (one bad command mustn't end the helper)
                emit({"ev": "error", "message": f"Quick Share: {e}"})

    task = asyncio.ensure_future(commands())
    await stop.wait()
    task.cancel()
    await service.close()
    if discovery is not None:
        await discovery.close()
    if bus is not None:
        await bus.close()


if __name__ == "__main__":
    asyncio.run(main())
