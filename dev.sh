#!/usr/bin/env bash
# Tessera dev entry point (run on the host). Everything runs inside the `tessera`
# distrobox against a nested Hyprland; the host session is never touched.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# This folder, always: inside a Tessera session the environment says where
# *that* Tessera is (TESSERA_ROOT), and the sandbox would run that copy instead
export TESSERA_ROOT="$ROOT"
# (Tessera's old name: its environment names still count, and a container
# made under it is used until it's renamed: old-names.sh, until 2027-02-01)
source "$ROOT/shell/assets/scripts/old-names.sh"
old_names_env
BOX=$(old_names_dev_box)
source "$ROOT/sandbox/lib.sh"
RT="$TESSERA_RT"
PKGS=(hyprland hypridle hyprpicker hyprsunset xdg-desktop-portal-hyprland
      quickshell qt6-declarative qt6-svg qt6-imageformats qt6-multimedia qt6-wayland qt6-shadertools
      pipewire wireplumber pipewire-pulse networkmanager bluez-utils upower libsecret brightnessctl playerctl
      libnotify mesa-utils mesa vulkan-intel intel-media-driver dbus
      grim slurp wl-clipboard cliphist wf-recorder tesseract tesseract-data-eng wtype translate-shell curl jq
      inter-font ttf-jetbrains-mono noto-fonts noto-fonts-emoji papirus-icon-theme
      foot thunar mousepad gnome-calculator imagemagick ffmpeg
      libqalculate ripgrep plocate swappy psmisc poppler ffmpegthumbnailer python-gobject matugen)

# TESSERA_NO_BOX=1: no distrobox, the same isolated sandbox (its own virtual
# KWin display, runtime dir, D-Bus, sound and home: sandbox/inner.sh) run
# straight on this computer, which has the packages itself (a build and test
# machine without distrobox, e.g. over ssh)
if [[ "${TESSERA_NO_BOX:-0}" == 1 ]]; then
    BOXCMD=()
else
    BOXCMD=(distrobox enter "$BOX" --)
