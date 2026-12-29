"""Networks, Bluetooth, cameras and readers of many kinds of computer, each a
stand-in /sys, kernel module list or service (all names and ids made up or
the makers' public ones): what's found, what's missing, and that nothing that
isn't there is offered or waited for. Nothing real is read or changed."""
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "shell/assets/scripts"

DEP = textwrap.dedent("""\
    kernel/drivers/net/wireless/realtek/rtw88/rtw88_8822bu.ko.zst: kernel/net/mac80211/mac80211.ko.zst
    kernel/drivers/net/wireless/mediatek/mt76/mt7921/mt7921u.ko.zst: kernel/net/mac80211/mac80211.ko.zst
    kernel/drivers/net/wireless/ath/ath9k/ath9k_htc.ko.zst:
    kernel/drivers/net/wireless/intel/iwlwifi/iwlwifi.ko.zst:
    kernel/drivers/net/wireless/marvell/mwifiex/mwifiex_sdio.ko.zst:
    kernel/drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcmsmac.ko.zst:
    kernel/drivers/net/wireless/broadcom/b43/b43.ko.zst:
    kernel/drivers/net/wireless/virtual/mac80211_hwsim.ko.zst:
    kernel/drivers/net/ethernet/intel/e1000e/e1000e.ko.zst:
""")
ALIAS = textwrap.dedent("""\
    # Aliases extracted from modules themselves.
    alias usb:v0BDApB812d*dc*dsc*dp*icFFiscFFipFFin* rtw88_8822bu
    alias usb:v0E8Dp7961d*dc*dsc*dp*icFFiscFFipFFin* mt7921u
    alias usb:v0CF3p9271d*dc*dsc*dp*ic*isc*ip*in* ath9k_htc
    alias pci:v00008086d00002725sv*sd*bc*sc*i* iwlwifi
    alias sdio:c*v02DFd9135* mwifiex_sdio
    alias bcma:m04BFid0812rev17cl* brcmsmac
    alias bcma:m04BFid0812rev1Dcl* b43
    alias pci:v00008086d0000156Fsv*sd*bc*sc*i* e1000e
""")


def load(name, root):
    old = os.environ.get("TESSERA_SYSTEM_ROOT")
    os.environ["TESSERA_SYSTEM_ROOT"] = str(root)
    try:
        spec = importlib.util.spec_from_file_location("t_" + name.replace("-", "_"), SCRIPTS / f"{name}.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod
    finally:
        if old is None:
            os.environ.pop("TESSERA_SYSTEM_ROOT")
        else:
            os.environ["TESSERA_SYSTEM_ROOT"] = old


class Machine(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.r = Path(self.tmp.name) / "root"
        self.bin = Path(self.tmp.name) / "bin"
        self.bin.mkdir()
        self.r.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, p, text=""):
        f = self.r / p.lstrip("/")
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text + "\n")
        return f

    def link(self, p, to):
        f = self.r / p.lstrip("/")
        f.parent.mkdir(parents=True, exist_ok=True)
        to = self.r / to.lstrip("/")
        to.mkdir(parents=True, exist_ok=True)
        f.symlink_to(to)

    def fake(self, name, script):
        f = self.bin / name
        f.write_text("#!/bin/bash\n" + script)
        f.chmod(0o755)

    def env(self):
        return dict(os.environ, PATH=f"{self.bin}:/usr/bin:/bin", TESSERA_SYSTEM_ROOT=str(self.r))


