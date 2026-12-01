#!/usr/bin/env bash
# Starts the Tessera shell with the right icon theme, then becomes it:
#   launch-shell.sh -c tessera        (installed)
#   launch-shell.sh -p <shell dir>  (from the repo)
# Quickshell only reads the icon theme at startup (QS_ICON_THEME); without
# one it falls back to bare "hicolor" and most app icons are missing. The
# theme is, in order: Settings → Appearance → Icon theme, KDE's, GNOME/GTK's,
# else the first good one installed.
set -uo pipefail
# Tessera's old name: what an install from before it still keeps under it
# moves over, once, before anything reads it, and the old environment names
# count (old-names.sh, migrate-names.py; REMOVE AFTER 2027-02-01)
source "$(dirname -- "${BASH_SOURCE[0]}")/old-names.sh"
old_names_env
old_names_migrate "${TESSERA_ROOT:-}"
# Tessera's desktop look (app fonts, Qt style, a clean terminal), once per
# machine: installs from before it get it with an update (desktop-look.py
# migrate: never again after, nor when it was turned off in Settings →
# Appearance). Python only when it hasn't run yet; in the background, as it
# may download the apps' font.
# The NVIDIA GPU drawing (hypr/tessera/discrete-gpu.lua): this login got as
# far as the shell, so the try worked ("ok <instance>"; a try that never got
# here is skipped at the next login)
GPU_STATE="${XDG_STATE_HOME:-$HOME/.local/state}/tessera/discrete-gpu"
if [[ "$(cat "$GPU_STATE" 2>/dev/null)" == "trying ${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    printf 'ok %s\n' "${HYPRLAND_INSTANCE_SIGNATURE:-}" >"$GPU_STATE" 2>/dev/null || true
fi
# An older Tessera's GNOME file picker for Nautilus: no app could open a
# file dialog outside GNOME (GitHub #3). GTK's again, once (file-picker.py
# migrate; Python only when the line is there)
if grep -qs 'FileChooser=gnome' "${XDG_CONFIG_HOME:-$HOME/.config}/xdg-desktop-portal/hyprland-portals.conf"; then
    setsid -f python3 -I "$(dirname -- "${BASH_SOURCE[0]}")/file-picker.py" migrate </dev/null >/dev/null 2>&1 || true
fi
if ! grep -qs '"migrated": true' "${XDG_STATE_HOME:-$HOME/.local/state}/tessera/desktop-look.json"; then
    setsid -f python3 -I "$(dirname -- "${BASH_SOURCE[0]}")/desktop-look.py" migrate </dev/null >/dev/null 2>&1 || true
fi
# Updater/watchdog restarts can inherit an older environment than Hyprland's
# reloaded config. Apps launched by this shell still need the startup palette.
# KDE's theme, or qt6ct when you've set it up and KDE's isn't installed or
# your environment.d asks for qt6ct (the same rule as hypr/tessera/look.lua).
qt6ct_chosen() {
    local cfg="${XDG_CONFIG_HOME:-$HOME/.config}" plugins="${TESSERA_SYSTEM_ROOT:-}/usr/lib/qt6/plugins/platformthemes"
    [[ -f "$cfg/qt6ct/qt6ct.conf" && -f "$plugins/libqt6ct.so" ]] || return 1
    [[ ! -f "$plugins/KDEPlasmaPlatformTheme6.so" ]] && return 0
    grep -lsqE '^[[:space:]]*QT_QPA_PLATFORMTHEME="?qt6ct' "$cfg"/environment.d/*.conf
}
if [[ -z "${QT_QPA_PLATFORMTHEME:-}" ]]; then
    if qt6ct_chosen; then export QT_QPA_PLATFORMTHEME=qt6ct; else export QT_QPA_PLATFORMTHEME=kde; fi
fi

themes_dirs=("${XDG_DATA_HOME:-$HOME/.local/share}/icons" "$HOME/.local/share/icons" "$HOME/.icons" /usr/local/share/icons /usr/share/icons) # (the tty session moves XDG_DATA_HOME; icons installed for you stay in ~/.local/share)
installed() {
    local d
    for d in "${themes_dirs[@]}"; do
        [[ -f "$d/$1/index.theme" ]] && grep -q "^Directories=" "$d/$1/index.theme" && return 0
    done
    return 1
}

pick=""
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/tessera/config.json"
if [[ -f "$cfg" ]]; then
    pick="$(sed -n 's/.*"iconTheme"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$cfg" | head -1)"
fi
# Each app's own logo by default (Tessera styles it: Clear in Glass, Themed in
# Material): Adwaita draws the folders and system icons but leaves apps to
# the icons they ship. An icon theme chosen in Settings wins.
if [[ -z "$pick" ]] && installed Adwaita; then
    pick=Adwaita
fi
if [[ -z "$pick" && -f "${XDG_CONFIG_HOME:-$HOME/.config}/kdeglobals" ]]; then
    pick="$(sed -n '/^\[Icons\]/,/^\[/{s/^Theme=//p}' "${XDG_CONFIG_HOME:-$HOME/.config}/kdeglobals" | head -1)"
fi
if [[ -z "$pick" ]] && command -v gsettings >/dev/null; then
    pick="$(gsettings get org.gnome.desktop.interface icon-theme 2>/dev/null | tr -d "'")"
fi
if [[ -z "$pick" ]]; then
    pick="$(sed -n 's/^gtk-icon-theme-name[[:space:]]*=[[:space:]]*//p' "${XDG_CONFIG_HOME:-$HOME/.config}"/gtk-[34].0/settings.ini 2>/dev/null | head -1 | tr -d '"')"
fi
if [[ -z "$pick" ]] || ! installed "$pick"; then
    pick=""
    for t in Papirus-Dark Papirus breeze-plus-dark breeze-dark breeze Adwaita; do
        installed "$t" && { pick="$t"; break; }
    done
fi
[[ -n "$pick" ]] && export QS_ICON_THEME="$pick"

# Live wallpapers: decode video on the GPU (VA-API) when there is one
if [[ -z "${QT_FFMPEG_DECODING_HW_DEVICE_TYPES:-}" ]] && compgen -G "/dev/dri/renderD*" >/dev/null; then
    export QT_FFMPEG_DECODING_HW_DEVICE_TYPES=vaapi,drm
fi
# Tessera's own Quickshell (tools/build-quickshell.sh), when there is one:
# kept in step with the system's Qt even if the system's Quickshell is pinned
# by another setup. Its QML modules come first on the import path.
QS=qs
LOCAL=""
for d in "${XDG_DATA_HOME:-}/tessera" "$HOME/.local/share/tessera"; do
    [[ -n "$d" && -x "$d/quickshell/bin/qs" && -d "$d/quickshell/lib/qt6/qml/Quickshell" ]] && { LOCAL="$d/quickshell"; break; }
done
if [[ -n "$LOCAL" ]]; then
    QS="$LOCAL/bin/qs"
    export QML_IMPORT_PATH="$LOCAL/lib/qt6/qml${QML_IMPORT_PATH:+:$QML_IMPORT_PATH}"
    export QML2_IMPORT_PATH="$QML_IMPORT_PATH"
fi
# Tessera's native helpers (shell/native/build.sh), when built for this Qt: the
# Tessera.Native QML module (glass kept in step from C++). Without them the
# shell uses its QML fallback. TESSERA_NO_NATIVE=1 forces the fallback.
NATIVE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/native/build"
if [[ "${TESSERA_NO_NATIVE:-}" != 1 ]] && [[ -d "$NATIVE/qml/Tessera/Native" ]]; then
    want=$(cat "$NATIVE/built-for-qt" 2>/dev/null || true)
    have=$( { /usr/lib/qt6/bin/qtpaths --qt-version || qmake6 -query QT_VERSION; } 2>/dev/null || true)
    if [[ -z "$want" || -z "$have" || "$want" == "$have" ]]; then
        export QML_IMPORT_PATH="$NATIVE/qml${QML_IMPORT_PATH:+:$QML_IMPORT_PATH}"
        export QML2_IMPORT_PATH="$QML_IMPORT_PATH"
    fi
fi
# Qt's SVG renderer can't size the tiny drop-shadow blur in a couple of icon
# theme files (MacTahoe's Google Maps and Android Studio), skips just that
# blur (it's invisible at icon sizes) and logs a warning each time one loads.
# Only that category is muted; every other warning still shows.
export QT_LOGGING_RULES="${QT_LOGGING_RULES:+$QT_LOGGING_RULES;}qt.svg.draw.warning=false"
# (setsid -f: on its own, not a child of the shell this becomes. Started with
# `&`, it was: when one already runs (a shell restart) it ends at once, and
# the shell, which doesn't wait for children it didn't start, kept it as a
# zombie for its whole life)
setsid -f "$(dirname -- "${BASH_SOURCE[0]}")/start-idle.sh" "$QS" </dev/null >/dev/null 2>&1
# The login rescue's note, once, when it stepped in since the last login
# (what broke, what was rolled back, Restore): only a file read when there's none
if [[ -f /var/lib/tessera/rescue/note.json ]]; then
    setsid -f python3 -I "$(dirname -- "${BASH_SOURCE[0]}")/rescue-note.py" </dev/null >/dev/null 2>&1
fi

# Standalone (rust.standalone, on unless set to false; TESSERA_STANDALONE=1
# forces it, =0 forbids it): no Quickshell. tessera-ui draws every surface and
# does what the QML shell did (native/tessera-ui/host). This process becomes it,
# as it becomes the shell below. Without the tessera-ui binary: the QML shell.
# A safety net: each standalone start is counted in $STARTS, and tessera-ui
# removes the count once it has stayed up a minute. A crash is retried once
# (keep-shell.sh starts it again); a second start that didn't last and this
# start is the QML shell instead, the basic fallback (16 Nov: only the Rust
# shell is maintained), with a note in $FALLBACK saying why: the QML shell
# shows it (modules/fallback) with Try again, until tessera-ui next stays up.
STARTS="${XDG_STATE_HOME:-$HOME/.local/state}/tessera/standalone-starts"
FALLBACK="${XDG_STATE_HOME:-$HOME/.local/state}/tessera/fallback"
# A count file's first line as a number (0 when it's missing or damaged:
# never fed to the shell's arithmetic as it is)
count_of() {
    local n
    n=$(head -1 "$1" 2>/dev/null)
    [[ $n =~ ^[0-9]+$ ]] && echo "$n" || echo 0
}
# A Tessera update made ready in the background and not installed yet (no
# "Restart shell now", no lock since): installed now, at login, before any
# shell starts (tools/tessera-update.py finish: renames and copies, seconds;
# the new shell's Software Update says how it went)
# An update cut off halfway (the computer went off, it was stopped: its
# journal is still there) is put back first, exactly as it was before it,
# so the checkout and tessera-ui are never of two versions
CHECKOUT="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../../.." && pwd -P)"
# (a copied install, ~/.config/quickshell/tessera, has no tools/ next to it:
# the checkout it came from, which install.sh notes in tessera/source, as
# tessera-ui's own env.rs finds it)
if [[ ! -f "$CHECKOUT/tools/tessera-update.py" ]]; then
    src="$(head -1 "${XDG_DATA_HOME:-$HOME/.local/share}/tessera/source" 2>/dev/null || true)"
    [[ -n "$src" && -f "$src/tools/tessera-update.py" ]] && CHECKOUT="$src"
fi
UPSTATE="${XDG_STATE_HOME:-$HOME/.local/state}/tessera"
# Your own runtime folder, never a fixed name under /tmp (another local user
# could plant a link there): empty when there's no private one, and then the
# update result goes to a fresh temporary file and the shell starts without
# its named link
RUNDIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
[[ -d "$RUNDIR" && -O "$RUNDIR" && ! -L "$RUNDIR" ]] || RUNDIR=""
if [[ ( -s "$UPSTATE/update-staged/staged.json" || -s "$UPSTATE/update-journal.json" ) && -f "$CHECKOUT/tools/tessera-update.py" ]]; then
    result="${RUNDIR:+$RUNDIR/tessera-update-result.json}"
    [[ -n "$result" ]] || result="$(mktemp 2>/dev/null || echo /dev/null)"
    python3 -I "$CHECKOUT/tools/tessera-update.py" finish --if-ready --config "${XDG_CONFIG_HOME:-$HOME/.config}/tessera" \
        >"$result" 2>>"$(dirname "$STARTS")/update-at-login.log" || true
    # (the update merged new Hyprland files into ~/.config/hypr, which
    # Hyprland read before this: read again; update-run.sh does the same)
    if python3 -I -c 'import json, sys; sys.exit(0 if (json.load(open(sys.argv[1])).get("config") or {}).get("hypr") else 1)' \
        "$result" 2>/dev/null; then
        hyprctl reload config-only >/dev/null 2>&1 || true
    fi
fi
# A shell just updated that doesn't stay up: straight back to the Rust
# build it had before (tessera-ui.prev), once, saying so; that version is
# marked bad and not offered again until a newer one. Only if that one
# fails too does the QML fallback below take over.
FRESH="${XDG_STATE_HOME:-$HOME/.local/state}/tessera/fresh-update.json"
rollback_ui() {
    [[ -s "$FRESH" && -f "$CHECKOUT/tools/native-install.py" ]] || return 1
    (( $(date +%s) - $(stat -c %Y "$FRESH" 2>/dev/null || echo 0) < 3600 )) || { rm -f "$FRESH"; return 1; }
    rm -f "$FRESH" # (once)
    # (a copy that runs from a bundle: the whole previous version back, one
    # rename, tools/tessera-bundle.py; the tessera-ui link follows it)
    if [[ -f "$CHECKOUT/bundle.json" && -f "$CHECKOUT/tools/tessera-bundle.py" ]]; then
        python3 -I "$CHECKOUT/tools/tessera-bundle.py" rollback --json >/dev/null 2>&1
        return
    fi
    python3 -I "$CHECKOUT/tools/native-install.py" rollback --json >/dev/null 2>&1
}
# Quickshell is there and answers (the QML fallback can start)
qml_runs() {
    local q
    q=$(command -v "$QS" 2>/dev/null) || return 1
    timeout 5 "$q" --version >/dev/null 2>&1
}
standalone_ui() {
    [[ "${TESSERA_STANDALONE:-}" == 0 ]] && return 1
    if [[ "${TESSERA_STANDALONE:-}" != 1 ]]; then
        local c="${XDG_CONFIG_HOME:-$HOME/.config}/tessera/config.json"
        # (no settings file, or no rust.standalone in it: on; a file that
        # can't be read, too: tessera-ui keeps it aside and says so, where
        # the QML shell would only quietly use its defaults)
        [[ -f "$c" ]] && ! python3 -I -c '
import json, sys
try:
    off = json.load(open(sys.argv[1]))["rust"]["standalone"] is False
except Exception:
    off = False
sys.exit(1 if off else 0)' "$c" 2>/dev/null && return 1
        # (a new login tries the Rust shell again: the fallback holds for the
        # session it happened in, the note's third line)
        if [[ -s "$FALLBACK" && "$(sed -n 3p "$FALLBACK")" != "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
            rm -f "$FALLBACK" "$STARTS"
        fi
        # (the count is per login too: its second line is the session it was
        # counted in. 18 Nov it survived a reboot without a note, and every
        # login after started the QML shell)
        if [[ -s "$STARTS" && "$(sed -n 2p "$STARTS")" != "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
            rm -f "$STARTS"
        fi
        if (( $(count_of "$STARTS") >= 2 )) && rollback_ui; then
            echo "launch-shell: the updated tessera-ui didn't stay up twice: back to the previous build" >&2
            rm -f "$STARTS"
        fi
        # (the QML shell only when it can start at all: a bundle install may
        # not have Quickshell, and a Qt update breaks a frozen build. Else the
        # Rust shell again, said, after a wait that grows each time; audit #98)
        if (( $(count_of "$STARTS") >= 2 )) && ! qml_runs; then
            local tries waited rf step
            rf="$(dirname "$STARTS")/rust-retries"
            # (counted per login, as the starts are)
            [[ "$(sed -n 2p "$rf" 2>/dev/null)" == "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] || rm -f "$rf"
            tries=$(( $(count_of "$rf") + 1 ))
            printf '%s\n%s\n' "$tries" "${HYPRLAND_INSTANCE_SIGNATURE:-}" >"$rf" 2>/dev/null
            step=${TESSERA_SHELL_RETRY_STEP:-30}
            waited=$(( tries * step > 300 ? 300 : tries * step ))
            echo "launch-shell: tessera-ui didn't stay up twice and the QML shell can't start: tessera-ui again in ${waited}s" >&2
            notify-send -a Tessera -u critical "Tessera's shell keeps stopping" \
                "The fallback shell (Quickshell) isn't available, so Tessera tries again in ${waited} seconds. Settings → Report a Bug has the crash." 2>/dev/null &
            rm -f "$STARTS"
            sleep "$waited"
        fi
        if (( $(count_of "$STARTS") >= 2 )); then
            echo "launch-shell: tessera-ui didn't stay up twice: the QML shell this time ($STARTS)" >&2
            # (why, for the fallback's notice: the crash's own line when the
            # log has one; an EGL failure wrote its note already. A panic in
            # one part is caught and logged too, so the loop's own, the last
            # "thread 'main' panicked", comes first; its crash report, in
            # crashes/, is named: Settings → Report a Bug saves it)
            if [[ ! -s "$FALLBACK" ]]; then
                local why log report
                log="$(dirname "$STARTS")/tessera-ui.log"
                why=$(grep -ah "thread 'main' panicked at" "$log" 2>/dev/null | tail -1)
                [[ -n "$why" ]] || why=$(grep -ah -e 'panicked at' -e "can't draw" "$log" 2>/dev/null | tail -1)
                why=$(printf '%s' "$why" | sed 's/^tessera-ui: //' | cut -c1-160)
                report=$(ls -1t "$(dirname "$STARTS")/crashes/"*.txt 2>/dev/null | head -1)
                printf '%s\n%s\n%s\n' "The Rust shell crashed twice${why:+ ($why)}${report:+; report: ${report##*/}}" "$(date +%s)" "${HYPRLAND_INSTANCE_SIGNATURE:-}" >"$FALLBACK" 2>/dev/null
            fi
            # (Settings → Health lists it: tessera-ui's core/src/health.rs;
            # health_event.py adds it under the record's lock, so the shell
            # cutting the file never drops it; audit #824)
            XDG_STATE_HOME="$(dirname "$(dirname "$STARTS")")" python3 -I "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/health_event.py" \
                event fallback why "$(head -n1 "$FALLBACK" 2>/dev/null | cut -c1-200)" >/dev/null 2>&1 || true
            return 1
        fi
    fi
    local b
    for b in "${TESSERA_UI:-}" "${XDG_DATA_HOME:-$HOME/.local/share}/tessera/bin/tessera-ui" "$HOME/.local/share/tessera/bin/tessera-ui"; do
        [[ -n "$b" && -x "$b" ]] && { echo "$b"; return 0; }
    done
    return 1
}
if ui="$(standalone_ui)"; then
    # (decided before the Material look's QML root is assembled: tessera-ui
    # doesn't need it, and the seconds it took left a gap with no shell)
    look=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1])).get("appearance", {}).get("look", "glass"))' \
        "${XDG_CONFIG_HOME:-$HOME/.config}/tessera/config.json" 2>/dev/null || echo glass)
    export TESSERA_SHELL=1 TESSERA_LOOK="$look" TESSERA_STANDALONE=1
    # (where the QML shell is: tessera-ui becomes it when it can't draw, EGL
    # not starting on this computer's graphics, so there's always a shell)
    TESSERA_QML_FALLBACK="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../.." && pwd -P)"
    export TESSERA_QML_FALLBACK
    mkdir -p "$(dirname "$STARTS")"
    printf '%s\n%s\n' $(( $(count_of "$STARTS") + 1 )) "${HYPRLAND_INSTANCE_SIGNATURE:-}" > "$STARTS"
    # (its messages, and a crash's, in tessera-ui.log; the run before's in .1)
    log="$(dirname "$STARTS")/tessera-ui.log"
    [[ -f "$log" ]] && mv -f "$log" "$log.1"
    export RUST_BACKTRACE=1
    exec "$ui" --standalone </dev/null >>"$log" 2>&1
fi

# The look (Settings → Appearance → Look). Glass is this shell folder.
# Material (experimental) is the material/ folder beside it, run as a root of
# links over this one (material-root.py): only its own files differ. Whatever
# the arguments name (-c tessera, this folder, or the Material root, as a
# restart passes them on), the shell starts from the root of the look chosen;
# without the material/ folder (a copied install), Glass.
SELF_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../.." && pwd -P)"
MATERIAL_DIR="$(dirname "$SELF_DIR")/material"
MATERIAL_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/tessera/material-shell"
look=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1])).get("appearance", {}).get("look", "glass"))' \
    "${XDG_CONFIG_HOME:-$HOME/.config}/tessera/config.json" 2>/dev/null || echo glass)
