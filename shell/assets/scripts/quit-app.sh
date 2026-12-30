#!/usr/bin/env bash
# Quit an app for real (the dock's and the menu bar's Quit, like macOS),
# after its windows were asked to close (services/Apps.qml quit()).
#   quit-app.sh <pid> [pid…]    the processes behind the app's windows
# Apps that hide to the tray on close (Electron: Claude, Webex, Discord;
# Ente Auth) keep running after that. So: wait up to 3 s for them to end;
# if they're still running and none of their windows is still showing (one
# still showing means the app is asking something, "Save changes?", so
# it's left to you), SIGTERM the app's process tree, then SIGKILL whatever
# is left 5 s later. Never the compositor, the shell or the session, nor
# anything running under them (a nested test session in a terminal, say).
# If it can't tell whether a window is showing, it ends nothing.
#
# tessera-ui says more (core/src/services/quit.rs), before the pids:
#   --name NAME   the app's name: a window still showing then gets an alert
#                 with "Force quit" on it instead of nothing, for 2 minutes
#   --icon ICON   that alert's icon
#   --was A,B     its windows (addresses) that were in sight when Quit was
#                 pressed: one that's minimized now was put away by the app
#                 itself (Webex does), so it asks nothing
#   --keep P,Q    other apps' processes: neither they nor anything under them
#   --wait N      seconds to end by itself (3; an app told to by its own menu
#                 bar icon gets longer)
#   --force       end it now, whatever it shows (you pressed Force quit)
set -u
back="" name="" icon="dialog-question" was="" keep="" patience=3 force=0
while [[ "${1:-}" == --* ]]; do
    case "$1" in
        --name) name="${2:-}"; shift 2 || exit 2 ;;
        --icon) icon="${2:-$icon}"; shift 2 || exit 2 ;;
        --was) was="${2:-}"; shift 2 || exit 2 ;;
        --keep) keep=",${2:-},"; shift 2 || exit 2 ;;
        --wait) patience="${2:-3}"; shift 2 || exit 2 ;;
        --force) force=1; shift ;;
        --) shift; break ;;
        *) exit 2 ;;
    esac
done
[[ "$patience" =~ ^[0-9]{1,2}$ ]] || patience=3

# Processes the session can't lose: neither they nor anything under them
protected() { # pid
    local comm cmd
    comm=$(cat "/proc/$1/comm" 2>/dev/null) || return 0
    case "$comm" in
        Hyprland|hyprland|start-hyprland|quickshell|qs|tessera-ui|tessera-ui.rea*|tessera-shell|systemd|dbus-daemon|dbus-broker|Xwayland|pipewire*|wireplumber|login|sddm*|ly*|gdm*|greetd|distrobox*|podman|conmon) return 0 ;;
    esac
    cmd=$(tr '\0' ' ' <"/proc/$1/cmdline" 2>/dev/null)
    [[ "$cmd" == *Hyprland* || "$cmd" == *start-hyprland* || "$cmd" == *"qs -p"* || "$cmd" == *watch.sh* ||
        "$cmd" == *tty-shell.sh* || "$cmd" == *dev.sh* || "$cmd" == *distrobox* || "$cmd" == *launch-shell.sh* ]]
}
# When a process started (clock ticks since boot): a pid seen again later is
# the same process only if this matches (pids get reused)
started() { awk '{ sub(/^.*\) /, ""); print $20 }' "/proc/$1/stat" 2>/dev/null; }

# The app's processes: the window's process and everything under it, taken
# now (children are re-parented once the parent ends), stopping at anything
# protected
tree() {
    local p
    for p in "$@"; do
        [[ "$p" =~ ^[0-9]+$ ]] && (( p > 1 )) || continue
        [[ "$p" == "$$" || "$p" == "$PPID" ]] && continue
        [[ "$keep" == *",$p,"* ]] && continue
        protected "$p" && continue
        echo "$p"
        tree $(pgrep -P "$p" 2>/dev/null)
    done
}
declare -A born=()
safe=()
for p in $(tree "$@" | sort -un); do
    s=$(started "$p") || continue
    [[ -n "$s" ]] || continue
    born[$p]=$s
    safe+=("$p")
