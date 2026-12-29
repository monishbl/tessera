"""What a system is told before anything changes (tools/system-check.sh,
setup.sh's short copy of it), and install.sh's checks that come before the
system update: over fake roots and fake commands."""
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INSTALL = (ROOT / "install.sh").read_text()


def function(text, name):
    m = re.search(rf"^{name}\(\) \{{.*?(?:\}}$|^\}}$)", text, re.S | re.M) if f"\n{name}() {{ " in text else \
        re.search(rf"^{name}\(\) \{{.*?^\}}$", text, re.S | re.M)
    return m.group(0)


class Machine(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.root, self.bin, self.home = self.d / "root", self.d / "bin", self.d / "home"
        self.bin.mkdir()
        self.home.mkdir()
        # (only these: this computer's own pacman and sudo aren't found)
        for tool in ("bash", "sed", "cat", "head", "tr", "grep", "id", "uname", "readlink", "basename", "dirname", "awk", "sort", "df", "date", "mktemp", "rm", "ln"):
            found = subprocess.run(["bash", "-c", f"type -P {tool}"], capture_output=True, text=True).stdout.strip()
            (self.bin / tool).symlink_to(found)
        self.env = {"PATH": str(self.bin), "HOME": str(self.home), "TESSERA_SYSTEM_ROOT": str(self.root),
                    "TESSERA_MACHINE": "x86_64", "LANG": "C.UTF-8"}
        self.fake("pacman", "exit 1\n")
        self.fake("sudo", "echo SUDO-RAN; exit 1\n")
        self.system("Arch Linux")

    def tearDown(self):
        self.tmp.cleanup()

    def fake(self, name, body):
        p = self.bin / name
        p.unlink(missing_ok=True)
        p.write_text("#!/bin/bash\n" + body)
        p.chmod(0o755)

    def put(self, rel, text=""):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        return p

    def system(self, name, one="systemd", systemd=True, ident="arch", mounts="/dev/a / btrfs rw,relatime 0 0\n"):
        subprocess.run(["rm", "-rf", str(self.root)], check=True)
        self.put("etc/os-release", f'ID={ident}\nPRETTY_NAME="{name}"\n')
        self.put("proc/1/comm", one + "\n")
        self.put("proc/self/mounts", mounts)
        if systemd:
            self.put("usr/lib/systemd/systemd").chmod(0o755)
        if one == "systemd":
            (self.root / "run/systemd/system").mkdir(parents=True)

    def check(self, *args):
        p = subprocess.run(["bash", "-c", f'set -Euo pipefail; source {ROOT}/tools/system-check.sh; system_check "$@"', "_", *args],
                           env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.stderr, "")
        self.assertNotIn("SUDO-RAN", p.stdout)
        return p.returncode, p.stdout


@unittest.skipIf(os.geteuid() == 0, "as a normal user")
class SystemCheck(Machine):
    def test_arch_and_the_systems_based_on_it_go_on(self):
        for name, ident in (("Arch Linux", "arch"), ("CachyOS", "cachyos"), ("EndeavourOS", "endeavouros"),
                            ("Manjaro Linux", "manjaro"), ("Garuda Linux", "garuda"), ("ArcoLinux", "arcolinux")):
            self.system(name, ident=ident)
            self.assertEqual(self.check(), (0, ""), name)

    def test_a_system_without_systemd_is_told_what_it_starts_with(self):
        for one, want in (("openrc-init", "OpenRC"), ("runit", "runit"), ("s6-svscan", "s6"), ("dinit", "dinit"), ("init", "something else")):
            self.system("Artix Linux", one, systemd=False, ident="artix")
            code, said = self.check("--read-only")
            self.assertEqual(code, 1)
            self.assertIn(f"Artix Linux starts with {want}.", said)
            self.assertIn("Nothing was changed", said)
        # (OpenRC under sysvinit, whose process 1 is only "init")
        (self.root / "run/openrc").mkdir(parents=True)
        self.assertIn("starts with OpenRC", self.check()[1])

    def test_a_chroot_or_container_with_systemd_installed_goes_on(self):
        self.system("Arch Linux", "bash")
        self.assertEqual(self.check()[0], 0)

    def test_no_pacman(self):
        (self.bin / "pacman").unlink()
        self.system("Fedora Linux 44", ident="fedora")
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn("Fedora Linux 44 has no pacman", said)

    def test_no_sudo_or_doas_in_its_place(self):
        (self.bin / "sudo").unlink()
        self.assertEqual(self.check("--read-only")[0], 0)  # (a plan needs none)
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn("pacman -S sudo", said)
        self.fake("doas", "echo SUDO-RAN\n")
        (self.bin / "sudo").symlink_to(self.bin / "doas")
        self.assertIn("really doas", self.check()[1])

    def test_a_system_that_cant_be_written_to(self):
        self.system("SteamOS", ident="steamos", mounts="/dev/a / btrfs ro,relatime 0 0\n/dev/b /var ext4 rw 0 0\n")
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn("SteamOS keeps /usr read-only", said)
        self.assertIn("at every update", said)
        # (the last one mounted there counts; /usrlocal isn't /usr)
        self.system("Arch Linux", mounts="/dev/a / ext4 ro 0 0\n/dev/a / ext4 rw 0 0\n/dev/b /usrlocal ext4 ro 0 0\n")
        self.assertEqual(self.check()[0], 0)

    def test_a_home_no_program_can_run_from(self):
        self.system("Arch Linux", mounts=f"/dev/a / ext4 rw 0 0\n/dev/b {self.d} ext4 rw,noexec 0 0\n")
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn("noexec", said)

    def test_the_processor(self):
        self.env["TESSERA_MACHINE"] = "aarch64"
        self.assertEqual(self.check()[0], 0)
        self.env["TESSERA_MACHINE"] = "armv7l"
        self.assertIn("this one is armv7l", self.check()[1])

    def test_the_installer_and_setup_ask_it_before_anything_else(self):
        self.system("Artix Linux", "runit", systemd=False)
        for script in ("install.sh", "tools/setup-tty.sh", "setup.sh"):
            for args in ([], ["--yes"]) if script == "install.sh" else ([],):
                p = subprocess.run(["bash", str(ROOT / script), *args], env=self.env, stdin=subprocess.DEVNULL,
                                   capture_output=True, text=True, timeout=20)
                self.assertNotEqual(p.returncode, 0, script)
                self.assertIn("starts with runit", p.stdout + p.stderr, script)
                self.assertNotIn("SUDO-RAN", p.stdout + p.stderr)
        self.assertEqual(list(self.home.iterdir()), [])
        self.assertEqual(function((ROOT / "setup.sh").read_text(), "system_init"),
                         function((ROOT / "tools/system-check.sh").read_text(), "system_init"))


class BeforeTheUpdate(Machine):
    """install.sh, before pacman -Syu"""
    def fn(self, names, code):
        src = "\n".join(function(INSTALL, n) for n in names)
        p = subprocess.run(["bash", "-c", 'set -Euo pipefail; say() { echo "$*"; }; warn() { echo "! $*"; }; note() { echo "- $*"; }\n' + src + "\n" + code],
                           env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.stderr, "")
        return p.returncode, p.stdout

    # wireplumber and plocate aren't there; the media session and mlocate are
    PACMAN = r'''
        case "$1" in
            -T) case " pipewire-media-session pipewire-session-manager mlocate old-thing gtk3 " in *" $2 "*) exit 0 ;; esac; exit 127 ;;
            -Qq) case "$2" in pipewire-session-manager|pipewire-media-session) echo pipewire-media-session ;; mlocate|old-thing) echo "$2" ;; *) exit 1 ;; esac ;;
            -Si) printf 'Name            : wireplumber\nConflicts With  : pipewire-session-manager\nReplaces        : None\n\n'
                 printf 'Name            : plocate\nConflicts With  : mlocate  locate\nReplaces        : None\n\n'
                 printf 'Name            : new-thing\nConflicts With  : old-thing\nReplaces        : old-thing\n\n'
                 printf 'Name            : plain\nConflicts With  : None\nReplaces        : None\n' ;;
        esac
    '''

    def test_packages_that_cant_be_there_together_are_named(self):
        self.fake("pacman", self.PACMAN)
        code = 'FRESH_DB=""; PACKAGES=(wireplumber plocate new-thing plain); package_clashes'
        rc, said = self.fn(["package_clashes"], code)
        self.assertEqual((rc, said.splitlines()), (0, ["mlocate (yours) and plocate", "pipewire-media-session (yours) and wireplumber"]))
        self.assertEqual(self.fn(["package_clashes"], 'FRESH_DB=""; PACKAGES=(gtk3); package_clashes'), (1, ""))

    def test_a_hyprland_too_old_says_what_to_do(self):
        code = "NEED_HYPRLAND=0.56.0; hypr_too_old 0.53.1"
        self.fake("pacman", "echo hyprland-git\n")
        self.assertIn("yay -S hyprland-git", self.fn(["hypr_package", "hypr_too_old"], code)[1])
        self.fake("pacman", "echo hyprland\n")
        self.system("Manjaro Linux", ident="manjaro")
        self.assertIn("--set-branch unstable", self.fn(["hypr_package", "hypr_too_old"], code)[1])

    def test_the_versions_are_read_whatever_the_language(self):
        self.fake("pacman", '[ "${LC_ALL:-}" = C ] && echo "Version         : 1:0.56.1-2" || echo "Versión         : 1:0.56.1-2"\n')
        self.env["LC_ALL"] = "C.UTF-8"  # (standing in for es_ES, which may not be made here)
        self.assertEqual(self.fn(["repo_version"], 'FRESH_DB=""; repo_version hyprland')[1], "0.56.1\n")

    def test_both_disks_are_looked_at(self):
        self.fake("df", 'echo head; case "$2" in */home) echo "/dev/b 1 1 90000 1% /home" ;; *) echo "/dev/a 1 1 900 1% /" ;; esac\n')
        said = self.fn(["disk_space"], "disk_space")[1]
        self.assertEqual(said.count("!"), 1)
        self.assertIn("Only 900 MB free where the system's packages is", said)

    def test_ly_is_a_login_manager(self):
        wants = self.root / "etc/systemd/system/multi-user.target.wants"
        wants.mkdir(parents=True)
        self.assertEqual(self.fn(["other_login_manager"], "other_login_manager")[1], "")
        (wants / "ly@tty2.service").symlink_to("/usr/lib/systemd/system/ly@.service")
        self.assertEqual(self.fn(["other_login_manager"], "other_login_manager")[1], "ly@tty2")
        (self.root / "etc/systemd/system/display-manager.service").symlink_to("/usr/lib/systemd/system/greetd.service")
        self.assertEqual(self.fn(["other_login_manager"], "other_login_manager")[1], "")

    def test_links_into_a_dotfiles_folder(self):
        dots = self.d / "dots"
        dots.mkdir()
        (dots / "zprofile").write_text("mine\n")
        (self.home / ".zprofile").symlink_to(dots / "zprofile")
        (self.home / ".profile").write_text("")
        code = 'linked_to "$HOME/.zprofile"; echo; linked_to "$HOME/.profile"; linked_to "$HOME/none"; linked_to /usr/none'
        (self.bin / "realpath").symlink_to(subprocess.run(["bash", "-c", "type -P realpath"], capture_output=True, text=True).stdout.strip())
        self.assertEqual(self.fn(["linked_to"], code)[1].strip(), str(dots / "zprofile"))
        rc, said = self.fn(["unlink_mine"], 'run() { "$@"; }; unlink_mine "$HOME/.zprofile"; unlink_mine "$HOME/.profile"')
        self.assertFalse((self.home / ".zprofile").exists())
        self.assertTrue((self.home / ".profile").exists())
        self.assertEqual((dots / "zprofile").read_text(), "mine\n")
        self.assertIn("left as it is", said)


class YourHyprlandFiles(Machine):
    """install.sh's install_files, really run in a made-up home"""
    def setUp(self):
        super().setUp()
        self.env["PATH"] = f"{self.bin}:/usr/bin:/bin"
        self.fake("localectl", "echo '      X11 Layout: us'\n")
        self.fake("xdg-user-dirs-update", "exit 0\n")
        self.repo = self.d / "repo"
        (self.repo / "shell").mkdir(parents=True)
        (self.repo / "tools").mkdir()
        for name in ("keyboard-lua.sh", "old-hypr-config.py", "tessera", "tessera-run"):
            (self.repo / "tools" / name).symlink_to(ROOT / "tools" / name)
        (self.repo / "hypr/tessera").mkdir(parents=True)
        (self.repo / "hypr/hyprland.lua").write_text("-- Tessera's (TESSERA_HYPR_DIR)\n")
        (self.repo / "hypr/tessera/look.lua").write_text("-- look\n")
        self.hypr = self.home / ".config/hypr"
        self.pre = self.home / ".config/hypr.pre-tessera"

    def install(self):
        names = ("run", "add_to_path", "linked_to", "note_link", "unlink_mine", "install_files")
        src = "\n".join(function(INSTALL, n) for n in names)
        code = f'''set -Euo pipefail
            say() {{ echo "$*"; }}; warn() {{ echo "! $*"; }}; note() {{ echo "- $*"; }}
            gpu_vendors() {{ :; }}; gpu_lua() {{ return 1; }}; old_names_quickshell() {{ :; }}
            DRY=0 DEV=0 BUNDLE=0 VIRT=none DIM="" R="" OLD_LINE_MARK=old-name OLD_CONFIG="" ROOT={self.repo}
            CONFIG=$HOME/.config DATA=$HOME/.local/share BIN=$HOME/.local/bin
            '''
        p = subprocess.run(["bash", "-c", code + src + "\ninstall_files"], env=self.env, capture_output=True, text=True, timeout=30)
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        return p.stdout

    def test_files_linked_into_dotfiles_are_never_written_through(self):
        dots = self.d / "dots"
        dots.mkdir()
        (dots / "hyprland.lua").write_text('hl.config({ input = { kb_layout = "de" } })\n')
        self.hypr.mkdir(parents=True)
        (self.hypr / "hyprland.lua").symlink_to(dots / "hyprland.lua")
        self.install()
        mine = (dots / "hyprland.lua").read_text()
        self.assertIn('kb_layout = "de"', mine)
        self.assertFalse((self.hypr / "hyprland.lua").is_symlink())
        # (the layout you typed with, and still there after the next install)
        self.assertIn('kb_layout = "de"', (self.hypr / "tessera/keyboard.lua").read_text())
        self.assertIn('kb_layout = "de"', (self.hypr / "tessera/from-your-old-config.lua").read_text())
        # linked again since (stow --restow), one of Tessera's own files too
        (self.hypr / "hyprland.lua").unlink()
        (self.hypr / "hyprland.lua").symlink_to(dots / "hyprland.lua")
        (dots / "look.lua").write_text("-- my look\n")
        (self.hypr / "tessera/look.lua").unlink()
        (self.hypr / "tessera/look.lua").symlink_to(dots / "look.lua")
        said = self.install()
        self.assertEqual(((dots / "hyprland.lua").read_text(), (dots / "look.lua").read_text()), (mine, "-- my look\n"))
        self.assertEqual((self.hypr / "tessera/look.lua").read_text(), "-- look\n")
        self.assertIn("that file is left as it is", said)
        self.assertIn('kb_layout = "de"', (self.hypr / "tessera/keyboard.lua").read_text())

    def test_a_layout_typed_with_since_isnt_changed(self):
        # (an install from before 29 Dec: its backup has another layout)
        self.pre.mkdir(parents=True)
        (self.pre / "hyprland.conf").write_text("input {\n kb_layout = de\n}\n")
        (self.hypr / "tessera").mkdir(parents=True)
        self.install()
        self.assertIn('kb_layout = "us"', (self.hypr / "tessera/keyboard.lua").read_text())

    def test_another_set_of_dotfiles_over_tessera_is_backed_up_too(self):
        self.pre.mkdir(parents=True)
        (self.pre / "hyprland.conf").write_text("# first\n")
        self.hypr.mkdir()
        (self.hypr / "hyprland.lua").write_text("-- second\n")
        self.install()
        self.assertEqual((self.pre / "hyprland.lua").read_text(), "-- second\n")
        older = [p for p in self.pre.parent.iterdir() if p.name.startswith("hypr.pre-tessera-")]
        self.assertEqual([(p / "hyprland.conf").read_text() for p in older], ["# first\n"])


if __name__ == "__main__":
    unittest.main()