fi
# (the arena's own home: distrobox gives every session the first one's)
box() {
    if (($#)); then
        "${BOXCMD[@]}" env HOME="$TESSERA_HOME" TESSERA_ARENA="$TESSERA_ARENA" \
            XDG_CONFIG_HOME="$TESSERA_HOME/.config" XDG_CACHE_HOME="$TESSERA_HOME/.cache" \
            XDG_DATA_HOME="$TESSERA_HOME/.local/share" XDG_STATE_HOME="$TESSERA_HOME/.local/state" "$@"
    elif ((${#BOXCMD[@]})); then
        distrobox enter "$BOX"
    else
        env HOME="$TESSERA_HOME" bash
    fi
}
# Runs a command inside the box, pointed at the nested compositor (another
# Hyprland's, TESSERA_HYPRLAND: its own hyprctl first in PATH)
nested() {
    local wl; wl="$(cd "$RT" && ls -d wayland-[0-9] 2>/dev/null | head -1)"
    # (the shims first, as inner.sh has them: a shell restarted from here ran
    # without them and could reach this computer's radios; 24 Dec)
    local path=(PATH="$ROOT/sandbox/shims:$PATH")
    [[ -n "${TESSERA_HYPRLAND:-}" ]] && path=(PATH="$ROOT/sandbox/shims:$(dirname "$TESSERA_HYPRLAND"):/usr/local/sbin:/usr/local/bin:/usr/bin")
    # (its own Xwayland, or none: with this computer's DISPLAY, an X11 app run
    # in the sandbox opened on the person's screen and took their mouse; 25 Dec)
    local x="" sp; sp="$(sandbox_pid)" && x="$(pgrep -P "$(pgrep -d, -P "$sp" -x Hyprland)" -x Xwayland -a 2>/dev/null | grep -oE ' :[0-9]+' | head -1 | tr -d ' ' || true)"
    box env -u DISPLAY -u TESSERA_USER_DIR -u QT_QPA_PLATFORMTHEME -u ANTHROPIC_API_KEY -u ANTHROPIC_AUTH_TOKEN -u GEMINI_API_KEY -u OPENAI_API_KEY -u OPENROUTER_API_KEY \
        "${path[@]}" ${x:+DISPLAY="$x"} XDG_RUNTIME_DIR="$RT" WAYLAND_DISPLAY="$wl" SHELL=/bin/bash LANG=C.UTF-8 LC_ALL=C.UTF-8 \
        DBUS_SYSTEM_BUS_ADDRESS=unix:path=/run/host/run/dbus/system_bus_socket \
        DBUS_SESSION_BUS_ADDRESS="$(cat "$RT/session-bus" 2>/dev/null)" \
        HYPRLAND_INSTANCE_SIGNATURE="$(ls "$RT/hypr" 2>/dev/null | head -1)" "$@"
}
# The sandbox compositor's pid, only if the pid file (in a shared /tmp) really
# names our own nested Hyprland: a real directory we own, a number, our user,
# and a start-hyprland running one of this repo's sandbox configs.
sandbox_pid() {
    local p
    [[ -d "$RT" && ! -L "$RT" && -O "$RT" && -f "$RT/hyprland.pid" ]] || return 1
    p="$(head -c 16 "$RT/hyprland.pid")"
    [[ "$p" =~ ^[0-9]+$ && -O "/proc/$p" ]] || return 1
    [[ "$(cat "/proc/$p/comm" 2>/dev/null)" == start-hyprland ]] || return 1
    [[ "$(tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null)" == *"--config $ROOT/sandbox/hypr/"* ]] || return 1
    echo "$p"
}
running() { sandbox_pid >/dev/null; }
# A new arena's home: the first sandbox's, without the big app folders, so its
# shell looks the same (settings, desktop files, icons, wallpapers)
seed_arena() {
    [[ "$TESSERA_ARENA" == 1 ]] && return 0
    echo "Seeding arena $TESSERA_ARENA's home from .sandbox/home"
    mkdir -p "$TESSERA_HOME"
    rsync -a --exclude=/.cache --exclude=/.copilot --exclude=/.vscode-oss --exclude=/.vscode-oss-shared \
        --exclude=/live-test.mp4 --exclude=/.local/share/containers --exclude=/.local/share/Trash \
        --exclude=/.local/share/baloo --exclude=/.config/discord --exclude=/.config/zen --exclude=/.config/Codex \
        --exclude=/.config/mozilla --exclude=/.config/sh.cider.genten --exclude='/.config/Code - OSS' \
        --exclude=/.config/Electron --exclude=/.config/autostart \
        "$ROOT/.sandbox/home/" "$TESSERA_HOME/"
}

case "${1:-help}" in
    create)
        mkdir -p "$ROOT/.sandbox/home"
        distrobox create --yes --name "$BOX" --image docker.io/library/archlinux:latest \
            --home "$ROOT/.sandbox/home" --additional-flags "--device /dev/dri"
        box sudo pacman -Syu --noconfirm --needed "${PKGS[@]}"
        ;;
    up)
        running && { echo "Sandbox already running."; exit 0; }
        stop_sandbox_apps # left behind by a sandbox that crashed
        [[ "${TESSERA_VISIBLE:-0}" == 1 ]] && : "${WAYLAND_DISPLAY:?host WAYLAND_DISPLAY not set}"
        [[ -d "$TESSERA_HOME" ]] || seed_arena
        # (without the files this shell has open: a smoke check's lock would
        # stay held for as long as the sandbox runs)
        (
            for fd in /proc/$BASHPID/fd/*; do
                fd=${fd##*/}
                ((fd > 2)) && eval "exec $fd>&-"
            done
            exec setsid -f "${BOXCMD[@]}" env HOME="$TESSERA_HOME" TESSERA_ARENA="$TESSERA_ARENA" TESSERA_HOST_WAYLAND="${WAYLAND_DISPLAY:-}" TESSERA_HYPRLAND="${TESSERA_HYPRLAND:-}" \
                TESSERA_VISIBLE="${TESSERA_VISIBLE:-0}" TESSERA_HOST_AUDIO="${TESSERA_HOST_AUDIO:-0}" \
                TESSERA_FAKE_ACCOUNTS="${TESSERA_FAKE_ACCOUNTS:-}" \
                "$ROOT/sandbox/inner.sh" >/dev/null 2>&1
        )
        for _ in $(seq 50); do running && [[ -d "$RT/hypr" ]] && break; sleep 0.2; done
        running || { echo "Sandbox failed to start, see $RT/hyprland.log"; exit 1; }
        # Visible (TESSERA_VISIBLE=1): park the sandbox window alone on host
        # workspace 1 (only touches that window). Hidden, the default, there's
        # no window on your desktop to park.
        hpid="$(pgrep -P "$(sandbox_pid)" -x Hyprland | head -1 || true)"
        found=0
        if [[ "${TESSERA_VISIBLE:-0}" == 1 && $hpid =~ ^[0-9]+$ ]]; then
            for _ in $(seq 25); do
                hyprctl -j clients | jq -e ".[] | select(.pid == $hpid)" >/dev/null && { found=1; break; }
                sleep 0.2
            done
        fi
        # Only when that exact window exists; never a bare "pid:" to the real compositor
        # (other arenas out of sight, on a special workspace of their own)
        ws="${TESSERA_HOST_WORKSPACE:-1}"
        [[ "$TESSERA_ARENA" != 1 ]] && ws='"special:tessera-arenas"'
        [[ $found == 1 ]] && { hyprctl dispatch "hl.dsp.window.move({ workspace = $ws, follow = false, window = \"pid:$hpid\" })" >/dev/null || true; }
        # (once the nested Hyprland answers: hidden, nothing above waited for it)
        for _ in $(seq 50); do nested hyprctl monitors >/dev/null 2>&1 && break; sleep 0.2; done
        nested hyprctl output create headless TESSERA-TEST >/dev/null
        # Layer surfaces in the nested output keep their first size after the host
        # resizes the window, so restart the shell once it has settled.
        sleep 1.5 && nested "$ROOT/sandbox/reload-shell.sh" >/dev/null
        echo "Sandbox up (pid $(sandbox_pid)). Mod key is ALT."
        ;;
    down)
        stop_sandbox_apps
        stop_sandbox_shells
        running && kill "$(sandbox_pid)" && echo "Sandbox stopped." \
            || echo "Sandbox not running."
        # (the sandbox session's gvfsd-fuse mount outlives it, dead: the next
        # start under the same runtime folder then failed to create its
        # display; 19 Nov)
        if mountpoint -q "$RT/gvfs" 2>/dev/null || [[ -e "$RT/gvfs" && ! -r "$RT/gvfs" ]]; then
            fusermount3 -uz "$RT/gvfs" 2>/dev/null || fusermount -uz "$RT/gvfs" 2>/dev/null || true
        fi
        ;;
    status)  running && echo "running (pid $(sandbox_pid))" || echo "stopped" ;;
    reload)  "$ROOT/tools/build-shaders.sh" && nested env TESSERA_LAB="${TESSERA_LAB:-0}" "$ROOT/sandbox/reload-shell.sh" ;;
    # Screenshots come from the headless TESSERA-TEST output, which renders even
    # while the sandbox window is on a hidden host workspace.
    shot)    nested timeout 15 grim -o TESSERA-TEST "${2:-$RT/shot.png}" && echo "${2:-$RT/shot.png}" ;;
    hyprctl) shift; nested hyprctl "$@" ;;
    run)     shift; nested "$@" ;;
    ipc)     shift; nested env QS=qs "$ROOT/shell/assets/scripts/shell-ipc.sh" call "$@" ;; # (either look's root)
    pointer) shift; nested "$ROOT/.sandbox/bin/vptr" "$@" ;;
    # real key presses (standard keycodes: the compositor's binds fire): vkbd.c
    keys)    shift; nested "$ROOT/.sandbox/bin/vkbd" "$@" ;;
    enter)   box ;;
    # CPU / memory / frames per scripted phase: ./dev.sh perf [secs] [phase...]
    perf)    shift; "$ROOT/sandbox/perf.sh" "$@" ;;
    logs)    tail -n "${2:-60}" "$RT/hyprland.log" "$RT/quickshell.log" 2>/dev/null ;;
    tty-stop)
        # Ends a ./dev.sh tty session from anywhere (another console, or your
        # normal desktop) when it's frozen. Matches only processes whose
        # executable is Hyprland/start-hyprland/dbus-run-session started with
        # sandbox/hypr/tty.lua, or that carry the session's TESSERA_TTY=1 marker.
        #   ./dev.sh tty-stop [--force] [--dry-run]
        sig=TERM dry=0
        for a in "${@:2}"; do
            case "$a" in --force) sig=KILL ;; --dry-run) dry=1 ;; esac
        done
        self_tree=" $$ $PPID "
        pids=""
        for d in /proc/[0-9]*; do
            p=${d#/proc/}
            [[ "$self_tree" == *" $p "* ]] && continue
            comm=$(cat "$d/comm" 2>/dev/null) || continue
            case "$comm" in
                Hyprland|start-hyprland|dbus-run-sessio*)
                    tr '\0' ' ' <"$d/cmdline" 2>/dev/null | grep -q "sandbox/hypr/tty.lua" && pids="$pids $p" ;;
                tessera-shell|qs|quickshell|bash|sh|wl-paste)
                    # The marker, or the session's own tty-shell.sh (a script's
                    # exports don't show in its own /proc environ)
                    { { tr '\0' '\n' <"$d/environ"; } 2>/dev/null | grep -qx -e "TESSERA_TTY=1" ||
                        tr '\0' ' ' <"$d/cmdline" 2>/dev/null | grep -q "sandbox/tty-shell.sh"; } && pids="$pids $p" ;;
            esac
        done
        if [[ -z "${pids// /}" ]]; then echo "No tty session is running."; exit 0; fi
        for p in $pids; do printf '  %s %s\n' "$p" "$(tr '\0' ' ' </proc/$p/cmdline 2>/dev/null | cut -c1-100)"; done
        [[ $dry == 1 ]] && exit 0
        echo "Stopping the tty session (SIG$sig)"
        kill -$sig $pids 2>/dev/null || true
        if [[ $sig == TERM ]]; then
            alive=""
            for _ in $(seq 50); do
                sleep 0.1
                alive="$(for p in $pids; do kill -0 "$p" 2>/dev/null && echo "$p"; done)"
                [[ -z "$alive" ]] && break
            done
            [[ -n "$alive" ]] && { echo "Still running, forcing:" $alive; kill -9 $alive 2>/dev/null || true; }
        fi
        echo "Done. Your normal desktop wasn't touched."
        ;;
    tty)
        # Real (non-nested) test session. Run from a text console (Ctrl+Alt+F3,
        # log in, cd here, ./dev.sh tty). Your graphical session keeps running
        # on its own VT; switch back with Ctrl+Alt+F<n>.
        if [[ -n "${WAYLAND_DISPLAY:-}" || -n "${DISPLAY:-}" ]]; then
            echo "Run this from a text console, not inside a graphical session:"
            echo "  Ctrl+Alt+F3, log in, then: cd $ROOT && ./dev.sh tty"
            exit 1
        fi
        running && kill "$(sandbox_pid)" 2>/dev/null || true
        export TESSERA_ROOT="$ROOT"
        # Don't redirect XDG dirs here: podman keeps its containers under
        # XDG_DATA_HOME. The shell runs in the container, whose HOME is
        # .sandbox/home, so its config/state/cache stay isolated anyway.
        unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN GEMINI_API_KEY OPENAI_API_KEY OPENROUTER_API_KEY
        # Hyprland would put its display into the user systemd, which your
        # usual desktop shares (and clear it on exit): keep it out of there
        export HYPRLAND_NO_SD_VARS=1
        exec dbus-run-session -- start-hyprland -- --config "$ROOT/sandbox/hypr/tty.lua"
        ;;
    reset-home)
        running && { echo "Stop the sandbox first."; exit 1; }
        rm -rf "$TESSERA_HOME" && mkdir -p "$TESSERA_HOME" && echo "Sandbox home wiped ($TESSERA_HOME)."
        ;;
    *)
        cat <<EOF
