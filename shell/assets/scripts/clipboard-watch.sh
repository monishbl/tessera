#!/usr/bin/env bash
# The clipboard recorder (wl-paste --watch cliphist store), started again when
# it ends: it was started once per login, and after it stopped nothing copied
# was kept until the next one (24 Dec). Hyprland runs this as the session
# starts (execs.lua); Settings -> Health's Fix runs it too. One per session.
# It ends with the session: with Hyprland gone wl-paste fails at once, and
# after ten such tries in a row this gives up.
set -uo pipefail
RUN="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
DIR="$RUN/hypr/${HYPRLAND_INSTANCE_SIGNATURE:-}"
[[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" && -d "$DIR" ]] || DIR="$RUN"
command -v wl-paste >/dev/null && command -v cliphist >/dev/null || exit 1
exec 9>"$DIR/tessera-clipboard.lock"
flock -n 9 || exit 0 # one runs, or is about to start again
failed=0
while ((failed < 10)); do
    began=$SECONDS
    wl-paste --watch cliphist store 9>&- 2>/dev/null
    if ((SECONDS - began < 5)); then failed=$((failed + 1)); else failed=0; fi
    sleep "${TESSERA_CLIPBOARD_PAUSE:-2}"
done