class WifiChips(Machine):
    def setUp(self):
        super().setUp()
        self.put("/usr/lib/modules/7.0.0-test/modules.dep", DEP)
        self.put("/usr/lib/modules/7.0.0-test/modules.alias", ALIAS)

    def device(self, bus, name, modalias, driver="", radio=""):
        real = f"/sys/devices/{bus}0/{name}"
        self.put(real + "/modalias", modalias)
        self.link(f"/sys/bus/{bus}/devices/{name.split('/')[-1]}", real)
        if driver:
            self.link(real + "/driver", f"/sys/bus/{bus}/drivers/{driver}")
        if radio:
            self.link(f"/sys/class/ieee80211/{radio}/device", real)

    def chips(self, *have):
        return load("wifi-hardware", self.r).chips(set(have))

    ALL = ("linux-firmware", "linux-firmware-whence", "linux-firmware-realtek", "linux-firmware-mediatek", "linux-firmware-atheros", "linux-firmware-intel",
           "linux-firmware-broadcom")

    def test_usb_sticks(self):
        self.device("usb", "1-4/1-4:1.0", "usb:v0BDApB812d0210dcEFdsc02dp01icFFiscFFipFFin00", "rtw88_8822bu", "phy1")
        self.device("usb", "1-5/1-5:1.0", "usb:v0E8Dp7961d0100dcEFdsc02dp01icFFiscFFipFFin03")
        self.device("usb", "1-6/1-6:1.0", "usb:v0CF3p9271d0108dcFFdscFFdpFFicFFisc00ip00in00")
        got = {c["id"]: c for c in self.chips(*self.ALL)}
        self.assertEqual((got["0bda:b812"]["working"], got["0bda:b812"]["firmware"]), (True, "linux-firmware-realtek"))
        self.assertEqual((got["0e8d:7961"]["working"], got["0e8d:7961"]["module"], got["0e8d:7961"]["firmwareMissing"]), (False, "mt7921u", False))
        self.assertEqual(got["0cf3:9271"]["firmware"], "linux-firmware-atheros")

    def test_firmware_left_out(self):
        self.device("sdio", "mmc1:0001:1", "sdio:c00v02DFd9135")
        c, = self.chips(*self.ALL)
        self.assertEqual((c["id"], c["firmware"], c["firmwareMissing"]), ("02df:9135", "linux-firmware-marvell", True))
        self.assertFalse(self.chips("linux-firmware")[0]["firmwareMissing"])  # (before Arch split it)
        self.assertTrue(self.chips("linux-firmware-whence")[0]["firmwareMissing"])

    def test_two_cards_none_and_an_ethernet_one(self):
        self.device("pci", "0000:00:1f.6", "pci:v00008086d0000156Fsv00001028sd00000001bc02sc00i00", "e1000e")
        self.assertEqual(self.chips(*self.ALL), [])
        self.device("pci", "0000:02:00.0", "pci:v00008086d00002725sv00008086sd00000024bc02sc80i00", "iwlwifi", "phy0")
        self.device("usb", "1-4/1-4:1.0", "usb:v0BDApB812d0210dcEFdsc02dp01icFFiscFFipFFin00", "rtw88_8822bu")
        self.assertEqual([c["working"] for c in self.chips(*self.ALL)], [True, False])

    def test_broadcoms_bus_and_a_card_lent_to_a_virtual_machine(self):
        self.put("/sys/devices/pci0/0000:03:00.0/modalias", "pci:v000014E4d00004331sv0000106Bsd000000D6bc02sc80i00")
        real = "/sys/devices/pci0/0000:03:00.0/bcma0:1"
        self.put(real + "/modalias", "bcma:m04BFid0812rev1Dcl00")
        self.link("/sys/bus/bcma/devices/bcma0:1", real)
        c, = self.chips(*self.ALL)
        self.assertEqual((c["id"], c["module"], c["firmware"], c["working"]), ("14e4:4331", "b43", "", False))
        self.device("pci", "0000:02:00.0", "pci:v00008086d00002725sv00008086sd00000024bc02sc80i00", "vfio-pci")
        self.assertEqual(len(self.chips(*self.ALL)), 1)

    def test_without_module_lists_nothing_is_claimed(self):
        with tempfile.TemporaryDirectory() as d:
            m = load("wifi-hardware", d)
            self.assertEqual(m.status(), {"chips": [], "modem": False, "cdMode": ""})

    def test_modem_and_disc_mode(self):
        m = load("wifi-hardware", self.r)
        self.link("/sys/class/net/usb0/device/driver", "/sys/bus/usb/drivers/cdc_ether")
        self.assertFalse(m.modem())  # (a phone's USB tethering isn't one)
        self.link("/sys/class/net/wwp0s20u4/device/driver", "/sys/bus/usb/drivers/cdc_mbim")
        self.assertTrue(m.modem())
        self.put("/sys/bus/usb/devices/1-3/idVendor", "0bda")
        self.put("/sys/bus/usb/devices/1-3/idProduct", "1a2b")
        self.assertEqual(m.cd_mode(), "0bda:1a2b")

    def test_what_health_says(self):
        h = load("health-check", self.r)
        c = lambda **kw: dict({"bus": "usb", "id": "0bda:b812", "module": "rtw88_8822bu", "driver": "x", "working": False,
                               "firmware": "linux-firmware-realtek", "firmwareMissing": False}, **kw)
        self.assertEqual(h.wifi_result([])["status"], "off")
        self.assertEqual(h.wifi_result([c(), c(working=True)])["status"], "ok")
        r = h.wifi_result([c(firmwareMissing=True)])
        self.assertEqual((r["status"], r["canFix"]), ("warn", False))
        self.assertIn("sudo pacman -S linux-firmware-realtek", r["fix"])
        self.assertEqual(h.wifi_result([c()])["status"], "warn")
        self.assertEqual(h.wifi_result([c(driver="")])["status"], "off")
        self.assertIn("b43-firmware", " ".join(h.wifi_result([c(module="b43", firmware="")])["steps"]))


