#!/usr/bin/env bash
# Fixtures for tools/visual-scenes.txt: states the scenes need that no IPC
# gives (a music player, app audio streams, notifications, windows, a local
# web page, the canned AI model, settings changed for one scene). Runs INSIDE
# a sandbox arena (visual-compare.sh's inbox / ./dev.sh run), never on your
# session: it refuses without an arena's runtime folder.
#   qa.sh cfg KEY=JSON…     set config keys (dotted) for this scene
#   qa.sh restore           the config as it was, the helpers stopped
#   qa.sh player | streams | notes | windows [n] | serve | ai | shotfile
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
[[ ${XDG_RUNTIME_DIR:-} == /tmp/tessera-rt* ]] || { echo "qa.sh: only inside a sandbox arena" >&2; exit 2; }
CFG="$HOME/.config/tessera/config.json"
KEEP="$XDG_RUNTIME_DIR/qa-config.json"
PIDS="$XDG_RUNTIME_DIR/qa-pids"
WEB_PORT=47392 AI_PORT=47391
bg() { setsid "$@" </dev/null >/dev/null 2>&1 & echo $! >>"$PIDS"; }
case "${1:-}" in
    cfg)
        shift
        [[ -f $KEEP ]] || cp "$CFG" "$KEEP"
        python3 -I "$HERE/cfg.py" "$CFG" "$@"
        ;;
    restore)
        if [[ -f $PIDS ]]; then
            for p in $(cat "$PIDS"); do
                # (only our own helpers: this arena's runtime folder in their environment)
                if grep -qzx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" "/proc/$p/environ" 2>/dev/null; then
                    kill -- -"$p" 2>/dev/null || kill "$p" 2>/dev/null
                fi
            done
            rm -f "$PIDS"
        fi
        if [[ -f $KEEP ]]; then cp "$KEEP" "$CFG.qa-tmp" && mv "$CFG.qa-tmp" "$CFG"; rm -f "$KEEP"; fi
        # (live activities a scene started: the timers, dictation, the digest)
        if [[ -f $XDG_RUNTIME_DIR/qa-live ]]; then
            ipc=("$ROOT/shell/assets/scripts/shell-ipc.sh" call)
            for c in "timer reset" "timer stopwatchReset" "dictation cancel" "digest close" "recorder discard"; do
                # shellcheck disable=SC2086
                QS=qs "${ipc[@]}" $c >/dev/null 2>&1
            done
            rm -f "$XDG_RUNTIME_DIR/qa-live"
        fi
        ;;
    live)
        # (the scene starts live activities: restore ends them)
        : >"$XDG_RUNTIME_DIR/qa-live" ;;
    run)
        shift; bg "$@" ;;
    player)
        # (qa.sh player [dark|bright|FILE]: with cover art; dark and bright
        # are made here, a bright one to check the text over it reads)
        art=""
        case "${2:-}" in
            dark|bright)
                art="$XDG_RUNTIME_DIR/qa-cover-$2.png"
                if [[ ! -s $art ]]; then
                    if [[ $2 == dark ]]; then c="c0=0x14122b:c1=0x3a1c5c:c2=0x0b3954:c3=0x1f0f1a"; else c="c0=0xfffdf0:c1=0xffe066:c2=0x9be7ff:c3=0xffffff"; fi
                    ffmpeg -loglevel quiet -y -f lavfi -i "gradients=s=640x640:$c:n=4:seed=7:type=radial:speed=0" -frames:v 1 "$art"
                fi
                art="file://$art" ;;
            "") ;;
            *) art="file://$(realpath "$2")" ;;
        esac
        bg env FAKEPLAYER_IDENTITY=Music python3 "$ROOT/sandbox/tools/fakeplayer.py" $art ;;
    streams)
        # (two apps playing quiet tones into the arena's silent sink)
        t="$XDG_RUNTIME_DIR/qa-tone.wav"
        [[ -s $t ]] || ffmpeg -loglevel quiet -f lavfi -i "sine=frequency=220:duration=600" -af volume=0.05 "$t"
        bg pw-play -P '{ application.name = "Music" media.name = "Midnight City" }' "$t"
        bg pw-play -P '{ application.name = "Firefox" media.name = "Video" }' "$t"
        ;;
    notes)
        notify-send -a Messages -i mail-message-new "Maya" "Lunch at 1 still works for you?"
        notify-send -a Messages "Maya" "I booked the table by the window."
        notify-send -a Parcel "Your order is on its way" "Your earbuds ship today and arrive on Thursday."
        notify-send -a Calendar "Design review in 10 minutes" "Room 4 · with Sam and Priya"
        ;;
    windows)
        for i in $(seq "${2:-2}"); do bg kitty --title "Notes $i" sh -c 'printf "A window for the test\n"; sleep 600'; done ;;
    serve)
        bg python3 -m http.server --bind 127.0.0.1 --directory "$HERE/www" "$WEB_PORT" ;;
    ai)
        bg python3 "$ROOT/site/film/tessera/capture/seed/mock-ai.py" "$AI_PORT"
        [[ -f $KEEP ]] || cp "$CFG" "$KEEP"
        python3 -I "$HERE/cfg.py" "$CFG" --ai "$AI_PORT"
        ;;
    shotfile)
        # (a picture for the screenshot editor: a seed photo)
        cp "$ROOT/site/film/tessera/capture/seed/photos/tram-photo.jpg" "$XDG_RUNTIME_DIR/qa-shot.jpg" 2>/dev/null
        ffmpeg -loglevel quiet -y -i "$XDG_RUNTIME_DIR/qa-shot.jpg" -vf scale=1280:-1 "$XDG_RUNTIME_DIR/qa-shot.png"
        echo "$XDG_RUNTIME_DIR/qa-shot.png"
        ;;
    *) sed -n 2,9p "$0"; exit 2 ;;
esac
