#!/usr/bin/env bash
# record-offers.sh: "What Tessera offers"' clips (the welcome's step 4,
# native/tessera-ui/surfaces/welcome/src/clip.rs), recorded from the real
# shell (tessera-ui, standalone) in a hidden sandbox arena, never your
# screen, with demo data only (site/tools/arena.sh), the way the website's
# clips are made (site/film/tessera/capture): the test screen at 2x, each
# take only the part of the screen its feature is in (16:9), made into a
# 1280 x 720 H.264 clip that loops softly (its last half second fades into
# its first). The website's own clips are used where they still show the
# shell as it is (Circle to Search: site/public/media/clips/new-circle.mp4).
#
#   shell/assets/onboarding/<glass|material|shared>/<offer>.mp4
#
#   TESSERA_ARENA=37 tools/record-offers.sh <tessera-ui binary> [glass|material|both] [offer…]
#
# The raw takes stay in $OUT (default ~/tessera-verify/offers-raw).
# Needs ffmpeg and the arena's wf-recorder.
set -uo pipefail
BIN=$(realpath "$1"); LOOKS=${2:-both}; shift $(( $# >= 2 ? 2 : 1 ))
ONLY=("$@")
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export TESSERA_ARENA=${TESSERA_ARENA:-37}
OUT=${OUT:-$HOME/tessera-verify/offers-raw}
DEST="$ROOT/shell/assets/onboarding"
LEAD=0.4 FADE=0.5
A() { "$ROOT/site/tools/arena.sh" "$BIN" "$OUT" "$@"; }
mkdir -p "$OUT" "$DEST/glass" "$DEST/material" "$DEST/shared"
want() { [[ ${#ONLY[@]} -eq 0 ]] || [[ " ${ONLY[*]} " == *" $1 "* ]]; }
WALL="$ROOT/site/film/hero/assets/leaves.jpg"
NOSETTINGS="hyprctl dispatch 'hl.dsp.window.close({ window = \"title:^Tessera Settings\$\" })' >/dev/null 2>&1"
CAL='kitty -o confirm_os_window_close=0 -o font_size=22 sh -c "clear; cal -3; sleep 14" >/dev/null 2>&1 &'

# (a setting changed live, as Settings does: the arena's own settings file,
# which the sandbox sees at the same path; a value that isn't JSON is a word)
CFGFILE="$ROOT/.sandbox/arena-$TESSERA_ARENA/home/.config/tessera/config.json"
cat >"$OUT/set.py" <<'PY'
import json, sys
p, key, raw = sys.argv[1:4]
try:
    v = json.loads(raw)
except ValueError:
    v = raw
c = json.load(open(p))
d = c
ks = key.split(".")
for k in ks[:-1]:
    d = d.setdefault(k, {})
d[ks[-1]] = v
json.dump(c, open(p, "w"), indent=2)
PY
SET="python3 -I $OUT/set.py $CFGFILE"
# (a shortcut as its Hyprland bind runs it: the shell's global shortcut)
cat >"$OUT/global.sh" <<'SH'
hyprctl dispatch "hl.dsp.global(\"tessera:$1\")" >/dev/null 2>&1
SH

# take NAME "x,y wxh" SECONDS SETUP BODY: SETUP runs before the recording
# starts (the feature opened and settled), BODY while it records; the clip is
# SECONDS long (wf-recorder writes frames only when something changes: a
# still end is held, not lost); the shell put back after
take() {
    want "$1" || return 0
    A sh "$4" wait 1.2 >/dev/null
    A rec "$L-$1" "$2" "$LEAD" 0.4 "$5" ipc "panels close" wait 1 >/dev/null
    echo "$3" >"$OUT/$L-$1.len"
    echo "took $L-$1"
}

record_look() {
    L=$1
    A up "$L" "$WALL" 2 dark cfg tour.done true cfg island.enabled true cfg island.hotTemp 200 cfg menubar.spacesShown '"open"' wait 2 P "move 3830 2150" >/dev/null
    take looks "400,225 1120x630" 7 'ipc panels settings appearance; sleep 1.6' \
        "sleep 0.8; for a in purple pink orange green blue; do $SET appearance.accent \$a; sleep 1.1; done; sleep 0.6"
    A sh "$NOSETTINGS" wait 1 >/dev/null
    take search "480,60 960x540" 5.5 'ipc panels open spotlight TESSERA-TEST; sleep 1' \
        'sleep 0.5; key -d 170 "12*7+5"; sleep 3.2'
    take assistant "400,40 1120x630" 6.5 'ipc assistant open centre; sleep 1.5' \
        'sleep 0.6; ipc assistant ask "Set a 10 minute timer" centre; sleep 5.2'
    A ipc "assistant close" ipc "timer stop" wait 1 >/dev/null
    # (the island pinned open: the song's three rows, its art, the playhead)
    take island "480,0 960x540" 6.5 'qa restore; qa streams; qa player dark; sleep 3; ipc island dismissNewest' \
        "sleep 0.6; $SET island.pinned true; sleep 5.5"
    A sh "$SET island.pinned false; qa restore" wait 1 >/dev/null
    # (dynamic spaces, as they're on by default: two windows on space 1,
    # Settings and a calendar in a terminal, never a prompt; the calendar
    # moved to the next space with the real shortcut's own action (its bind:
    # Super+Ctrl+Alt+2, tessera:space-move-2; past the end, the space is
    # made), then the Overview with both spaces)
    take windows "0,0 1920x1080" 7 "ipc panels settings appearance; sleep 1.2; $CAL sleep 1.6" \
        "sleep 0.8; bash $OUT/global.sh space-move-2; sleep 1.8; ipc panels open overview TESSERA-TEST; sleep 4.2"
    A sh "$NOSETTINGS" wait 8 >/dev/null
    take control "960,0 960x540" 5.5 'true' \
        'sleep 0.4; ipc panels open controlCenter TESSERA-TEST; sleep 5'
    # (Notification Center close up: its notes read at the size the welcome shows them)
    take notifications "960,0 960x540" 6 'for t in "Lunch at 1" "Your download is ready" "Maya shared a photo"; do notify-send -a Demo -- "$t" "Tap to open"; sleep 0.4; done; sleep 7' \
        'sleep 0.4; ipc panels open notificationCenter TESSERA-TEST; sleep 5.6'
    # What's new in 2026.12: hold to ask (Super and Space held: Search becomes
    # the assistant; real keys, vkbd), and the tour's guide lighting the keys
    take hold "400,40 1120x630" 6 'true' \
        'sleep 0.4; K down Alt_L down space; sleep 2.4; K up space up Alt_L; sleep 2.8'
    A ipc "assistant close" ipc "panels close" wait 1 >/dev/null
    take tour "480,0 960x540" 6 'ipc tour reset; sleep 0.5; ipc tour start; sleep 1.6; K tap Return; sleep 1.6' \
        'sleep 0.6; K down Alt_L; sleep 0.9; K down space; sleep 0.5; K up space up Alt_L; sleep 3.2'
    A ipc "tour escape" ipc "panels close" wait 1 >/dev/null
    # (the sidebar, for the tour's sidebar card: whole, the screen beside it)
    take sidebar "0,0 1920x1080" 5.5 'true' \
        'sleep 0.4; ipc panels open sidebar TESSERA-TEST; sleep 5'
    A key "-k Escape" wait 1 >/dev/null
    take privacy "400,225 1120x630" 5.5 'ipc panels settings ai; sleep 1.6' \
        'sleep 0.5; P move 1900 900 glide 1900 1300 1500; sleep 3.5'
    A sh "$NOSETTINGS" wait 1 down >/dev/null
}

# A take into its clip: from the lead on, 30 fps, 1280 x 720, the last half
# second faded into the first (a soft loop)
clip() { # mp4 out [seconds]
    local d
    d=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$1")
    d=$(python3 -c "print(round(max(1.0, ${3:-0} or ($d - $LEAD)), 3))")
    ffmpeg -v error -y -ss "$LEAD" -i "$1" -filter_complex \
        "[0:v]fps=30,scale=1280:720:flags=lanczos,format=yuv420p,tpad=stop_mode=clone:stop_duration=10,trim=0:$d,setpts=PTS-STARTPTS,split[a][b];[b]trim=0:$FADE,setpts=PTS-STARTPTS[h];[a][h]xfade=transition=fade:duration=$FADE:offset=$(python3 -c "print($d - $FADE)"),trim=start=$FADE,setpts=PTS-STARTPTS[v]" \
        -map "[v]" -an -c:v libx264 -preset slow -crf 22 -pix_fmt yuv420p -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -movflags +faststart "$2"
}

case $LOOKS in both) set -- glass material ;; *) set -- "$LOOKS" ;; esac
for look in "$@"; do record_look "$look"; done
for look in glass material; do
    for f in "$OUT/$look"-*.mp4; do
        [[ -f $f ]] || continue
        id=$(basename "$f" .mp4); id=${id#"$look"-}
        want "$id" || continue
        clip "$f" "$DEST/$look/$id.mp4" "$(cat "$OUT/$look-$id.len" 2>/dev/null || echo 0)"
        echo "$look/$id: $(ffprobe -v error -show_entries format=duration -of csv=p=0 "$DEST/$look/$id.mp4") s, $(du -k "$DEST/$look/$id.mp4" | cut -f1) KB"
    done
done
# the website's clip where it still shows the shell as it is
if want circle; then
    clip "$ROOT/site/public/media/clips/new-circle.mp4" "$DEST/shared/circle.mp4"
    echo "shared/circle: from the website's new-circle.mp4, $(du -k "$DEST/shared/circle.mp4" | cut -f1) KB"
fi
echo "all: $(du -ck "$DEST"/*/*.mp4 | tail -1 | cut -f1) KB"