Usage: ./dev.sh <command>
  create       Create the tessera distrobox and install the toolchain
  up | down    Start / stop the nested Hyprland sandbox
  tty          Start a real (non-nested) Tessera session; run from a text console
  tty-stop     End a (frozen) tty session from anywhere [--force] [--dry-run]
  status       Show whether the sandbox is running
  reload       Restart the sandbox Quickshell
  hyprctl ...  Run hyprctl against the sandbox compositor
  run ...      Run any command inside the sandbox session
  ipc ...      Call the shell's IPC, e.g. ./dev.sh ipc panels open controlCenter TESSERA-TEST
  shot [file]  Screenshot the headless TESSERA-TEST output
  pointer ...  Move/click/scroll a virtual pointer on TESSERA-TEST, e.g. pointer move 960 15 click
               (build it once with: distrobox enter tessera -- sandbox/tools/build.sh)
  enter        Open a shell in the container
  logs [n]     Tail the sandbox Hyprland and Quickshell logs
  reset-home   Wipe the sandbox home (.sandbox/home)
Every command works on another identical sandbox with TESSERA_ARENA=2..19
(e.g. TESSERA_ARENA=2 ./dev.sh up): its own compositor, shell and home.
Sandboxes are hidden and silent: they draw into a private headless display
(see them with shot) and play into a silent Speakers. TESSERA_VISIBLE=1 up puts
the window on your desktop again; TESSERA_HOST_AUDIO=1 up uses your real audio.
TESSERA_FAKE_ACCOUNTS=<folder> up gives the Rust shell stand-in Google, iCloud and
Microsoft 365 accounts (sandbox/tools/fake-accounts.py; never real ones).
EOF
        ;;
esac