done
(( ${#safe[@]} > 0 )) || exit 0

# Still running, and still the same process
alive() {
    local p
    for p in "${safe[@]}"; do [[ "$(started "$p")" == "${born[$p]}" ]] && echo "$p"; done
}
# A window that still belongs to these processes? When that can't be told
# (hyprctl or jq missing or failing), say yes: ending an app that's asking
# "Save changes?" loses work
shown() {
    local pids out rc
    command -v jq >/dev/null 2>&1 || return 0
    out=$(timeout 3 hyprctl -j clients 2>/dev/null) || return 0
    [[ -n "$out" ]] || return 0
    pids=$(IFS=,; echo "${safe[*]}")
    # (Webex minimizes itself when its window is closed: that one, out of
    # sight, asks nothing, nor does any other that did the same since Quit was
    # pressed (--was). One you had minimized before might: left to you)
    jq -e --arg p "$pids" --arg was "$was" '($p | split(",") | map(tonumber)) as $ps | ($was | split(",")) as $w
        | any(.[]; .pid as $x | .address as $a | ($ps | index($x)) and (((((.class // "") | ascii_downcase) == "webex" or ($w | index($a))) and .workspace.name == "special:minimized") | not))' >/dev/null 2>&1 <<<"$out"
    rc=$?
    (( rc == 1 )) && return 1 # (jq -e: 1 is a clear "no")
    return 0
}
signal() { # SIG — only the ones that are still the same processes
    local left
    mapfile -t left < <(alive)
    (( ${#left[@]} > 0 )) && kill "-$1" "${left[@]}" 2>/dev/null
}

gone() { [[ -z "$(alive)" ]]; }
ends_within() { # SECONDS
    local _
    for _ in $(seq $(( $1 * 4 ))); do
        gone && return 0
        sleep 0.25
    done
    gone
}

# Waiting for an answer: $XDG_RUNTIME_DIR/tessera-quit/<pid> holds this
# script's pid meanwhile, and the menus have Force quit beside Quit
# (quit.rs `waiting`). A Quit pressed again takes over from the one before
marks="${XDG_RUNTIME_DIR:-}/tessera-quit"
note=""
said=""
note_close() {
    local id
    [[ -n "$said" ]] || return 0
    id=$(head -n1 "$said" 2>/dev/null)
    [[ "$id" =~ ^[0-9]+$ ]] && timeout 2 busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications CloseNotification u "$id" >/dev/null 2>&1
    [[ -n "$note" ]] && kill "$note" 2>/dev/null
    rm -f -- "$said"
    said="" note=""
}
unmark() {
    local p
    note_close
    [[ -n "$name" && -n "${XDG_RUNTIME_DIR:-}" ]] || return 0
    for p in "${asked[@]}"; do
        [[ "$(cat "$marks/$p" 2>/dev/null)" == "$$" ]] && rm -f -- "$marks/$p"
    done
}
asked=()
for p in "$@"; do [[ "$p" =~ ^[0-9]+$ ]] && asked+=("$p"); done
take_over() {
    local p old
    [[ -n "${XDG_RUNTIME_DIR:-}" ]] || return 0
    for p in "${asked[@]}"; do
        old=$(cat "$marks/$p" 2>/dev/null) || continue
        [[ "$old" =~ ^[0-9]+$ && "$old" != "$$" ]] || continue
        tr '\0' ' ' <"/proc/$old/cmdline" 2>/dev/null | grep -q 'quit-app\.sh' && kill "$old" 2>/dev/null
    done
}

end_now() { # what's left, whatever it shows
    signal TERM
    ends_within 3 && exit 0
    signal KILL
    exit 0
}

# Nothing of it in sight: its processes are asked to end, then ended
end_hidden() {
    signal TERM
    ends_within 5 && exit 0
    # (checked again just before)
    shown || { signal KILL; exit 0; }
}

# Its windows are all minimized, from before Quit: a question in one is out
# of your sight, and one that minimizes itself on close can't be told from it.
# So they come back onto the space you're on (all: the question may be any of
# them) and the first, the app's oldest, is closed once more: it puts itself
# away again (then it's ended), or you see what it asks
bring_back() {
    local out pids here a w all
    [[ -n "$name" && -z "$back" ]] || return 1
    back=1
    out=$(timeout 3 hyprctl -j clients 2>/dev/null) || return 1
    pids=$(IFS=,; echo "${safe[*]}")
    all=$(jq -r --arg p "$pids" '($p | split(",") | map(tonumber)) as $ps | [.[] | select(.pid as $x | $ps | index($x))]
        | if length > 0 and all(.[]; .workspace.name == "special:minimized") then .[].address else empty end' 2>/dev/null <<<"$out")
    a=$(head -n1 <<<"$all")
    here=$(timeout 3 hyprctl -j activeworkspace 2>/dev/null | jq -r '.id' 2>/dev/null)
    [[ "$a" =~ ^0x[0-9a-f]+$ && "$here" =~ ^-?[0-9]+$ ]] || return 1
    for w in $all; do
        [[ "$w" =~ ^0x[0-9a-f]+$ ]] || continue
        timeout 3 hyprctl eval "hl.dispatch(hl.dsp.window.move({ workspace = $here, follow = true, window = \"address:$w\" }))" >/dev/null 2>&1
    done
    sleep 0.4
    # (only once it's really back: else one that never moved looks put away)
    timeout 3 hyprctl -j clients 2>/dev/null | jq -e --arg a "$a" 'any(.[]; .address == $a and .workspace.name != "special:minimized")' >/dev/null 2>&1 || return 1
    was="$was,$a"
    timeout 3 hyprctl eval "hl.dispatch(hl.dsp.window.close({ window = \"address:$a\" }))" >/dev/null 2>&1
    ends_within 2 && exit 0
    return 0
}

# A window is still up: a question for you ("Save changes?"), or a window
# that won't close; from here the two look the same. So you're asked
offer_force() {
    local p i put=0
    [[ -n "$name" ]] || exit 0
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]] && mkdir -p "$marks" 2>/dev/null; then
        for p in "${asked[@]}"; do echo "$$" >"$marks/$p"; done
    fi
    if command -v notify-send >/dev/null 2>&1 && said=$(mktemp "${XDG_RUNTIME_DIR:-/tmp}/tessera-quit.XXXXXX"); then
        notify-send -a Tessera -i "$icon" -p -w -A "force=Force quit" "$name is still open" \
            "It may be asking you something. Force quit ends it anyway: work that isn't saved in it is lost." >"$said" 2>/dev/null &
        note=$!
    fi
    for (( i = 0; i < 240; i++ )); do
        gone && exit 0
        # (the first line is the alert's id, the next the button)
        if [[ -n "$said" ]] && sed -n '2,$p' "$said" 2>/dev/null | grep -qx force; then
            end_now
        fi
        # (you answered, and it put itself away: its window gone 3 s)
        if (( i % 4 == 3 )); then
            if shown; then put=0; else put=$(( put + 1 )); fi
            (( put >= 2 )) && { note_close; return 0; }
        fi
        sleep 0.5
    done
    exit 0
}

[[ -n "$name" || $force == 1 ]] && take_over
(( force )) && end_now
trap unmark EXIT
trap 'exit 0' TERM INT

# 1. Closing the windows may be enough
ends_within "$patience" && exit 0
while :; do
    # 2. A window is still up
    if shown; then
        bring_back && ! shown || offer_force
    fi
    # 3. None is: it hides in the menu bar or the background
    end_hidden
    # (a window came up meanwhile: a question after all)
    [[ -n "$name" ]] || exit 0
done