class SystemStack(Machine):
    """system-stack.sh: the network, Wi-Fi and Bluetooth of a stand-in /sys"""

    def stack(self, names=(), units=()):
        listed = "\\n".join(names)
        found = " ".join(f'"{u}" "x" "loaded" "active"' for u in units)
        self.fake("busctl", f'''case "$*" in
            *ListUnitsByPatterns*) echo 'a(ssssssouso) {len(units)} {found}' ;;
            *--acquired*) printf '{listed}\\n' ;;
        esac''')
        self.fake("systemctl", "exit 3\n")
        out = subprocess.run(["bash", str(SCRIPTS / "system-stack.sh")], env=self.env(), capture_output=True, text=True, timeout=20)
        self.assertEqual((out.returncode, out.stderr), (0, ""))
        return dict(line.split("=", 1) for line in out.stdout.splitlines())

    def rfkill(self, n, name, soft=0, hard=0, kind="bluetooth"):
        for k, v in (("name", name), ("type", kind), ("soft", soft), ("hard", hard)):
            self.put(f"/sys/class/rfkill/rfkill{n}/{k}", str(v))

    def wifi(self, name, state):
        (self.r / f"sys/class/net/{name}/phy80211").mkdir(parents=True)
        self.put(f"/sys/class/net/{name}/operstate", state)

    def test_who_runs_the_network(self):
        self.assertEqual(self.stack()["net"], "none")
        for unit, net in (("dhcpcd@enx0a1b2c3d4e5f.service", "dhcpcd"), ("dhcpcd.service", "dhcpcd"), ("netctl-auto@wlan0.service", "netctl"),
                          ("netctl@home.service", "netctl"), ("wicked.service", "wicked"), ("wpa_supplicant@wlp0s20f3.service", "wpa_supplicant")):
            self.assertEqual(self.stack(units=[unit])["net"], net, unit)
        self.assertEqual(self.stack(["net.connman"])["net"], "connman")
        self.assertEqual(self.stack(["net.connman.iwd", "org.freedesktop.network1"])["net"], "iwd")
        # (NetworkManager first, with iwd under it or dhcpcd left on)
        self.assertEqual(self.stack(["org.freedesktop.NetworkManager", "net.connman.iwd"], ["dhcpcd.service"])["net"], "networkmanager")

    def test_two_wifi_cards_and_wifi_directs_own_link(self):
        self.assertNotIn("wifi_iface", self.stack())
        self.wifi("p2p-wlan0-3", "up")
        self.assertNotIn("wifi_iface", self.stack())
        self.wifi("wlan0", "down")
        self.wifi("wlp0s20f3", "down")
        got = self.stack()
        self.assertEqual((got["wifi_iface"], got.get("wifi_up")), ("wlan0", None))
        self.put("/sys/class/net/wlp0s20f3/operstate", "up")
        got = self.stack()
        self.assertEqual((got["wifi_iface"], got["wifi_up"]), ("wlp0s20f3", "1"))

    def test_bluetooth_blocks(self):
        state = lambda: {k: v for k, v in self.stack().items() if k in ("bt_hardware", "bt_soft", "bt_hard")}
        self.assertEqual(state(), {})
        self.rfkill(0, "phy0", hard=1, kind="wlan")
        self.assertEqual(state(), {})
        self.rfkill(1, "hci0", soft=1)
        self.assertEqual(state(), {"bt_hardware": "1", "bt_soft": "1"})
        # a USB adapter beside it: Bluetooth works
        self.rfkill(2, "hci1")
        self.assertEqual(state(), {"bt_hardware": "1"})
        self.rfkill(2, "hci1", hard=1)
        self.rfkill(1, "hci0", hard=1)
        self.assertEqual(state(), {"bt_hardware": "1", "bt_hard": "1"})
        # the maker's switch blocked in software, the radio cut by its firmware: can be lifted
        self.rfkill(1, "acme-bluetooth", soft=1)
        self.assertEqual(state(), {"bt_hardware": "1", "bt_soft": "1"})


