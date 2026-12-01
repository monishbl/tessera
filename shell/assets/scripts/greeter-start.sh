#!/usr/bin/env bash
# Starts the Tessera login screen in the greeter's compositor (hypr/greeter.lua
# runs it as greetd's "greeter" user, from ./install.sh --greeter's copy in
# /usr/share/tessera). Its look comes from greeter.json there (Settings → Lock
# Screen → Login screen writes it through tessera-root login-look): the style,
#   look   the look you last used: Glass (shell/) or Material (its root,
#          assembled here from shell/ and material/)
#   text   ly's: a box of fields in monospace, keyboard first
#   plain  black, your picture, the field and the fingerprint
# and the colours and clock that look needs, as a config.json of its own
# (the greeter can't read your home). A login screen that doesn't start
# (quits with an error within 10 s) gives way to the text one, so there's
# always a way in. Returns when the greeter quits (you logged in).
#   greeter-start.sh            (TESSERA_SHARE: another copy, for tests)
set -u
SHARE="${TESSERA_SHARE:-/usr/share/tessera}"
QS="${TESSERA_QS:-qs}"
# (NVIDIA drawing: Qt Quick on Vulkan, or the login screen is black; qt-gpu.sh)
# shellcheck source=qt-gpu.sh
if source "$SHARE/shell/assets/scripts/qt-gpu.sh" 2>/dev/null || source "$(dirname -- "${BASH_SOURCE[0]}")/qt-gpu.sh" 2>/dev/null; then
    qt_gpu_env
fi
T="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/tessera-greeter.XXXXXX")" || T=""
[[ -n $T ]] && trap 'rm -rf "$T"' EXIT

# The look, and a config.json for it (unknown or missing: the text one)
read -r STYLE LOOK CLOCK24 < <(python3 -I - "$SHARE/greeter.json" "${T:-/nonexistent}" "$SHARE/wallpaper.jpg" <<'PY' 2>/dev/null || echo "text glass 0"
import json, os, sys
src, out, wall = sys.argv[1:]
try:
    g = json.load(open(src))
except (OSError, ValueError):
    g = {}
style = g.get("style") if g.get("style") in ("look", "text", "plain") else "look"
look = g.get("look") if g.get("look") in ("glass", "material") else "glass"
config = {
    "appearance": {**{k: v for k, v in (("look", look), ("mode", g.get("mode")), ("materialSeed", g.get("seed")), ("materialStyle", g.get("materialStyle"))) if isinstance(v, str)}, **({"clock24": g["clock24"]} if isinstance(g.get("clock24"), bool) else {})},
    "lock": {k: g[k] for k in ("clockFace", "clockWeight", "clockWidth", "clockRound") if k in g},
    "wallpaper": {"path": wall},
    # (the on-screen keyboard's button beside the field: Settings →
    # Accessibility; none: the login screen's default, touch screens only)
    "keyboard": {"oskButton": g["oskButton"]} if g.get("oskButton") in ("always", "touch", "off") else {},
}
if os.path.isdir(out):
    os.makedirs(os.path.join(out, "config", "tessera"), exist_ok=True)
    with open(os.path.join(out, "config", "tessera", "config.json"), "w") as f:
        json.dump(config, f)
print(style, look, "1" if g.get("clock24") is True else "0")
PY
)

# Which folder runs it
ROOT="$SHARE/shell"
if [[ $STYLE == look && $LOOK == material && -f "$SHARE/material/shell.qml" && -n $T ]]; then
    ROOT=$(python3 -I "$SHARE/shell/assets/scripts/material-root.py" "$SHARE/shell" "$SHARE/material" "$T/material-shell" 2>/dev/null) || ROOT="$SHARE/shell"
fi

