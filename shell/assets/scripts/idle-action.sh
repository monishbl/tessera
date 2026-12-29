#!/usr/bin/env bash
# One idle step from hypridle (start-idle.sh writes the listeners from
# Settings → Battery & Power): the step only happens on the power source it
# was set for, so the charger's and the battery's timers can differ while
# hypridle has one list.
#   idle-action.sh <ac|battery|any> <dim|undim|lock|off|on|sleep>
#   idle-action.sh before-sleep | after-sleep     (lock; screen on after the wake)
# The lock command and the grace come from the files start-idle.sh writes
# next to its hypridle config ($TESSERA_IDLE_DIR).
set -uo pipefail
dir=${TESSERA_IDLE_DIR:-}

# On the charger? A computer with no mains supply at all (a desktop) counts
# as on the charger. A laptop charged over USB-C may show only USB supplies
# and a battery: then a USB supply online, or a battery not discharging,
# counts as the charger.
on_ac() {
    local root=${TESSERA_POWER_SUPPLY_DIR:-/sys/class/power_supply}
    local seen=0 usb=0 battery=0 discharging=0 f type
    for f in "$root"/*; do
        type=$(cat "$f/type" 2>/dev/null)
        [[ $(cat "$f/scope" 2>/dev/null) == Device ]] && continue  # (a mouse's or headset's)
        case "$type" in
            Mains)
                seen=1
                [[ $(cat "$f/online" 2>/dev/null) == 1 ]] && return 0 ;;
            USB*)
                [[ $(cat "$f/online" 2>/dev/null) == 1 ]] && usb=1 ;;
            Battery)
                battery=1
                [[ $(cat "$f/status" 2>/dev/null) == Discharging ]] && discharging=1 ;;
        esac
    done
    # (USB first: with a barrel plug and USB-C both, the plug's own supply
    # stays offline while it charges over USB-C, and the battery's shorter
    # timers ran on the charger; as power_supply.rs has it. 29 Dec)
    [[ $usb == 1 ]] && return 0
    [[ $seen == 1 ]] && return 1
    [[ $battery == 0 || $discharging == 0 ]]
}
# The lock, through the shell. When no shell answers (crashed, restarting
# after an update, hung; audit #60) the mark a shell started again while
# locked finds is set, so keep-shell starts one at once and it starts
# locked; the shell is asked again for a while, then hyprlock locks, if it's
# installed. Exit 3 from the lock command: the shell answered but has no such
# command (a typo or a renamed verb in it; shell-ipc.sh has said so in a
# notification). Asking again can't help: no mark, no retries, straight to
# hyprlock (audit #563).
#   lock         the idle lock: asks for 8 s with no shell, up to 25 s with one
#   lock sleep   before a sleep, which logind holds up for 5 s at most
#                (InhibitDelayMaxSec): 1.5 s with no shell, else until 2 s
#                before that limit. 1 when nothing locked it.
# hyprlock and a shell's lock (24 Dec, from Hyprland 0.57's SessionLockManager):
# - hyprlock never starts while Hyprland says the session is locked and a
#   shell runs (its lock), nor when Hyprland says nothing and a shell runs.
# - A shell that locks while hyprlock shows (it started, or hangs no more)
#   takes the session over (misc:allow_session_lock_restore, look.lua): its
#   own password field shows and opens it. hyprlock stays behind, unseen.
# - A lock asked for before the first one has drawn on every screen (5 s at
#   most) is ignored by Hyprland: the first one shows, and its password
#   opens the session. If hyprlock was first, that shell goes on believing
#   it is locked: its next idle locks do nothing until it starts again.
# - hyprlock dying leaves the session locked with nothing to type into: it is
#   started once more, unless a shell has had the time to take over.
# Not covered, it can sleep unlocked: no hyprlock (or one that won't start)
# and no shell that locks in time (it's asked on after the wake); a shell
# that hangs while Hyprland doesn't answer either; a computer so busy that
# hyprlock needs over 1 to 2 s to come up.
now_ms() {
    local t=${EPOCHREALTIME/[.,]/}
    echo $((t / 1000))
}
# How long to ask a shell before a sleep: logind's limit less 2 s (ms)
sleep_patience() {
    local d
    d=$(timeout 0.5 busctl --system get-property org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager InhibitDelayMaxUSec 2>/dev/null)
    d=${d#t }
    [[ $d =~ ^[0-9]+$ ]] || d=5000000
    (( ${#d} > 8 )) && d=10000000 # (or "infinity", past what bash counts)
    d=$((d / 1000 - 2000))
    echo $((d < 500 ? 500 : d > 8000 ? 8000 : d))
}
lock() {
    [[ -n $dir && -r $dir/lock-command ]] || return 0
    local cmd sig mark="" i=0 rc left most=25000 alone=8000 start
    start=$(now_ms)
    cmd=$(cat "$dir/lock-command")
    if [[ ${1:-} == sleep ]]; then
        most=$(sleep_patience) alone=1500
        (( alone > most )) && alone=$most
    fi
    while :; do
        left=$alone
        shell_here && left=$most
        left=$((start + left - $(now_ms)))
        # (always asked once; the counts: the idle lock's 8 s and 20 s of rests)
        if (( i > 0 )); then
            (( left <= 0 || i > 40 )) && break
            [[ ${1:-} != sleep ]] && (( i > 16 )) && ! shell_here && break
        fi
        # (at most 5 s an ask: a hung shell holds each one for 15)
        left=$((left < 300 ? 300 : left > 5000 ? 5000 : left))
        timeout "$((left / 1000)).$(printf %03d $((left % 1000)))" sh -c "$cmd" 2>/dev/null && return 0
        rc=$?
        [[ $rc == 3 ]] && break
        if (( i == 0 )); then
            sig=${HYPRLAND_INSTANCE_SIGNATURE:-}
            if [[ -n $sig ]]; then
                mark="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/tessera-locked-$sig"
                : >"$mark" 2>/dev/null
            fi
        fi
        i=$((i + 1))
        sleep 0.5
    done
    hyprlock_over "$rc" "$mark" "${1:-}"
}
# hyprlock, when it may (above). 0: something locks it
hyprlock_over() (
    rc=$1 mark=$2
    # (one at a time: the idle lock and the one before sleep can both be here)
    [[ -d $dir ]] && exec 8>"$dir/locking" && flock -w 0.5 8
    locked=$(timeout 1 hyprctl locked 2>/dev/null)
    if shell_here; then
        [[ $locked == true ]] && exit 0
        if [[ $locked != false && $rc != 3 ]]; then
            # (nobody knows: before a sleep it's asked on)
            [[ $3 == sleep ]] && exit 1
            exit 0
        fi
    fi
    # (a hyprlock without a lock is a leftover a shell took over from)
    if pgrep -x hyprlock >/dev/null && [[ $locked != false ]]; then
        exit 0
    fi
    if ! command -v hyprlock >/dev/null; then
        echo "idle-action.sh: no shell answered the lock, and hyprlock isn't installed" >&2
        exit 1
    fi
    (
        for _ in 1 2; do
            t=$SECONDS
            if hyprlock --immediate >/dev/null 2>&1; then
                # Unlocked there: the next shell mustn't lock again for this
                # mark. Not when a shell runs: the mark is that shell's.
                [[ -n $mark ]] && ! shell_here && rm -f "$mark"
                exit 0
            fi
            [[ $(timeout 1 hyprctl locked 2>/dev/null) == true ]] || exit 1
            shell_here && (( SECONDS - t > 6 )) && exit 1
        done
        exit 1
    ) 8>&- &
    sleep 1
    kill -0 $! 2>/dev/null || wait $! || {
        echo "idle-action.sh: no shell answered the lock, and hyprlock didn't start" >&2
        exit 1
    }
)
# A Tessera shell of this session, running or being started (as keep-shell.sh
# counts them)
shell_here() {
    local p sig=${HYPRLAND_INSTANCE_SIGNATURE:-}
    [[ -n $sig ]] || return 1
    for p in $(pgrep -x tessera-shell; pgrep -x qs; pgrep -x quickshell; pgrep -x tessera-ui; pgrep -f 'scripts/launch-shell\.sh'); do
        { tr '\0' '\n' <"/proc/$p/environ"; } 2>/dev/null | grep -qx "HYPRLAND_INSTANCE_SIGNATURE=$sig" || continue
        tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null | grep -qE -e '--standalone|launch-shell\.sh|tessera-shell|qs .*tessera|quickshell .*tessera' && return 0
    done
    return 1
}

# Every screen on, but a laptop's own that was dark before the screens went
# off, while its lid is shut (docked: the shell turned it off as the lid
# closed, and every wake lit it under the lid; 24 Dec). Opening the lid
# lights it (Power). In any doubt: all of them.
lid_shut() {
    local s
    s=$(cat "${TESSERA_LID_DIR:-/proc/acpi/button/lid}"/*/state 2>/dev/null)
    [[ -n $s ]] || s=$(timeout 2 busctl --system get-property org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager LidClosed 2>/dev/null)
    [[ $s == *closed* || $s == *true* ]]
}
own_screen_dark() {
    timeout 2 hyprctl monitors 2>/dev/null | awk '/^Monitor /{n=$2} /dpmsStatus: 0/ && n ~ /^(eDP|LVDS|DSI)/ {print n}'
}
# The built-in screen's backlight, as the shell picks it (core's
# brightness.rs find_in): not one whose connector is off, and the finest of
# the rest. brightnessctl's own pick is the first it finds: the panel's dark
# twin on a laptop with two graphics cards, or, without a backlight, a
# keyboard's light. Nothing: this computer has none
own_backlight() {
    local d max off best="" most=0 best_off=1
    for d in "${TESSERA_SYSFS:-/sys}"/class/backlight/*; do
        max=$(cat "$d/max_brightness" 2>/dev/null)
        [[ $max =~ ^[0-9]+$ ]] && (( max > 0 )) || continue
        off=0
        [[ "$(cat "$d/device/enabled" 2>/dev/null)" == disabled ]] && off=1
        if (( off < best_off || (off == best_off && max >= most) )); then best=${d##*/} most=$max best_off=$off; fi
    done
    [[ -n $best ]] && printf '%s\n' "$best"
}
screens_on() {
    local keep="" name lit=0 note="${dir:+$dir/lid-dark}"
    if lid_shut; then
        if [[ -n $note && -f $note ]]; then keep=$(cat "$note"); else keep=$(own_screen_dark); fi
    fi
    [[ -n $note ]] && rm -f "$note"
    if [[ -n $keep ]]; then
        for name in $(timeout 2 hyprctl monitors 2>/dev/null | awk '/^Monitor /{print $2}'); do
            grep -qxF -- "$name" <<<"$keep" && continue
            hyprctl dispatch "hl.dsp.dpms({ action = \"enable\", monitor = \"$name\" })" >/dev/null 2>&1 && lit=1
        done
        [[ $lit == 1 ]] && return 0
    fi
    hyprctl dispatch 'hl.dsp.dpms({ action = "enable" })' >/dev/null 2>&1
}