class InstallerNetwork(Machine):
    """install.sh's services() and tessera-root.py's fix: NetworkManager is
    never started on a connection something else runs, unless you said so"""

    def services(self, active, enabled="", network="ask"):
        self.fake("systemctl", f'''
            case "$1" in
                is-active) for a in "$@"; do for u in {active}; do case "$u" in ${{a}}) exit 0 ;; esac; done; done; exit 3 ;;
                is-enabled) for a in "$@"; do case " {enabled} " in *" ${{a%.service}} "*) exit 0 ;; esac; done; exit 1 ;;
                list-unit-files) echo "$2 enabled" ;;
                list-units) for u in {active}; do echo "$u.service loaded active running X"; done ;;
            esac''')
        src = (ROOT / "install.sh").read_text()
        body = re.search(r"^NET_UNITS=\(.*?^}\n", src, re.S | re.M)[0] + re.search(r"^services\(\) \{\n.*?^    svc_on bluetooth\n", src, re.S | re.M)[0] + "}\n"
        code = f'''DRY=1 NETWORK={network} OTHER_NET=x
            run() {{ echo "RUN $*"; }}; warn() {{ echo "WARN $*"; }}; note() {{ echo "NOTE $*"; }}
            svc_on() {{ echo "ON $1"; }}
            {body}
            services'''
        p = subprocess.run(["bash", "-c", code], env=self.env(), capture_output=True, text=True, timeout=20)
        self.assertEqual(p.stderr, "")
        return p.stdout

    def test_other_services_keep_their_connection(self):
        self.assertIn("ON NetworkManager", self.services("sshd"))
        for unit in ("connman", "dhcpcd@eth0", "netctl@home", "netctl-auto@wlan0", "wpa_supplicant@wlan0", "wicked", "iwd", "systemd-networkd"):
            out = self.services(unit)
            self.assertNotIn("NetworkManager\n", out.replace("--network=networkmanager", ""), unit)
            self.assertIn("Your network stays", out, unit)

    def test_switching_when_chosen(self):
        out = self.services("dhcpcd@eth0 iwd", "dhcpcd@eth0 iwd", "yes")
        self.assertIn("RUN sudo systemctl disable dhcpcd@eth0.service", out)
        self.assertNotIn("disable iwd", out)
        self.assertIn("wifi.backend=iwd", out)
        self.assertIn("RUN sudo systemctl enable NetworkManager\n", out)  # (at the next start, never now)

    def test_the_root_fix_refuses(self):
        r = load("tessera-root", self.r)
        for unit in ("connman", "dhcpcd@eth0", "netctl@home", "iwd"):
            self.fake("systemctl", f'''case "$1" in is-active) case {unit} in $3) exit 0 ;; esac; exit 3 ;; is-enabled) exit 1 ;; *) echo CHANGED ;; esac''')
            p = subprocess.run(["/bin/sh", "-c", r.NETWORK_SCRIPT], env=self.env(), capture_output=True, text=True, timeout=10)
            self.assertEqual((p.returncode, p.stdout), (1, ""), unit)
            self.assertIn(unit.split("@")[0] + " runs your network", p.stderr)


