#!/usr/bin/env bash
# Builds the tessera-glass Hyprland plugin against the installed Hyprland headers
# and puts it where Tessera's Hyprland config loads it from. Run it again after a
# Hyprland update (Settings → Appearance offers this when the plugin is stale).
#   tools/build-plugin.sh [--load] [--if-stale]
#     --load also loads it into the running Hyprland
#     --if-stale builds only when there is a plugin and it was built for another
#     Hyprland, or other versions of its libraries (tools/glass-abi.py): what a
#     system update calls
#   tools/build-plugin.sh --load-only   builds nothing: loads the one that's there
#     (the updater's, once its own build is in place: the checks are here only)
#
# The whole run goes through tools/build-progress.py when it's beside this:
# the phase, the time and the log ($XDG_STATE_HOME/tessera/build.log) for the
# installer, Software Update and Settings → Appearance (which runs this, with
# --load, and shows how far it is). A failure says why on a line starting
# "error: " (the progress file's "error": Settings shows it).
# Beside the plugin it writes tessera-glass.built-for: the Hyprland version it
# was built for (Settings compares it with the running Hyprland), and
# tessera-glass.built-against: exactly what Hyprland compares (glass-abi.py).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOAD=0 BUILD=1 IF_STALE=0
for a in "$@"; do
    case "$a" in
        --load) LOAD=1 ;;
        --load-only) LOAD=1 BUILD=0 ;;
        --if-stale) IF_STALE=1 ;;
    esac
done
# glass-abi.py's answer (3: it can't tell, or isn't here)
abi() {
    [[ -f "$ROOT/tools/glass-abi.py" ]] && command -v python3 >/dev/null || return 3
    python3 -I "$ROOT/tools/glass-abi.py" "$@"
}
if [[ -z "${TESSERA_PLUGIN_INNER:-}" ]] && (( BUILD )); then
    # One build of it at a time (a system update, the shell and a login can
    # all ask for it at once): the next one waits, then looks again
    lockdir="${TESSERA_PLUGIN_DEST:-${XDG_DATA_HOME:-$HOME/.local/share}/tessera}"
    if command -v flock >/dev/null && mkdir -p "$lockdir" 2>/dev/null && exec 9>"$lockdir/tessera-glass.lock"; then
        flock -w 900 9 || { echo "error: the glass plugin is still being built by something else"; exit 1; }
    fi
    if (( IF_STALE )); then
        if ! abi stale "$lockdir/tessera-glass.so"; then
            echo "The glass plugin fits this Hyprland: nothing to build"
            exit 0
        fi
    fi
fi
if [[ -z "${TESSERA_PLUGIN_INNER:-}" ]] && (( BUILD )) && command -v python3 >/dev/null && [[ -f "$ROOT/tools/build-progress.py" ]]; then
    exec python3 -I "$ROOT/tools/build-progress.py" make --label tessera-glass --title "the glass plugin" -- env TESSERA_PLUGIN_INNER=1 bash "${BASH_SOURCE[0]}" "$@"
