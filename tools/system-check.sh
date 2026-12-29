# shellcheck shell=bash
# Whether Tessera can be installed on this system at all, asked before a
# question, a password or a change (sourced by install.sh and
# tools/setup-tty.sh; setup.sh runs before any of this is downloaded and has
# its own short copy of system_init and the same answers:
# tests/test_system_check.py keeps the two in step).
#
#   system_check [--read-only]   0: go on. 1: it said why not, and nothing
#                                was changed. --read-only (a plan, a dry
#                                run): sudo isn't needed
#
# TESSERA_SYSTEM_ROOT (tests) is where /proc, /run, /usr and /etc are looked
# for; TESSERA_MACHINE the processor (uname -m).

# What starts this system: nothing printed for systemd, else its name. A
# chroot or container has no systemd running, but has it installed: fine
# (install.sh only turns services on there). Running systemd is
# /run/systemd/system (sd_booted(3)); the others are process 1 by name, and
# OpenRC under sysvinit's "init" by its /run/openrc.
system_init() {
    local s="${TESSERA_SYSTEM_ROOT:-}" one
    one=$(cat "$s/proc/1/comm" 2>/dev/null || true)
    case "$one" in
        openrc-init) echo OpenRC; return 0 ;;
        runit) echo runit; return 0 ;;
        s6-svscan) echo s6; return 0 ;;
        dinit) echo dinit; return 0 ;;
    esac
    [[ -d "$s/run/systemd/system" ]] && return 0
    [[ -d "$s/run/openrc" ]] && { echo OpenRC; return 0; }
    [[ -x "$s/usr/lib/systemd/systemd" ]] || echo "something else"
    return 0
}

# A path's mount options (the longest mount point holding it; the last one
# mounted there counts)
mount_options() { # path
    local s="${TESSERA_SYSTEM_ROOT:-}" _dev at _type opts _rest best=-1 found=""
    while read -r _dev at _type opts _rest; do
        at=${at//'\040'/ }
        if [[ "$at" == / || "$1" == "$at" || "$1" == "$at"/* ]] && ((${#at} >= best)); then
            best=${#at} found=$opts
        fi
    done <"$s/proc/self/mounts" 2>/dev/null
    printf '%s' "$found"
}

system_check() {
    local s="${TESSERA_SYSTEM_ROOT:-}" name init p machine
    name=$(sed -n 's/^PRETTY_NAME=//p' "$s/etc/os-release" 2>/dev/null | head -1 | tr -d "\"'")
    name=${name:-this system}
    if ! command -v pacman >/dev/null; then
        echo "Tessera installs with pacman, on Arch Linux and systems based on it (CachyOS, EndeavourOS, Manjaro, Garuda). $name has no pacman, so it can't be installed here. Nothing was changed."
        return 1
    fi
    if [[ $EUID == 0 ]]; then
        echo "Run this as your normal user, not root; it asks for your password when it needs it."
        return 1
    fi
    init=$(system_init)
    if [[ -n "$init" ]]; then
        echo "Tessera needs systemd, and $name starts with $init. The login screen, sound, network and updates are all set up as systemd services, so Tessera can't work here. Nothing was changed."
        return 1
    fi
    machine=${TESSERA_MACHINE:-$(uname -m)}
    case "$machine" in
        x86_64 | aarch64) ;;
        *)
            echo "Tessera needs a 64-bit PC (x86_64) or a 64-bit ARM computer (aarch64); this one is $machine. Nothing was changed."
            return 1 ;;
    esac
    # (SteamOS, an image-based system: pacman is there, but can't write)
    for p in /usr /var/lib/pacman; do
        if [[ ",$(mount_options "$p")," == *,ro,* ]]; then
            echo "$name keeps $p read-only, so packages can't be installed. Nothing was changed."
            grep -qiE '^ID=("?)steamos' "$s/etc/os-release" 2>/dev/null &&
                echo "(SteamOS also replaces its system at every update, which would remove Tessera's packages.)"
            return 1
        fi
    done
    p="${XDG_DATA_HOME:-$HOME/.local/share}"
    if [[ ",$(mount_options "$p")," == *,noexec,* ]]; then
        echo "Programs can't run from $p: it's on a disk mounted with noexec, and Tessera's own programs live there. Take noexec out of that disk's line in /etc/fstab, restart, and run this again. Nothing was changed."
        return 1
    fi
    [[ "${1:-}" == --read-only ]] && return 0
    if ! command -v sudo >/dev/null; then
        echo "sudo is needed (doas and run0 can't stand in for it). As root: pacman -S sudo, then usermod -aG wheel $(id -un), and take the # off the %wheel line with EDITOR=nano visudo. Nothing was changed."
        return 1
    fi
    if [[ "$(basename "$(readlink -f "$(command -v sudo)")")" == doas ]]; then
        echo "The sudo here is really doas, which can't do what Tessera asks of it. Install the sudo package in its place, then run this again. Nothing was changed."
        return 1
    fi
    return 0
}