target=""
if [[ "$look" == material && -f "$MATERIAL_DIR/shell.qml" ]] &&
    python3 -I "$SELF_DIR/assets/scripts/material-root.py" "$SELF_DIR" "$MATERIAL_DIR" "$MATERIAL_ROOT" >/dev/null; then
    target="$MATERIAL_ROOT"
else
    look=glass
fi
args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        -c | --config)
            c="${2:-}"
            if [[ "$c" == tessera && -n "$target" ]]; then
                args+=(-p "$target")
            else
                args+=("$1" "$c")
            fi
            shift 2 || shift
            ;;
        -p | --path)
            p="${2:-}"
            if [[ "$p" == "$MATERIAL_ROOT" || "$(readlink -f "$p" 2>/dev/null)" == "$SELF_DIR" ]]; then
                args+=(-p "${target:-$SELF_DIR}")
            else
                args+=("$1" "$p")
            fi
            shift 2 || shift
            ;;
        *)
            args+=("$1")
            shift
            ;;
    esac
done
# (how the session's scripts tell a Tessera shell, whichever root it runs)
export TESSERA_SHELL=1 TESSERA_LOOK="$look"
# The Material look is experimental: if it doesn't come up (its lock screen
# isn't answering within 20 s, or it quits first, as Quickshell does when its
# files don't load), back to Glass, so a broken Material never leaves you
# without a shell. This process becomes the shell (same PID).
if [[ $look == material ]]; then
    (
        me=$$
        sig="${HYPRLAND_INSTANCE_SIGNATURE:-}"
        for _ in $(seq 40); do
            sleep 0.5
            kill -0 "$me" 2>/dev/null || break
            "$QS" -p "$MATERIAL_ROOT" ipc show 2>/dev/null | grep -q "^target lock$" && exit 0
        done
        kill "$me" 2>/dev/null && sleep 0.5
        kill -0 "$me" 2>/dev/null && kill -9 "$me" 2>/dev/null
        python3 -I -c 'import json, sys; p = sys.argv[1]; j = json.load(open(p)); j.setdefault("appearance", {})["look"] = "glass"; open(p, "w").write(json.dumps(j, indent=4))' \
            "${XDG_CONFIG_HOME:-$HOME/.config}/tessera/config.json" || exit 0
        notify-send -a Tessera "Back to the Glass look" "The Material look (experimental) didn't start, so Tessera went back to Glass." 2>/dev/null
        # (unless another shell was started for this session meanwhile)
        for p in $(pgrep -x tessera-shell; pgrep -x qs; pgrep -x quickshell); do
            [[ $p == "$me" ]] && continue
            e=$( { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null)
            grep -qx "TESSERA_SHELL=1" <<<"$e" && grep -qx "HYPRLAND_INSTANCE_SIGNATURE=$sig" <<<"$e" && exit 0
        done
        setsid -f "$SELF_DIR/assets/scripts/launch-shell.sh" -p "$SELF_DIR" </dev/null >/dev/null 2>&1
    ) </dev/null >/dev/null 2>&1 &
    disown
fi
# Its own process name. CachyOS's ananicy-cpp files every "qs" as a
# background service (nice 10), so the shell stuttered whenever an app was
# busy; started through a link called tessera-shell, the process takes that
# name, which only Tessera's own rule (tessera-root.py's ANANICY_TEXT:
# interactive, like GNOME Shell and KWin) matches.
# While something from before that name watches the shell and looks for
# "qs" (an update installing this version, its script a copy of the old one,
# or a tty session's watchdog that doesn't note itself in
# tessera-watchdog.names), the shell keeps "qs": the update screen would say
# the shell didn't start, the watchdog would start another. The next start
# takes the name.
shell_name() {
    local p f d
    for p in $(pgrep -f '/tessera-update\.[^/]*/run\.sh'); do
        f=$( { tr '\0' '\n' <"/proc/$p/cmdline"; } 2>/dev/null | sed -n 2p)
        [[ -f $f ]] || continue
        grep -q 'pgrep -x tessera-shell' "$f" && continue
        return 0 # (qs)
    done
    d="${XDG_RUNTIME_DIR:-/tmp}/hypr/${HYPRLAND_INSTANCE_SIGNATURE:-}"
    for p in $(pgrep -f 'tty-shell\.sh watchdog'); do
        { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null | grep -qx "HYPRLAND_INSTANCE_SIGNATURE=${HYPRLAND_INSTANCE_SIGNATURE:-}" || continue
        [[ "$(cat "$d/tessera-watchdog.names" 2>/dev/null)" == "$p" ]] && continue
        return 0 # (qs)
    done
    echo tessera-shell
}
# (NVIDIA drawing: Qt Quick on Vulkan, or every QML surface is black; qt-gpu.sh)
# shellcheck source=qt-gpu.sh
if source "$(dirname -- "${BASH_SOURCE[0]}")/qt-gpu.sh" 2>/dev/null; then
    qt_gpu_env
fi
QSPATH="$(command -v "$QS" 2>/dev/null || true)"
LINKS="${RUNDIR:+$RUNDIR/tessera-bin}"
name="$(shell_name)"
if [[ -n "$QSPATH" && -n "$name" && -n "$LINKS" ]] && mkdir -p -m 700 "$LINKS" 2>/dev/null && ln -sfn "$QSPATH" "$LINKS/$name" 2>/dev/null; then
    QS="$LINKS/$name"
fi
exec "$QS" "${args[@]}"