class CameraDot(Machine):
    """camera.sh: who has a camera open"""

    def look(self, pw):
        self.put("/dev/video0")
        (self.r / "sys/class/video4linux/video0/device").mkdir(parents=True, exist_ok=True)
        self.fake("fuser", "echo ' 4242'\n")
        self.fake("cat", '[ "$1" = /proc/4242/comm ] && { echo wireplumber; exit; }\nexec /usr/bin/cat "$@"\n')
        self.fake("pw-dump", pw)
        self.fake("inotifywait", "exec sleep 20\n")
        p = subprocess.Popen(["bash", str(SCRIPTS / "camera.sh")], env=self.env(), stdout=subprocess.PIPE, text=True, start_new_session=True)
        try:
            return p.stdout.readline().strip()
        finally:
            os.killpg(p.pid, 9)
            p.wait()
            p.stdout.close()

    def test_pipewire_holding_a_camera_nobody_watches(self):
        self.assertEqual(self.look("echo '[]'\n"), "[]")
        self.assertEqual(self.look("exit 1\n"), "[wireplumber]")  # (no answer: said, to be safe)
        dump = [{"id": 1, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Video/Source"}}},
                {"id": 2, "type": "PipeWire:Interface:Node", "info": {"props": {"application.name": "Browser"}}},
                {"id": 3, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 1, "input-node-id": 2}}]
        self.assertEqual(self.look(f"echo '{json.dumps(dump)}'\n"), "[Browser]")

    def test_no_camera(self):
        p = subprocess.Popen(["bash", str(SCRIPTS / "camera.sh")], env=self.env(), stdout=subprocess.PIPE, text=True, start_new_session=True)
        try:
            self.assertEqual(p.stdout.readline().strip(), "[]")
        finally:
            os.killpg(p.pid, 9)
            p.wait()
            p.stdout.close()


class FingerprintReaders(Machine):
    def usb(self, name, vendor, product, cls):
        self.put(f"/sys/bus/usb/devices/{name}/idVendor", vendor)
        self.put(f"/sys/bus/usb/devices/{name}/idProduct", product)
        self.put(f"/sys/bus/usb/devices/{name}:1.0/bInterfaceClass", cls)

    def test_a_touchscreen_by_the_same_maker_is_not_a_reader(self):
        fp = load("fingerprint", self.r)
        self.assertIsNone(fp.find_reader())
        self.usb("1-2", "27c6", "0111", "03")
        self.assertIsNone(fp.find_reader())
        self.usb("1-3", "27c6", "5301", "ff")
        self.assertTrue(fp.find_reader()["unsupported"])


class FastPairAdapters(unittest.TestCase):
    def test_the_adapter_that_is_on(self):
        fp = load("fastpair", "/nonexistent")
        w = fp.Watcher.__new__(fp.Watcher)
        w.adapter = None
        objs = {"/org/bluez/hci0": {"org.bluez.Adapter1": {"Powered": False}}, "/org/bluez/hci1": {"org.bluez.Adapter1": {"Powered": True}}}
        w.objects = lambda *a: objs
        self.assertEqual(w.find_adapter()[0], "/org/bluez/hci1")
        objs["/org/bluez/hci0"]["org.bluez.Adapter1"]["Powered"] = True
        w.adapter = "/org/bluez/hci1"
        self.assertEqual(w.find_adapter()[0], "/org/bluez/hci1")  # (the one in use stays)
        objs.clear()
        self.assertEqual(w.find_adapter(), (None, None))

    def test_another_adapter_is_asked_afresh(self):
        fp = load("fastpair", "/nonexistent")
        w = fp.Watcher.__new__(fp.Watcher)
        w.adapter, w.monitoring, w.monitor_failed, w.scanning = "/org/bluez/hci0", False, True, False
        w.objects = lambda *a: {"/org/bluez/hci1": {"org.bluez.Adapter1": {"Powered": True}}}
        asked = []
        w.monitor = lambda: (asked.append(w.adapter), setattr(w, "monitoring", True))
        w.duty()
        w.duty()
        self.assertEqual(asked, ["/org/bluez/hci1"])


if __name__ == "__main__":
    unittest.main()