# The system's language (/etc/locale.conf: LANG, LC_TIME) for the clock's
# day and month names, when greetd gave the greeter none. Only plain
# locale names are taken; nothing in the file is run
LOCALE_CONF="${TESSERA_LOCALE_CONF:-/etc/locale.conf}"
lang_env() {
    [[ -n ${LC_ALL:-}${LC_TIME:-}${LANG:-} ]] && return 0
    [[ -r $LOCALE_CONF ]] || return 0
    local k v
    while IFS='=' read -r k v || [[ -n $k ]]; do
        v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
        if [[ ($k == LANG || $k == LC_TIME) && $v =~ ^[A-Za-z0-9_.@-]+$ ]]; then
            printf '%s=%s\0' "$k" "$v"
        fi
    done <"$LOCALE_CONF"
    return 0
}
genv() { # style
    # (TESSERA_ROOT: this copy, for the icon and text fonts; without it the
    # Rust login screen looked in the folder it was built in, 20 Nov)
    local env=(TESSERA_ROOT="$SHARE" TESSERA_GREETER_STYLE="$1" TESSERA_GREETER_WALLPAPER="$SHARE/wallpaper.jpg" TESSERA_GREETER_CLOCK24="${CLOCK24:-0}")
    [[ -n $T ]] && env+=(XDG_CONFIG_HOME="$T/config" XDG_CACHE_HOME="$T/cache")
    printf '%s\0' "${env[@]}"
    lang_env
}
run() { # style, root: the QML login screen
    local env
    mapfile -d '' env < <(genv "$1")
    env "${env[@]}" "$QS" -p "$2/greeter.qml"
}
# It showed: this boot's id in SEEN once a login screen has been up 10 s or
# someone logged in through it (tessera-root login-check reads it after a
# switch from another login screen, which comes back without it). SEEN's
# folder is the greeter user's own; nothing is written without it.
SEEN="${TESSERA_GREETER_SEEN:-/var/lib/tessera/greeter/seen}"
SEEN_PID=""
seen() { [[ -d ${SEEN%/*} && -w ${SEEN%/*} ]] && cat /proc/sys/kernel/random/boot_id >"$SEEN" 2>/dev/null; return 0; }
seen_later() { ( sleep "${TESSERA_GREETER_SEEN_AFTER:-10}" && seen ) </dev/null >/dev/null 2>&1 & SEEN_PID=$!; }
seen_cancel() { [[ -n $SEEN_PID ]] && kill "$SEEN_PID" 2>/dev/null; SEEN_PID=""; return 0; }

# The login screen in Rust (tessera-ui --greeter), when install.sh copied
# tessera-ui here (TESSERA_GREETER_UI: another one, for tests)
UI="${TESSERA_GREETER_UI:-$SHARE/bin/tessera-ui}"
run_rust() { # style
    local env
    mapfile -d '' env < <(genv "$1")
    env "${env[@]}" "$UI" --greeter --style "$1" --look "$LOOK"
}
done_with() { # exit code
    seen_cancel
    [[ $1 == 0 ]] && seen
    # (how it ended, for greeter-session.sh: 0, someone logged in; anything
    # else twice in a row, and greetd's text login takes over)
    [[ -n ${TESSERA_GREETER_RESULT:-} ]] && printf '%s\n' "$1" >"$TESSERA_GREETER_RESULT" 2>/dev/null
    exit "$1"
}
start=$SECONDS
if [[ -x $UI ]]; then
    seen_later
    run_rust "$STYLE"
    code=$?
    # (one that quits with an error at once gives way to the QML one)
    [[ $code == 0 || $((SECONDS - start)) -ge 10 ]] && done_with "$code"
    seen_cancel
    echo "greeter-start: the Rust login screen quit ($code); the QML one instead" >&2
    start=$SECONDS
fi
seen_later
run "$STYLE" "$ROOT"
code=$?
if [[ $code != 0 && $STYLE != text && $((SECONDS - start)) -lt 10 ]]; then
    seen_cancel
    echo "greeter-start: the $STYLE login screen quit ($code); the text one instead" >&2
    seen_later
    run text "$SHARE/shell"
    code=$?
fi
done_with "$code"