fi
# (folders under Tessera's old name move over first, never both: migrate-names.py)
python3 -I "$ROOT/shell/assets/scripts/migrate-names.py" --no-checkout 2>/dev/null || true
# (TESSERA_PLUGIN_DEST: the updater's staging folder, swapped in at the
# shell's restart; without --load it never touches the session either way:
# Hyprland loads the plugin at login, and keeps the copy it has loaded)
DEST="${TESSERA_PLUGIN_DEST:-${XDG_DATA_HOME:-$HOME/.local/share}/tessera}"
# X.Y.Z out of whatever a version says ("v0.57.2-b", "0.57.2.r12.gabc")
xyz() { grep -oE '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -1; }
if (( ! BUILD )); then
    [[ -f "$DEST/tessera-glass.so" ]] || { echo "error: there's no glass plugin in $DEST"; exit 1; }
    headers=$(xyz <"$DEST/tessera-glass.built-for" 2>/dev/null || true)
elif ! command -v pkg-config >/dev/null || ! pkg-config --exists hyprland; then
    echo "error: Hyprland's headers aren't installed: on Arch they come with the hyprland package; you also need base-devel and pkgconf"
    exit 1
else
    headers=$(pkg-config --modversion hyprland | xyz)
fi
running=""
if (( LOAD )) && command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    running=$(hyprctl version -j 2>/dev/null | sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' | xyz || true)
    [[ -n "$running" ]] || running=$(hyprctl version 2>/dev/null | head -1 | xyz || true)
fi
if (( BUILD )); then
    echo "Building the glass plugin for Hyprland $headers${running:+ (running: $running)}"
    make -C "$ROOT/hypr/plugin/tessera-glass" -s
    mkdir -p "$DEST"
    # Proved before it replaces the one that's there, without loading it
    # anywhere: the installed Hyprland's key, and every symbol it needs
    why="" rc=0
    why=$(abi check "$ROOT/hypr/plugin/tessera-glass/tessera-glass.so") || rc=$?
    if (( rc == 1 )); then
        echo "error: the new build wouldn't load: $why"
        exit 1
    fi
    key=$(abi key) || key=""
    cp "$ROOT/hypr/plugin/tessera-glass/tessera-glass.so" "$DEST/tessera-glass.so.new"
    mv "$DEST/tessera-glass.so.new" "$DEST/tessera-glass.so"
    # (a new build is tried again at the next start: hypr/tessera/glass.lua's crash mark goes)
    rm -f "$DEST/tessera-glass.loading"
    printf '%s\n' "$headers" >"$DEST/tessera-glass.built-for"
    if [[ -n "$key" ]]; then
        printf '%s\n' "$key" >"$DEST/tessera-glass.built-against"
    else
        rm -f "$DEST/tessera-glass.built-against"
    fi
    echo "Built $DEST/tessera-glass.so for Hyprland $headers"
fi
(( LOAD )) || exit 0
if ! command -v hyprctl >/dev/null || [[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    echo "Not in a Hyprland session: it loads at your next login"
    exit 0
fi
# Hyprland's own program was replaced since this session started (a system
# update, the same version rebuilt too): it can't load any plugin until the
# next login ("cannot make canonical path … /proc/self/exe"). Known before
# anything is unloaded: the glass that's still running stays (23 Dec: it was
# taken out, and nothing could be put in its place).
hypr_pid=$(head -1 "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/hypr/$HYPRLAND_INSTANCE_SIGNATURE/hyprland.lock" 2>/dev/null || true)
if [[ "$hypr_pid" =~ ^[0-9]+$ && "$(readlink "${TESSERA_PROC:-/proc}/$hypr_pid/exe" 2>/dev/null)" == *" (deleted)" ]]; then
    echo "Hyprland was updated since you logged in: glass is ready, and loads when you log out and back in"
    exit 0
fi
# A plugin built from other headers than the running Hyprland's doesn't load
# (Hyprland checks): the package was updated since this session started, or
# the headers are another build's
if [[ -n "$running" && "$running" != "$headers" ]]; then
    echo "error: Hyprland's headers ($headers) don't match the running Hyprland ($running)"
    exit 1
fi
# The same version, but another build of it or of its libraries than the
# headers (22 Dec): refused as well. Known before the running glass is unloaded
if (( ! BUILD )) && abi stale "$DEST/tessera-glass.so"; then
    echo "error: the glass plugin there was built for another Hyprland"
    exit 1
fi
rc=0
why=$(abi login) || rc=$?
if (( rc == 0 )) && [[ -n "$why" ]]; then
    echo "Glass is ready, and loads when you log out and back in: $why"
    exit 0
fi
# Where this session's Hyprland config loads it from (hypr/tessera/glass.lua):
# a console session started from a checkout (sandbox/tty-shell.sh sets
# TESSERA_ROOT and TESSERA_TTY) loads the checkout's own build; an installed
# session the copy in $DEST
so="$DEST/tessera-glass.so"
from="${TESSERA_ROOT:-}"
if [[ "${TESSERA_TTY:-}" == 1 && -n "$from" && "$(cd "$from" 2>/dev/null && pwd -P)" == "$(cd "$ROOT" && pwd -P)" ]]; then
    so="$ROOT/hypr/plugin/tessera-glass/tessera-glass.so"
fi
# (every copy this session may have loaded, or two would draw the glass)
for old in "$DEST/tessera-glass.so" "$ROOT/hypr/plugin/tessera-glass/tessera-glass.so"; do
    hyprctl plugin unload "$old" >/dev/null 2>&1 || true
done
out=$(hyprctl plugin load "$so" 2>&1 || true)
if [[ "$(printf '%s' "$out" | tr -d '[:space:]')" != ok ]]; then
    echo "hyprctl: $out"
    if printf '%s' "$out" | grep -qiE 'version|mismatch|hash'; then
        echo "error: Hyprland's headers ($headers) don't match the running Hyprland"
    else
        echo "error: Hyprland didn't load it: $(printf '%s' "$out" | head -1)"
    fi
    exit 1
fi
echo "Loaded $so"