case "${1:-}" in
    before-sleep)
        # Always locked before it sleeps (audit #97: a grace that waited for
        # the wake showed the desktop unlocked until the lock came)
        # (not locked inside logind's limit: asked on, so it locks after the wake)
        lock sleep || lock
        exit 0 ;;
    after-sleep)
        screens_on
        exit 0 ;;
esac

source=${1:-any} action=${2:-}
case "$source" in
    ac) on_ac || exit 0 ;;
    battery) on_ac && exit 0 ;;
esac
# What dim set, when it dimmed (undim puts the brightness back only then: a
# screen already at a tenth or less was left alone, and brightnessctl's saved
# level is still an older dim's)
# (never a fixed name under /tmp: no private runtime folder, no note, and
# undim then leaves the brightness alone)
dimmed="${dir:+$dir/dimmed}"
if [[ -z $dimmed ]]; then
    rt=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    [[ -d $rt && -O $rt && ! -L $rt ]] && dimmed="$rt/tessera-idle-dimmed"
fi
# Other displays, through the shell (it has their brightness, over DDC/CI;
# 24 Dec: only a laptop's own screen dimmed). The Rust shell's own socket, not
# shell-ipc.sh, which tells you about a command an older shell doesn't know.
# It puts them back by itself if undim never comes (brightness.rs IdleDim)
other_screens() {
    local ui
    [[ -S "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/tessera/ipc.sock" ]] || return 0
    for ui in "${TESSERA_UI:-}" "${XDG_DATA_HOME:-$HOME/.local/share}/tessera/bin/tessera-ui" "$(command -v tessera-ui 2>/dev/null)"; do
        [[ -n $ui && -x $ui ]] || continue
        timeout 5 "$ui" ipc call brightness "$1" >/dev/null 2>&1
        return 0
    done
}
case "$action" in
    dim)
        other_screens dim &
        # Down to a tenth (never brighter), remembered so undim puts it back
        light=$(own_backlight)
        if [[ -n $dimmed && -n $light ]] && command -v brightnessctl >/dev/null; then
            cur=$(brightnessctl -d "$light" get 2>/dev/null) max=$(brightnessctl -d "$light" max 2>/dev/null)
            if [[ $cur =~ ^[0-9]+$ && $max =~ ^[0-9]+$ ]] && (( cur > max / 10 )) && brightnessctl -d "$light" -q -s set "$((max / 10))"; then
                [[ -n $dimmed ]] && echo "$((max / 10))" >"$dimmed" 2>/dev/null
            fi
        fi ;;
    undim)
        other_screens undim &
        # (only after a dim of ours, and not when you changed the brightness
        # meanwhile: yours stays)
        if [[ -n $dimmed && -f $dimmed ]]; then
            was=$(cat "$dimmed" 2>/dev/null)
            rm -f "$dimmed"
            light=$(own_backlight)
            if [[ -n $light ]] && command -v brightnessctl >/dev/null && [[ "$(brightnessctl -d "$light" get 2>/dev/null)" == "$was" ]]; then
                brightnessctl -d "$light" -q -r
            fi
        fi ;;
    lock) lock ;;
    off)
        # (which of a laptop's own screens is dark already: screens_on)
        [[ -n $dir && ! -f $dir/lid-dark ]] && own_screen_dark >"$dir/lid-dark" 2>/dev/null
        hyprctl dispatch 'hl.dsp.dpms({ action = "disable" })' >/dev/null 2>&1 ;;
    on) screens_on ;;
    sleep) systemctl suspend ;;
esac
exit 0
