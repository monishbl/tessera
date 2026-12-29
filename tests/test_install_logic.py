"""The installer's decisions, against fake commands on PATH: the versions it
reads from compat.json, where the "start Hyprland on tty1" lines go for your
login shell, the keyboard layout it writes (tools/keyboard-lua.sh) and the
packages Software Update would install (tools/tessera-packages.sh). Nothing
real is installed or asked; install.sh's functions are run on their own."""
import os
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class Fakes(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.bin = self.d / "bin"
        self.bin.mkdir()
        self.home = self.d / "home"
        self.home.mkdir()
        self.env = dict(os.environ, PATH=f"{self.bin}:/usr/bin:/bin", HOME=str(self.home), XDG_CONFIG_HOME=str(self.home / ".config"))
        self.env.pop("ZDOTDIR", None)

    def tearDown(self):
        self.tmp.cleanup()

    def fake(self, name, script):
        f = self.bin / name
        f.write_text("#!/bin/sh\n" + textwrap.dedent(script))
        f.chmod(0o755)


class InstallerFunctions(Fakes):
    def bash(self, code):
        """install.sh's helper functions (not its steps), then code."""
        functions = subprocess.run(
            ["sed", "-n", "/^compat() {/,/^}/p; /^version_ge() /p; /^hypr_tested() {/,/^}/p; /^login_profile() {/,/^}/p",
             str(ROOT / "install.sh")], capture_output=True, text=True, check=True).stdout
        script = f'ROOT={ROOT}; CONFIG="$XDG_CONFIG_HOME"\n{functions}\n' + \
            'NEED_HYPRLAND=$(compat hyprland min) HYPR_MAX=$(compat hyprland max)\n' + \
            'QS_BUNDLED=$(compat quickshell bundled) NEED_QUICKSHELL=$(compat quickshell min)\n' + code
        return subprocess.run(["bash", "-c", script], env=self.env, capture_output=True, text=True, timeout=10).stdout.strip()

    def test_versions_come_from_compat_json(self):
        import json
        c = json.loads((ROOT / "compat.json").read_text())
        self.assertEqual(self.bash('echo "$NEED_HYPRLAND $HYPR_MAX $NEED_QUICKSHELL $QS_BUNDLED"'),
                         f'{c["hyprland"]["min"]} {c["hyprland"]["max"]} {c["quickshell"]["min"]} {c["quickshell"]["bundled"]}')

    def test_newer_hyprland_than_tested(self):
        out = self.bash('HYPR_MAX=0.56.x; for v in 0.56.0 0.56.2 0.57.0 0.60.1 1.0.0; do hypr_tested $v && echo "$v ok" || echo "$v newer"; done; '
                        'HYPR_MAX=0.57.1; hypr_tested 0.57.1 && echo exact-ok; hypr_tested 0.57.2 || echo exact-newer')
        self.assertEqual(out.split("\n"), ["0.56.0 ok", "0.56.2 ok", "0.57.0 newer", "0.60.1 newer", "1.0.0 newer", "exact-ok", "exact-newer"])
        # (compat.json's range since 0.57 support: both 0.56 and 0.57 releases)
        out = self.bash('HYPR_MAX=0.57.x; for v in 0.56.2 0.57.1 0.57.2 0.58.0; do hypr_tested $v && echo "$v ok" || echo "$v newer"; done')
        self.assertEqual(out.split("\n"), ["0.56.2 ok", "0.57.1 ok", "0.57.2 ok", "0.58.0 newer"])

    def test_tty_autostart_goes_where_your_login_shell_looks(self):
        def profile(shell, *existing):
            for f in existing:
                (self.home / f).write_text("")
            self.fake("getent", f'echo "me:x:1000:1000::/home/me:{shell}"\n')
            out = self.bash("login_profile")
            for f in existing:
                (self.home / f).unlink()
            return out.replace(str(self.home), "~")
        self.assertEqual(profile("/bin/bash"), "~/.bash_profile")
        self.assertEqual(profile("/bin/bash", ".profile"), "~/.profile")  # (bash reads that one when there's no .bash_profile)
        self.assertEqual(profile("/usr/bin/bash", ".bash_profile", ".profile"), "~/.bash_profile")
        self.assertEqual(profile("/usr/bin/zsh"), "~/.zprofile")
        self.assertEqual(profile("/usr/bin/fish"), "~/.config/fish/conf.d/tessera-start-hyprland.fish")
        self.assertEqual(profile("/bin/dash"), "~/.profile")
        self.assertEqual(profile("/usr/bin/nu"), "~/.config/nushell/login.nu")
        # (a shell that reads none of these: nothing is written where it never looks)
        self.assertEqual(profile("/usr/bin/elvish"), "")
        # (ZDOTDIR set in ~/.zshenv: only zsh knows)
        (self.home / "zdot").mkdir()
        self.fake("zsh", f'echo "{self.home}/zdot"\n')
        self.assertEqual(profile("/usr/bin/zsh"), "~/zdot/.zprofile")
        self.fake("zsh", 'echo ""\n')
        self.assertEqual(profile("/usr/bin/zsh"), "~/.zprofile")


class SetupFunctions(Fakes):
    """The keyring at login, the GPU file, the AUR helper and the old
    hyprland.conf's suggestions."""
    def fn(self, names, code, **env):
        pattern = "; ".join(f"/^{n}() {{/,/^}}/p" for n in names)
        functions = subprocess.run(["sed", "-n", pattern + "; /^KEYRING_MARK=/p", str(ROOT / "install.sh")],
                                   capture_output=True, text=True, check=True).stdout
        # (ROOT: pam_with_keyring is the root helper's, run as you)
        functions += f"\nsource {ROOT}/tools/packages.sh; source {ROOT}/tools/gpu.sh"
        p = subprocess.run(["/bin/bash", "-c", functions + "\n" + code], env=dict(self.env, ROOT=str(ROOT), **env), capture_output=True, text=True, timeout=10)
        return p.returncode, p.stdout

    # Arch's /etc/pam.d/greetd (the greetd package)
    GREETD = "#%PAM-1.0\n\nauth       required     pam_securetty.so\nauth       requisite    pam_nologin.so\n" \
             "auth       include      system-local-login\naccount    include      system-local-login\n" \
             "session    include      system-local-login\n"

    def test_keyring_lines_after_the_last_auth_and_session(self):
        pam = self.d / "greetd"
        pam.write_text(self.GREETD)
        code, out = self.fn(["pam_with_keyring"], f"pam_with_keyring {pam}")
        self.assertEqual(code, 0)
        lines = out.splitlines()
        i = lines.index("auth       include      system-local-login")
        self.assertEqual(lines[i + 1:i + 3], ["# tessera: unlock the keyring with the login password",
                                              "-auth      optional     pam_gnome_keyring.so"])
        self.assertEqual(lines[-2:], ["# tessera: unlock the keyring with the login password",
                                      "-session   optional     pam_gnome_keyring.so auto_start"])
        # once only; never next to KWallet's; nothing for a missing file
        pam.write_text(out)
        self.assertEqual(self.fn(["pam_with_keyring"], f"pam_with_keyring {pam}")[0], 1)
        pam.write_text(self.GREETD + "-session   optional     pam_kwallet5.so auto_start\n")
        self.assertEqual(self.fn(["pam_with_keyring"], f"pam_with_keyring {pam}")[0], 1)
        self.assertEqual(self.fn(["pam_with_keyring"], f"pam_with_keyring {self.d}/none")[0], 1)
        # uninstall.sh's sed takes exactly those lines out again
        pam.write_text(out)
        subprocess.run(["sed", "-i", "/# tessera: unlock the keyring/,+1d", str(pam)], check=True)
        self.assertEqual(pam.read_text(), self.GREETD)

    def gpus(self, *vendors, nvidia=None, lspci=""):
        sys_root = self.d / "sys-root"
        subprocess.run(["rm", "-rf", str(sys_root)])
        for i, v in enumerate(vendors):
            card = sys_root / f"sys/class/drm/card{i}/device"
            card.mkdir(parents=True)
            (card / "vendor").write_text(v + "\n")
        if nvidia:
            (sys_root / "sys/module/nvidia_drm").mkdir(parents=True)
            (sys_root / "sys/module/nvidia").mkdir(parents=True)
            (sys_root / "sys/module/nvidia/version").write_text(nvidia + "\n")
        self.fake("lspci", f"printf '%s\\n' '{lspci}'\n")
        env = {"TESSERA_SYSTEM_ROOT": str(sys_root)}
        vendors_out = self.fn([], "gpu_vendors", **env)[1]
        code, lua = self.fn(["gpu_lua"], f'gpu_lua "$(cat <<"EOF"\n{vendors_out}EOF\n)"', **env)
        return vendors_out.split(), code, lua

    def test_gpu_file_only_for_nvidia(self):
        self.assertEqual(self.gpus("0x8086")[:2], (["intel"], 1))
        self.assertEqual(self.gpus(lspci="01:00.0 VGA compatible controller [0300]: AMD [1002:73df]")[:2], (["amd"], 1))
        vendors, code, lua = self.gpus("0x10de", nvidia="570.144")
        self.assertEqual((vendors, code), (["nvidia"], 0))
        self.assertIn('\nhl.env("LIBVA_DRIVER_NAME", "nvidia")', lua)
        self.assertIn('\nhl.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia")', lua)
        self.assertIn('\nhl.env("NVD_BACKEND", "direct")', lua)
        self.assertNotIn("no_hardware_cursors", lua)  # (555 and newer: Hyprland's default works)
        self.assertIn("no_hardware_cursors = true", self.gpus("0x10de", nvidia="550.120")[2])
        # hybrid graphics: nothing forced, the lines are suggestions
        vendors, code, lua = self.gpus("0x8086", "0x10de", nvidia="570.144")
        self.assertEqual((vendors, code), (["intel", "nvidia"], 0))
        self.assertIn('-- hl.env("LIBVA_DRIVER_NAME", "nvidia")', lua)
        self.assertNotIn('\nhl.env(', lua)
        luac = subprocess.run(["sh", "-c", "command -v luac"], capture_output=True, text=True).stdout.strip()
        if luac:
            f = self.d / "gpu.lua"
            f.write_text(self.gpus("0x10de", nvidia="550.1")[2])
            self.assertEqual(subprocess.run([luac, "-p", str(f)], capture_output=True).returncode, 0)

    # vendor, device, kernel driver -> what's installed for its video
    MACHINES = [
        ("Intel, Alder Lake", [("8086", "46a8", "i915")], "intel-media-driver"),
        ("Intel, Lunar Lake on xe", [("8086", "64a0", "xe")], "intel-media-driver"),
        ("Intel, Ivy Bridge", [("8086", "0166", "i915")], "libva-intel-driver"),
        ("Intel, Haswell", [("8086", "0a16", "i915")], "libva-intel-driver"),
        ("Intel, Braswell", [("8086", "22b1", "i915")], "libva-intel-driver"),
        ("Intel, a 2006 one", [("8086", "27a2", "i915")], ""),
        ("Haswell and an Arc card", [("8086", "0412", "i915"), ("8086", "56a0", "i915")], "intel-media-driver libva-intel-driver"),
        ("AMD", [("1002", "73df", "amdgpu")], ""),
        ("AMD, radeon", [("1002", "6779", "radeon")], ""),
        ("AMD and AMD", [("1002", "1681", "amdgpu"), ("1002", "73ef", "amdgpu")], ""),
        ("NVIDIA", [("10de", "2684", "nvidia")], "libva-nvidia-driver"),
        ("NVIDIA on nouveau", [("10de", "2684", "nouveau")], ""),
        ("Intel and NVIDIA", [("8086", "46a8", "i915"), ("10de", "25a2", "nvidia")], "intel-media-driver libva-nvidia-driver"),
        ("NVIDIA for a virtual machine", [("8086", "46a8", "i915"), ("10de", "25a2", "vfio-pci")], "intel-media-driver"),
        ("QEMU virtio", [("1af4", "1050", "virtio-pci")], ""),
        ("QEMU QXL", [("1b36", "0100", "qxl")], ""),
        ("VMware", [("15ad", "0405", "vmwgfx")], ""),
        ("VirtualBox", [("80ee", "beef", "vboxvideo")], ""),
        ("Hyper-V, DisplayLink, the firmware's: no PCI ids", [("", "", "hyperv_drm"), ("", "", "evdi")], ""),
        ("a server's display chip", [("1a03", "2000", "ast")], ""),
        ("no graphics at all", [], ""),
    ]

    def machine(self, cards):
        root = self.d / "machine"
        subprocess.run(["rm", "-rf", str(root)])
        root.mkdir()
        for i, (v, dev, drv) in enumerate(cards):
            c = root / f"sys/class/drm/card{i}/device"
            (root / "sys/drivers" / drv).mkdir(parents=True, exist_ok=True)
            c.mkdir(parents=True)
            (c / "driver").symlink_to(root / "sys/drivers" / drv)
            if v:
                (c / "vendor").write_text(f"0x{v}\n")
                (c / "device").write_text(f"0x{dev}\n")
        return {"TESSERA_SYSTEM_ROOT": str(root)}

    def test_the_video_driver_for_each_gpu(self):
        self.fake("lspci", "exit 0\n")
        self.fake("pacman", "exit 1\n")
        for name, cards, want in self.MACHINES:
            with self.subTest(name):
                code, out = self.fn([], "set -uo pipefail; gpu_video_packages", **self.machine(cards))
                self.assertEqual((code, " ".join(out.split())), (0, want))
        # no driver loaded (nomodeset): lspci's ids
        self.fake("lspci", "echo '00:02.0 VGA compatible controller [0300]: Intel Corporation 3rd Gen [8086:0166] (rev 09)'\n")
        self.assertEqual(self.fn([], "gpu_video_packages", **self.machine([]))[1].split(), ["libva-intel-driver"])
        self.fake("lspci", "exit 0\n")
        # libva-vdpau-driver conflicts with NVIDIA's: pacman would stop the install
        self.fake("pacman", '[ "$2" = libva-vdpau-driver ]\n')
        self.assertEqual(self.fn([], "gpu_video_packages", **self.machine([("10de", "2684", "nvidia")]))[1], "")

    def test_why_nothing_can_draw(self):
        root = self.d / "norender"
        (root / "proc").mkdir(parents=True)
        cmdline = root / "proc/cmdline"
        cmdline.write_text("root=/dev/sda2 rw quiet\n")
        say = lambda virt: self.fn(["render_note"], f'warn() {{ echo "$*"; }}; VIRT={virt}; render_note', TESSERA_SYSTEM_ROOT=str(root))[1]
        self.assertIn("3D acceleration", say("kvm"))
        self.assertIn("No graphics driver", say("none"))
        cmdline.write_text("root=/dev/sda2 rw nomodeset quiet\n")
        self.assertIn("nomodeset", say("none"))
        (root / "dev/dri").mkdir(parents=True)
        (root / "dev/dri/renderD128").touch()
        self.assertEqual(say("none"), "")

    def test_nouveau_gets_nothing_of_nvidias(self):
        import shutil
        lua = shutil.which("lua")
        if not lua:
            self.skipTest("requires Lua")
        f = self.d / "gpu.lua"
        f.write_text('hl = { env = function(k, v) print(k) end, config = function() print("cursor") end }\n' + self.gpus("0x10de", nvidia="550.1")[2])
        run = lambda: subprocess.run([lua, str(f)], env=dict(self.env, TESSERA_SYSFS=str(self.d / "sys-root/sys")), capture_output=True, text=True, timeout=10).stdout.split()
        self.assertEqual(run(), ["LIBVA_DRIVER_NAME", "__GLX_VENDOR_LIBRARY_NAME", "NVD_BACKEND", "cursor"])
        (self.d / "sys-root/sys/module/nvidia/version").unlink()
        self.assertEqual(run(), [])

    def install_helper(self, *tools, answer="n", pick="yay"):
        # (only these tools: the computer's own yay or paru mustn't count)
        for t in ("basename", "mktemp", "rm", "dirname"):
            (self.bin / t).symlink_to(subprocess.run(["sh", "-c", f"command -v {t}"], capture_output=True, text=True).stdout.strip())
        for t in tools:
            self.fake(t, "")
        self.fake("git", "echo git \"$@\"\n")
        code = (f'DEPS=1 DRY=1 YES=0 DIM="" R="" AUR_HELPER={pick}; note() {{ echo "note: $*"; }}; say() {{ echo "$*"; }}; '
                f'ask() {{ echo "asked: $1"; [ {answer} = y ]; }}; run() {{ echo "would run: $*"; }}; install_aur_helper; echo "exit $?"')
        out = self.fn(["aur_helper", "install_aur_helper"], code, PATH=str(self.bin))[1]
        for t in list(self.bin.iterdir()):
            t.unlink()
        return out

    def test_aur_helper_yay_paru_or_ask_on_manjaro(self):
        self.assertIn("note: paru is installed", self.install_helper("paru"))
        self.assertIn("note: yay is installed", self.install_helper("yay", "paru"))
        out = self.install_helper()
        self.assertNotIn("asked", out)  # (plain Arch: always set up)
        self.assertIn("would run: git clone --depth 1 https://aur.archlinux.org/yay-bin.git", out)
        out = self.install_helper("pamac")
        self.assertIn("asked: Install yay too", out)
        self.assertNotIn("git clone", out)
        self.assertIn("exit 0", out)
        self.assertIn("would run: git clone", self.install_helper("pamac", answer="y"))
        # (paru picked: paru-bin; none: nothing, said so)
        self.assertIn("would run: git clone --depth 1 https://aur.archlinux.org/paru-bin.git", self.install_helper(pick="paru"))
        out = self.install_helper(pick="none")
        self.assertIn("note: Skipped: no AUR helper chosen", out)
        self.assertNotIn("git clone", out)

    def decide(self, *tools, yes=1, flag=""):
        for t in ("basename",):
            (self.bin / t).symlink_to(subprocess.run(["sh", "-c", f"command -v {t}"], capture_output=True, text=True).stdout.strip())
        for t in tools:
            self.fake(t, "")
        code = (f'DEPS=1 DRY=0 PLAN_ONLY=0 YES={yes} AUR_HELPER="{flag}"; feature_off() {{ return 1; }}; '
                'decide_aur_helper; echo "helper=$AUR_HELPER"')
        out = self.fn(["aur_helper", "unattended", "decide_aur_helper"], code, PATH=str(self.bin))[1]
        for t in list(self.bin.iterdir()):
            t.unlink()
        return out.strip().splitlines()[-1]

    def test_the_aur_helper_choice(self):
        self.assertEqual(self.decide(), "helper=yay")  # (--yes: yay)
        self.assertEqual(self.decide(flag="paru"), "helper=paru")
        self.assertEqual(self.decide(flag="none"), "helper=none")
        # (one there already: that one, whatever was asked)
        self.assertEqual(self.decide("paru", flag="yay"), "helper=paru")


class OldConfig(Fakes):
    def test_suggestions_from_an_old_hyprland_conf(self):
        hypr = self.home / ".config/hypr"
        hypr.mkdir(parents=True)
        (hypr / "monitors.conf").write_text("monitor = DP-1, 2560x1440@144, 0x0, 1.25\nmonitor = HDMI-A-1, disable\n")
        (hypr / "hyprland.conf.pre-tessera").write_text(textwrap.dedent("""\
            # my config
            $terminal = kitty
            source = ~/.config/hypr/monitors.conf
            env = LIBVA_DRIVER_NAME,nvidia
            env = XCURSOR_SIZE,24
            exec-once = waybar
            exec-once = $terminal --class "dropdown" ## not a comment
            input {
                kb_layout = de
                kb_variant = nodeadkeys
                touchpad {
                    natural_scroll = true
                }
            }
            """))
        out = hypr / "tessera/from-your-old-config.lua"
        out.parent.mkdir()
        p = subprocess.run(["python3", "-I", str(ROOT / "tools/old-hypr-config.py"), str(hypr / "hyprland.conf.pre-tessera"), str(out)],
                           env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("2 display lines, keyboard de (nodeadkeys), 2 env lines (NVIDIA: LIBVA_DRIVER_NAME), 2 exec-once", p.stdout)
        self.assertIn("~/.config/hypr/tessera/from-your-old-config.lua", p.stdout)
        lua = out.read_text()
        self.assertIn('-- hl.monitor({ output = "DP-1", mode = "2560x1440@144", position = "0x0", scale = 1.25 })', lua)
        self.assertIn("-- (by hand, from: monitor = HDMI-A-1, disable)", lua)
        self.assertIn('-- hl.config({ input = { kb_layout = "de", kb_variant = "nodeadkeys" } })', lua)
        self.assertIn('-- hl.env("XCURSOR_SIZE", "24")', lua)
        self.assertIn('hl.exec_cmd("waybar") end) -- (Tessera does this itself)', lua)
        self.assertIn('hl.exec_cmd("kitty --class \\"dropdown\\" # not a comment")', lua)
        # every line is off
        self.assertEqual([l for l in lua.splitlines() if l and not l.startswith("--")], [])
        # nothing to carry over: no file, nothing said
        (hypr / "empty.conf").write_text("# nothing\ngeneral {\n gaps_in = 4\n}\n")
        p = subprocess.run(["python3", "-I", str(ROOT / "tools/old-hypr-config.py"), str(hypr / "empty.conf"), str(self.d / "x.lua")],
                           env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual((p.returncode, p.stdout), (0, ""))
        self.assertFalse((self.d / "x.lua").exists())


    def old_config(self, main):
        out = self.d / "from-old.lua"
        out.unlink(missing_ok=True)
        p = subprocess.run(["python3", "-I", str(ROOT / "tools/old-hypr-config.py"), str(main), str(out)],
                           env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.returncode, 0, p.stderr)
        text = out.read_text() if out.exists() else ""
        self.assertEqual([l for l in text.splitlines() if l and not l.startswith("--")], [])
        return text, p.stdout

    def test_paths_with_variables_and_a_backup_folder(self):
        # (JaKooLit's Hyprland-Dots, config/hypr/hyprland.conf: every file is
        # named through $configs = $HOME/…; read from the backup, whose files
        # are the ones to read, not the folder's that Tessera now has)
        kept = self.home / ".config/hypr.pre-tessera"
        (kept / "configs").mkdir(parents=True)
        (kept / "hyprland.conf").write_text("$configs = $HOME/.config/hypr/configs # Default Configs directory path\n"
                                            "source= $configs/ENV.conf # Environment\nsource = $HOME/.config/hypr/monitors.conf\n")
        (kept / "configs/ENV.conf").write_text("env = GDK_SCALE,2\ninput {\n  kb_layout = se\n}\n")
        (kept / "monitors.conf").write_text("monitorv2 {\n  output = DP-1\n  mode = 2560x1440@144\n  scale = 1.25\n  disabled = no\n}\n")
        text, said = self.old_config(kept / "hyprland.conf")
        self.assertIn('-- hl.env("GDK_SCALE", "2")', text)
        self.assertIn('-- hl.monitor({ output = "DP-1", mode = "2560x1440@144", scale = 1.25, disabled = false })', text)
        self.assertIn("1 display line, keyboard se, 1 env line", said)

    def test_a_lua_config_in_several_files(self):
        # (end4's and ML4W's: hyprland.lua requires its parts by name; others dofile them)
        kept = self.home / ".config/hypr.pre-tessera"
        (kept / "conf").mkdir(parents=True)
        (kept / "hyprland.lua").write_text('''local dir = os.getenv("HOME") .. "/.config/hypr"
            require("conf.monitor") -- require("conf.off")
            require("missing")
            dofile(dir .. "/conf/env.lua")
            hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })
            hl.config({ input = { kb_layout = "de", kb_variant = 'nodeadkeys' } })
            hl.bind("SUPER + T", hl.dsp.exec_cmd("not-a-start"))
            ''')
        (kept / "conf/off.lua").write_text('hl.env("OFF", "1")\n')
        (kept / "conf/monitor.lua").write_text('--[[ hl.monitor({ output = "OLD" }) ]]\nhl.monitor({\n  output = "desc:A (B) C",\n  scale = 1.5,\n})\n'
                                               'require("conf.monitor")\n')
        (kept / "conf/env.lua").write_text('hl.env("XCURSOR_SIZE", "24")\nhl.env("X", home .. "/y")\n'
                                           'hl.on("hyprland.start", function()\n hl.exec_cmd("waybar")\n --hl.exec_cmd("off")\nend)\nhl.env("cut"')
        text, said = self.old_config(kept / "hyprland.lua")
        self.assertIn('-- hl.monitor({\n--   output = "desc:A (B) C",\n--   scale = 1.5,\n-- })', text)
        self.assertIn('-- hl.env("XCURSOR_SIZE", "24")', text)
        self.assertIn('-- hl.env("X", home .. "/y")', text)
        self.assertIn('hl.exec_cmd("waybar") end) -- (Tessera does this itself)', text)
        for gone in ("OLD", "OFF", '"off"', "not-a-start", '"preferred"', "cut"):
            self.assertNotIn(gone, text)
        self.assertIn("1 display line, keyboard de (nodeadkeys), 1 env line, 1 exec-once", said)

    def test_another_hyprland_package_that_is_too_old(self):
        self.fake("pacman", 'case "$*" in "-Qq hyprland") echo hyprland-git ;; esac\n')
        code = 'NEED_HYPRLAND=0.56.0; say() { echo "$*"; }; hypr_too_old 0.53.1'
        self.assertIn("yay -S hyprland-git", self.one_line(code))

    def one_line(self, code):
        src = (ROOT / "install.sh").read_text().splitlines()
        pick = "\n".join(l for l in src if l.startswith("hypr_package() {"))
        body = (ROOT / "install.sh").read_text()
        body = body[body.index("hypr_too_old() {"):]
        body = body[:body.index("\n}\n") + 3]
        return subprocess.run(["bash", "-c", pick + "\n" + body + code], env=self.env, capture_output=True, text=True, timeout=10).stdout


class QtTheme(Fakes):
    def test_qt6ct_only_when_set_up_and_kde_isnt_there_or_asked_for(self):
        fn = subprocess.run(["sed", "-n", "/^qt6ct_chosen() {/,/^}/p", str(ROOT / "shell/assets/scripts/launch-shell.sh")],
                            capture_output=True, text=True, check=True).stdout
        plugins = self.d / "root/usr/lib/qt6/plugins/platformthemes"
        plugins.mkdir(parents=True)
        cfg = self.home / ".config"

        def chosen():
            return subprocess.run(["bash", "-c", fn + "\nqt6ct_chosen"], env=dict(self.env, TESSERA_SYSTEM_ROOT=str(self.d / "root")),
                                  capture_output=True, timeout=10).returncode == 0
        (plugins / "KDEPlasmaPlatformTheme6.so").write_text("")
        self.assertFalse(chosen())  # (no qt6ct)
        (cfg / "qt6ct").mkdir(parents=True)
        (cfg / "qt6ct/qt6ct.conf").write_text("[Appearance]\n")
        (plugins / "libqt6ct.so").write_text("")
        self.assertFalse(chosen())  # KDE's is there and nothing asks for qt6ct
        (cfg / "environment.d").mkdir()
        (cfg / "environment.d/qt.conf").write_text("QT_QPA_PLATFORMTHEME=qt6ct\n")
        self.assertTrue(chosen())
        (cfg / "environment.d/qt.conf").unlink()
        (plugins / "KDEPlasmaPlatformTheme6.so").unlink()
        self.assertTrue(chosen())  # (no KDE theme to use)


class KeyboardLayout(Fakes):
    def write(self, status, *folder):
        self.fake("localectl", f"cat <<'EOF'\n{status}\nEOF\n")
        out = self.d / "tessera/keyboard.lua"
        p = subprocess.run([str(ROOT / "tools/keyboard-lua.sh"), str(out), *map(str, folder)], env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.returncode, 0, p.stderr)
        return out.read_text() if out.exists() else None, p.stdout

    def test_your_layout_variant_model_and_options(self):
        lua, said = self.write("   System Locale: LANG=de_DE.UTF-8\n       VC Keymap: de-latin1\n      X11 Layout: de,us\n"
                               "       X11 Model: pc105\n     X11 Variant: nodeadkeys,\n     X11 Options: grp:alt_shift_toggle,caps:escape")
        self.assertIn('hl.config({ input = { kb_layout = "de,us", kb_variant = "nodeadkeys,", kb_model = "pc105", '
                      'kb_options = "grp:alt_shift_toggle,caps:escape" } })', lua)
        self.assertIn("de,us", said)
        lua, _ = self.write("      X11 Layout: fr")
        self.assertIn('{ kb_layout = "fr" }', lua)

    def test_without_one_the_layout_you_typed_with_or_the_consoles(self):
        # (an Arch set up by its guide: KEYMAP only; localectl says no X11 layout)
        table = self.d / "usr/share/systemd/kbd-model-map"
        table.parent.mkdir(parents=True)
        table.write_text("# a comment\nde-latin1\t\tde\tpc105\t-\tterminate:ctrl_alt_bksp\ncz-qwertz cz pc105 bksl x\n")
        self.env["TESSERA_SYSTEM_ROOT"] = str(self.d)
        self.assertIn('{ kb_layout = "de", kb_model = "pc105" }', self.write("       VC Keymap: de-latin1\n      X11 Layout: (unset)")[0])
        self.assertIn('{ kb_layout = "cz", kb_variant = "bksl", kb_model = "pc105" }', self.write("       VC Keymap: cz-qwertz\n      X11 Layout: n/a")[0])
        self.assertIsNone(self.write("       VC Keymap: strange\n")[0])
        old = self.home / ".config/hypr.pre-tessera"
        old.mkdir(parents=True)
        (old / "hyprland.conf").write_text("input {\n kb_layout = fr\n kb_options = caps:escape\n}\n")
        want = '{ kb_layout = "fr", kb_options = "caps:escape" }'
        self.assertIn(want, self.write("       VC Keymap: us\n      X11 Layout: us\n", old)[0])
        self.assertIn(want, self.write("       VC Keymap: n/a\n", old)[0])
        # (one you set for the whole system wins)
        self.assertIn('{ kb_layout = "es" }', self.write("      X11 Layout: es\n", old)[0])

    def test_only_a_console_keymap(self):
        # (29 Dec: a hand-written vconsole.conf, as Arch's installation guide has it; the rest: test_login_switch.py)
        maps = self.d / "root/usr/share/systemd"
        maps.mkdir(parents=True)
        (maps / "kbd-model-map").write_text("de-latin1\t\tde\tpc105\t-\tterminate:ctrl_alt_bksp\t-\n")
        self.env["TESSERA_SYSTEM_ROOT"] = str(self.d / "root")
        lua, said = self.write("   System Locale: LANG=de_DE.UTF-8\n       VC Keymap: de-latin1\n      X11 Layout: (unset)")
        self.assertIn('{ kb_layout = "de", kb_model = "pc105" }', lua)
        self.assertIn("de", said)
        # (one chosen in Settings or custom.lua, with none written: that one stays)
        cfg = self.home / ".config"
        for f, text, kept in (("tessera/keyboard-layouts.lua", "\n", True), ("hypr/custom.lua", 'hl.config({ input = { kb_layout = "us" } })\n', True),
                              ("hypr/custom.lua", '-- kb_layout = "us"\n', False)):
            (self.d / "tessera/keyboard.lua").unlink(missing_ok=True)
            (cfg / f).parent.mkdir(parents=True, exist_ok=True)
            (cfg / f).write_text(text)
            self.assertEqual(self.write("       VC Keymap: de-latin1\n      X11 Layout: (unset)")[0] is None, kept, f + text)
            (cfg / f).unlink()

    def test_no_layout_or_an_odd_one_leaves_the_default(self):
        self.write("      X11 Layout: fr")
        self.assertIsNone(self.write("   System Locale: LANG=C.UTF-8\n       VC Keymap: n/a\n      X11 Layout: n/a")[0])
        self.assertIsNone(self.write('      X11 Layout: us" } }) os.execute("rm -rf ~')[0])


class PackagesForSoftwareUpdate(Fakes):
    def status(self, **over):
        return self.answer(**over)["missing"]

    def answer(self, installed="", lspci="exit 0\n", absent=""):
        # pacman: nothing Tessera lists is installed except what's named; every
        # package is in the repositories
        self.fake("pacman", f'''
            case "$1" in
                -T) shift; [ "$1" = -- ] && shift; for p; do case " {installed} " in *" $p "*) ;; *) echo "$p" ;; esac; done ;;
                -Si|-Sg) case " {absent} " in *" $3 "*) exit 1 ;; esac; exit 0 ;;
                -Qq) shift; [ "$1" = -- ] && shift; case " {installed} " in *" $1 "*) exit 0 ;; esac; exit 1 ;;
            esac
        ''')
        self.fake("systemctl", "exit 3\n")
        self.fake("lspci", lspci)
        self.env["TESSERA_SYSTEM_ROOT"] = str(self.d)  # (not this computer's graphics)
        p = subprocess.run([str(ROOT / "tools/tessera-packages.sh"), "status"], env=self.env, capture_output=True, text=True, timeout=30)
        import json
        return json.loads(p.stdout)

    def test_an_update_brings_the_video_driver_too(self):
        # (an install from before 29 Dec: Haswell had only the newer driver)
        gpu = lambda i: f"echo '00:02.0 VGA compatible controller [0300]: Intel [8086:{i}]'\n"
        self.assertIn("libva-intel-driver", self.status(installed="intel-media-driver", lspci=gpu("0a16")))
        self.assertIn("intel-media-driver", self.status(lspci=gpu("46a8")))
        # the older one chosen on a chip both know: left at that
        self.assertNotIn("intel-media-driver", self.status(installed="libva-intel-driver", lspci=gpu("3ea0")))
        self.assertFalse([p for p in self.status() if "libva" in p or p == "intel-media-driver"])

    def test_a_video_driver_no_repository_has_never_stops_an_update(self):
        got = self.answer(lspci="echo '00:02.0 VGA compatible controller [0300]: Intel [8086:0a16]'\n", absent="libva-intel-driver")
        self.assertNotIn("libva-intel-driver", got["missing"] + got["unavailable"])
        # and one they have is among what the updater installs (tessera_deps.assess)
        import sys
        sys.path.insert(0, str(ROOT / "tools"))
        import tessera_deps
        got = self.answer(lspci="echo '00:02.0 VGA compatible controller [0300]: Intel [8086:0a16]'\n")
        text = (ROOT / "tools/packages.sh").read_text()
        ok = lambda *a, **k: subprocess.CompletedProcess(a, 0, "", "")
        plan = tessera_deps.assess(got, text, "", text, run=ok, own_qs=False)
        self.assertIn("libva-intel-driver", plan["install"])
        self.assertFalse([b for b in plan["blocked"] if b["name"] == "libva-intel-driver"])

    def test_no_power_profiles_daemon_next_to_tlp(self):
        self.assertIn("power-profiles-daemon", self.status())
        missing = self.status(installed="tlp")
        self.assertNotIn("power-profiles-daemon", missing)
        self.assertIn("upower", missing)  # (the rest still comes)
        self.assertNotIn("power-profiles-daemon", self.status(installed="auto-cpufreq"))

    def test_two_screens_both_get_their_scale(self):
        # (install.sh's write_scale: the second screen's line goes beside the
        # first's; a file Settings → Displays saved is left alone: audit #692)
        import re
        text = (ROOT / "install.sh").read_text()
        fn = re.search(r"^write_scale\(\) \{.*?^\}\n", text, re.M | re.S).group(0)
        cfg = self.d / "cfg"
        script = f'CONFIG={cfg}; DRY=0; note() {{ echo "$*"; }}\n{fn}write_scale eDP-1 1.5\nwrite_scale DP-2 2\nwrite_scale eDP-1 1.25\n'
        subprocess.run(["bash", "-c", script], check=True, capture_output=True, text=True, timeout=30)
        lines = (cfg / "tessera/monitors.lua").read_text().splitlines()
        self.assertTrue(lines[0].startswith("-- Written by the Tessera installer"))
        self.assertEqual(lines[1:], ['hl.monitor({ output = "DP-2", mode = "preferred", position = "auto", scale = 2 })',
                                     'hl.monitor({ output = "eDP-1", mode = "preferred", position = "auto", scale = 1.25 })'])
        hw = self.load_hardware()
        self.assertFalse(hw.monitors_set(str(cfg / "tessera/monitors.lua")))
        (cfg / "tessera/monitors.lua").write_text("-- Settings → Displays\nhl.monitor({ output = \"eDP-1\", scale = 1 })\n")
        self.assertTrue(hw.monitors_set(str(cfg / "tessera/monitors.lua")))
        p = subprocess.run(["bash", "-c", script], capture_output=True, text=True, timeout=30)
        self.assertIn("left to it", p.stdout)
        self.assertIn("Settings → Displays", (cfg / "tessera/monitors.lua").read_text().splitlines()[0])

    def test_online_needs_any_one_site_not_archlinux_org(self):
        import re
        text = (ROOT / "install.sh").read_text()
        fn = re.search(r"^online\(\) \{.*?^\}\n", text, re.M | re.S).group(0)
        for up, want in (("github.com", 0), ("archlinux.org", 0), ("nothing", 1)):
            self.fake("curl", f'for a; do u=$a; done\ncase "$u" in *{up}*) exit 0 ;; esac\nexit 7\n')
            p = subprocess.run(["bash", "-c", fn + "online"], env=self.env, capture_output=True, text=True, timeout=30)
            self.assertEqual(p.returncode, want, up)

    def load_hardware(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("tessera_hw_scale", ROOT / "tools/installer/hardware.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod

    def test_after_a_keyring_refresh_an_install_is_a_full_upgrade(self):
        # (pac: a bad signature, the keyring updated with -Sy, then the
        # install again as -Syu, not -S against fresh lists: audit #718)
        log = self.d / "pacman.log"
        self.fake("sudo", '"$@"\n')
        self.fake("pacman", f'''
            echo "$*" >> {log}
            case "$*" in
                "-S --needed --noconfirm foo") echo "error: foo: signature from X is invalid"; exit 1 ;;
                -Si*) exit 1 ;;
            esac
            exit 0
        ''')
        p = subprocess.run(["bash", "-c", f'source {ROOT / "tools/pac.sh"}; pac -S --needed --noconfirm foo'], env=self.env,
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertEqual(log.read_text().splitlines()[-2:], ["-Sy --needed --noconfirm archlinux-keyring", "-Syu --needed --noconfirm foo"])

    def test_pacman_is_read_in_english_and_a_dead_repository_is_named(self):
        # (its messages were matched in English only: with German or French
        # ones no mirror was tried again)
        log = self.d / "pacman.log"
        self.fake("sudo", '"$@"\n')
        self.fake("reflector", "exit 0\n")
        self.fake("cachyos-rate-mirrors", "exit 0\n")
        self.fake("pacman", f'''
            echo "$LC_ALL $*" >> {log}
            [ "$LC_ALL" = C.UTF-8 ] || {{ echo "Fehler: Konnte Datei nicht holen"; exit 1; }}
            echo "error: failed retrieving file 'arcolinux_repo.db' from example.invalid : The requested URL returned error: 404"
            exit 1
        ''')
        env = dict(self.env, LC_ALL="de_DE.UTF-8", LANGUAGE="de")
        p = subprocess.run(["bash", "-c", f'source {ROOT / "tools/pac.sh"}; pac -Syu foo; echo "after $LC_ALL"'], env=env,
                           capture_output=True, text=True, timeout=30)
        self.assertGreater(len(log.read_text().splitlines()), 1, "tried again")
        self.assertIn("repositories don't answer: arcolinux_repo.", p.stdout)
        self.assertIn("after de_DE.UTF-8", p.stdout)

    def test_a_backslash_or_tab_in_a_comment_keeps_the_answer_json(self):
        import json
        ver = self.d / "ver"
        (ver / "tools").mkdir(parents=True)
        (ver / "tools/packages.sh").write_text('PACKAGES=(\n    # Paths like C:\\dir\\n,\ta "tab" and \\\\ too\n    foo-pkg\n)\nDROPPED=()\n')
        self.fake("pacman", '''
            case "$1" in
                -T) shift; [ "$1" = -- ] && shift; for p; do echo "$p"; done ;;
                -Si|-Sg) exit 0 ;;
                -Qq) exit 1 ;;
            esac
        ''')
        self.fake("systemctl", "exit 3\n")
        p = subprocess.run([str(ROOT / "tools/tessera-packages.sh"), "status", str(ver)], env=self.env, capture_output=True, text=True, timeout=30)
        out = json.loads(p.stdout)
        self.assertEqual(out["missing"], ["foo-pkg"])
        self.assertEqual(out["reasons"]["foo-pkg"], 'Paths like C:\\dir\\n, a "tab" and \\\\ too')


if __name__ == "__main__":
    unittest.main()
