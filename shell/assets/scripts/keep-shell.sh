#!/usr/bin/env bash
# Keeps the Tessera shell running in this Hyprland session. Hyprland runs it
# every 5 s (execs.lua); if this session has had no Tessera shell for two
# checks in a row (so not during a restart or a repair), it starts one.
# Starts, repairs and this check share one lock, so they never race into
# duplicate bars. A shell that stopped three times in 15 minutes soon after an
# update gets the recovery screen too (recover.sh: go back to before it).
#   keep-shell.sh <launch arguments, e.g. -c tessera>
set -uo pipefail
SIG="${HYPRLAND_INSTANCE_SIGNATURE:-}"
RUN="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
DIR="$RUN/hypr/$SIG"
[[ -n "$SIG" && -d "$DIR" ]] || exit 0

# The shell found last time, still there? Asked every 5 s for as long as the
# session lasts, so nothing is started for it (each look ran eight programs;
# 25 Dec): the same three things `running` asks, read by bash itself.
SEEN="$DIR/tessera-shell.pid"
still_there() {
    local p c e
    local -a env=() cmd=()
    { read -r p <"$SEEN"; } 2>/dev/null
    [[ ${p:-} =~ ^[0-9]+$ ]] || return 1
    { read -r c <"/proc/$p/comm" && mapfile -d '' -t env <"/proc/$p/environ" && mapfile -d '' -t cmd <"/proc/$p/cmdline"; } 2>/dev/null || return 1
    case $c in
        tessera-ui) [[ " ${cmd[*]} " == *" --standalone "* ]] || return 1 ;;
        tessera-shell | qs | quickshell) [[ "${cmd[*],,}" == *tessera* ]] || return 1 ;;
        *) return 1 ;;
    esac
    for e in "${env[@]}"; do
        [[ $e == "HYPRLAND_INSTANCE_SIGNATURE=$SIG" ]] && return 0
    done
    return 1
}
if still_there; then
    [[ -e "$DIR/tessera-shell.missing" ]] && rm -f "$DIR/tessera-shell.missing"
    exit 0
fi
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

running() {
    local p
    for p in $(pgrep -x tessera-shell; pgrep -x qs; pgrep -x quickshell); do
        { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null | grep -qx "HYPRLAND_INSTANCE_SIGNATURE=$SIG" || continue
        tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null | grep -qi -e tessera && { echo "$p" >"$SEEN"; return 0; }
    done
    # Standalone (rust.standalone): tessera-ui is the shell. Only one started
    # with --standalone counts: the one the QML shell starts as its helper ends with it.
    for p in $(pgrep -x tessera-ui); do
        { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null | grep -qx "HYPRLAND_INSTANCE_SIGNATURE=$SIG" || continue
        tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null | grep -q -e '--standalone' && { echo "$p" >"$SEEN"; return 0; }
    done
    # A launcher of this session still getting ready (an update's finish
    # step at login, a wait before trying again) is a shell starting: a
    # second one started a shell from a half-installed tree and counted a
    # crash that wasn't (audit #190)
    for p in $(pgrep -f 'scripts/launch-shell\.sh'); do
        [[ $p == "$$" ]] && continue
        { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null | grep -qx "HYPRLAND_INSTANCE_SIGNATURE=$SIG" && return 0
    done
    return 1
}

exec 9>"$DIR/tessera-shell.lock"
flock -n 9 || exit 0 # a start or a repair is under way
if running; then
    rm -f "$DIR/tessera-shell.missing"
    exit 0
fi
# First miss: wait for the next check before acting, unless the shell died
# with the screen locked (its mark, tessera-ui's bridges.rs locked_mark):
# then at once, so the new copy takes the lock back before Hyprland's
# "lockscreen app died" screen (lockdead_screen_delay, look.lua)
if [[ ! -e "$DIR/tessera-shell.missing" && ! -e "$RUN/tessera-locked-$SIG" ]]; then
    : >"$DIR/tessera-shell.missing"
    exit 0
fi
rm -f "$DIR/tessera-shell.missing"
"$HERE/shell-restarted.sh" "$DIR" "$@" 9>&- 6>&- # (the third time soon after an update: the recovery window)
setsid -f "$HERE/launch-shell.sh" "$@" >/dev/null 2>&1 9>&- 6>&-
sleep 2 # let it register before the lock is released
