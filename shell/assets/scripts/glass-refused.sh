#!/usr/bin/env bash
# Hyprland refused the glass plugin at this login: it was built against
# another version of Hyprland or of one of its libraries (a system update
# since). Builds it again and loads it, so glass isn't gone until someone
# presses Build glass (24 Dec: it stayed off, and nothing said so).
# Once for each state of Hyprland and its libraries: a build that fails, or
# is refused too, isn't tried at every login. Started by hypr/tessera/glass.lua.
#   glass-refused.sh stale   the same before Hyprland refuses it: the shell saw
#     packages change (pacman run by hand, yay, pamac: glassbuild.rs), and the
#     plugin was built for what was there before. Nothing when it still fits.
set -uo pipefail
data="${XDG_DATA_HOME:-$HOME/.local/share}/tessera"
here="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../../.." && pwd)"
build=""
# (the checkout this shell runs from, else the sources the installer kept)
for d in "$here" "$(cat "$data/source" 2>/dev/null)" "$data/src"; do
    [[ -n "$d" ]] || continue
    [[ -f "$d/bundle.json" ]] && exit 0 # (built for the Hyprland it holds)
    if [[ -f "$d/tools/build-plugin.sh" && -d "$d/hypr/plugin/tessera-glass" ]]; then
        build="$d/tools/build-plugin.sh"
        break
    fi
done
[[ -n "$build" ]] || exit 0
if [[ "${1:-}" == stale ]]; then
    abi="$(dirname "$build")/glass-abi.py"
    [[ -f "$abi" ]] && python3 -I "$abi" stale "$data/tessera-glass.so" || exit 0
fi
now=$({ pkg-config --modversion hyprland && for l in aquamarine hyprutils hyprgraphics hyprcursor hyprlang; do pkg-config --modversion "$l"; done; pacman -Q hyprland; } 2>/dev/null | tr '\n' ' ')
[[ -n "$now" ]] || exit 0
[[ "$(cat "$data/tessera-glass.refused" 2>/dev/null)" == "$now" ]] && exit 0
mkdir -p "$data" && printf '%s\n' "$now" >"$data/tessera-glass.refused"
if [[ "${1:-}" == stale ]]; then
    exec nice -n 10 bash "$build" --load --if-stale
fi
exec nice -n 10 bash "$build" --load
