#!/usr/bin/env bash
# record-offers.sh: "What Tessera offers"' clips (the welcome's step 4,
# native/tessera-ui/surfaces/welcome/src/scene.rs), recorded from the real
# shell (tessera-ui, standalone) in a hidden sandbox arena, never your
# screen, with demo data only (site/tools/arena.sh). Each clip is a few
# seconds of one feature in one look, silent, cut into a sheet of small
# frames (one JPEG Slint decodes once; the welcome plays its frames):
#
#   shell/assets/onboarding/<glass|material>/<offer>.jpg   the sheet
#   shell/assets/onboarding/offers.json                    how they're cut
#
#   TESSERA_ARENA=37 tools/record-offers.sh <tessera-ui binary> [glass|material|both] [offer…]
#
# The raw recordings stay in $OUT (default ~/tessera-verify/offers-raw) to
# look at. Needs ffmpeg and the arena's wf-recorder. Takes ~4 minutes a look.
set -uo pipefail
BIN=$(realpath "$1"); LOOKS=${2:-both}; shift $(( $# >= 2 ? 2 : 1 ))
ONLY=("$@")
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export TESSERA_ARENA=${TESSERA_ARENA:-37}
OUT=${OUT:-$HOME/tessera-verify/offers-raw}
DEST="$ROOT/shell/assets/onboarding"
FPS=8 FRAMES=36 COLS=6 W=400 H=225 LEAD=0.5
A() { "$ROOT/site/tools/arena.sh" "$BIN" "$OUT" "$@"; }
mkdir -p "$OUT" "$DEST/glass" "$DEST/material"
want() { [[ ${#ONLY[@]} -eq 0 ]] || [[ " ${ONLY[*]} " == *" $1 "* ]]; }
WALL="$ROOT/site/film/hero/assets/leaves.jpg"
LILY="$ROOT/site/film/tessera/capture/seed/photos/lily-photo.jpg"
# (the circle round the flower: capture.sh's path)
LILYPATH="move 1093 448 down glide 1065 433 70 glide 1033 422 62 glide 999 415 56 glide 964 410 49 glide 926 412 43 glide 890 420 39 glide 857 434 35 glide 827 450 33 glide 805 471 31 glide 791 494 30 glide 784 517 28 glide 781 541 28 glide 784 564 28 glide 797 586 28 glide 816 605 28 glide 841 622 28 glide 870 635 28 glide 905 641 28 glide 941 640 28 glide 976 636 28 glide 1010 629 29 glide 1042 617 30 glide 1068 601 32 glide 1091 582 34 glide 1110 562 37 glide 1121 539 41 glide 1122 515 46 glide 1114 493 52 glide 1101 472 60 glide 1082 454 68 glide 1056 440 77 up"

# One look's takes at 1x, each only the part of the screen its feature is
# in (16:9, so a frame of the sheet shows it large enough to read), the shell
# put back between
take() { # name "x,y wxh" body
    want "$1" || return 0
    A rec "$L-$1" "$2" "$LEAD" 0.6 "$3" ipc "panels close" wait 1.2 >/dev/null
    echo "took $L-$1"
}
# (Settings, opened by a take: closed again)
NOSETTINGS="hyprctl dispatch 'hl.dsp.window.close({ window = \"title:^Tessera Settings\$\" })' >/dev/null 2>&1"
# (windows to look at: a blank terminal each, which closes by itself, never a prompt)
BLANK='kitty -o confirm_os_window_close=0 sh -c "clear; sleep 6" >/dev/null 2>&1 &'


record_look() {
    L=$1
    A up "$L" "$WALL" 1 dark cfg tour.done true cfg island.enabled true wait 2 P "move 1915 1075" >/dev/null
    take looks "400,225 1120x630" 'ipc panels settings appearance; sleep 1.4; P move 900 420 glide 1040 420 900; sleep 1.2; P glide 1240 420 900; sleep 1.2'
    A sh "$NOSETTINGS" wait 1 >/dev/null
    take search "480,60 960x540" 'ipc panels open spotlight TESSERA-TEST; sleep 0.8; key -d 120 "12*7+5"; sleep 1.6; key -k BackSpace -k BackSpace -k BackSpace -k BackSpace -k BackSpace -k BackSpace; key -d 90 "weather"; sleep 1.4'
    take assistant "400,40 1120x630" 'ipc assistant open centre; sleep 3.6'
    A ipc "assistant close" wait 1 >/dev/null
    take island "560,0 800x450" 'ipc timer toggle; sleep 0.6; ipc island demo parts; sleep 1.4; P move 960 300 glide 960 14 400; sleep 2.4; P glide 1500 700 300'
    A ipc "timer toggle" wait 1 >/dev/null
    take windows "0,0 1920x1080" "$BLANK sleep 1.2; $BLANK sleep 1.4; ipc panels open overview TESSERA-TEST; sleep 2.4"
    A wait 5 >/dev/null
    take control "960,0 960x540" 'ipc panels open controlCenter TESSERA-TEST; sleep 3.6'
    take circle "320,180 1280x720" "ipc panels quicklook $LILY; sleep 2.2; ipc screen circle; sleep 0.9; P $LILYPATH; sleep 1.4"
    A key "-k Escape" wait 0.6 key "-k Escape" wait 1 ipc 'panels quicklook ""' wait 1.5 >/dev/null
    take notifications "0,0 1920x1080" 'for t in "Lunch at 1" "Your download is ready" "Maya shared a photo"; do notify-send -a Demo -- "$t" "Tap to open"; sleep 0.3; done; ipc panels open notificationCenter TESSERA-TEST; sleep 2.0; ipc panels close; sleep 0.4; ipc panels open sidebar TESSERA-TEST; sleep 1.8'
    take privacy "400,225 1120x630" 'ipc panels settings ai; sleep 3.8'
    A sh "$NOSETTINGS" wait 1 down >/dev/null
}

# A recording into its sheet: FRAMES frames at FPS from after the lead, W x H each
sheet() { # mp4 jpg -> frames
    local n
    ffmpeg -loglevel error -y -ss "$LEAD" -i "$1" -t "$(python3 -c "print($FRAMES / $FPS)")" \
        -vf "fps=$FPS,scale=$W:$H:flags=lanczos,tile=${COLS}x$(( (FRAMES + COLS - 1) / COLS ))" -frames:v 1 -q:v 6 "$2"
    n=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$1" | python3 -c "import sys; d = float(sys.stdin.read() or 0); print(max(0, min($FRAMES, int((d - $LEAD) * $FPS))))")
    echo "$n"
}

case $LOOKS in both) set -- glass material ;; *) set -- "$LOOKS" ;; esac
for look in "$@"; do record_look "$look"; done

# The sheets and offers.json (kept for clips not recorded this time)
python3 -I - "$DEST/offers.json" "$FPS" "$COLS" "$W" "$H" <<'PY' >/dev/null
import json, os, sys
p, fps, cols, w, h = sys.argv[1], *map(int, sys.argv[2:])
m = json.load(open(p)) if os.path.exists(p) else {}
m.update({"fps": fps, "cols": cols, "w": w, "h": h})
m.setdefault("clips", {})
json.dump(m, open(p, "w"), indent=1)
PY
for look in glass material; do
    for f in "$OUT/$look"-*.mp4; do
        [[ -f $f ]] || continue
        id=$(basename "$f" .mp4); id=${id#"$look"-}
        want "$id" || continue
        n=$(sheet "$f" "$DEST/$look/$id.jpg")
        python3 -I - "$DEST/offers.json" "$look" "$id" "$n" <<'PY'
import json, sys
p, look, i, n = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
m = json.load(open(p))
m["clips"].setdefault(look, {})[i] = n
json.dump(m, open(p, "w"), indent=1)
PY
        echo "$look/$id: $n frames, $(du -k "$DEST/$look/$id.jpg" | cut -f1) KB"
    done
done
echo "all: $(du -ck "$DEST"/glass/*.jpg "$DEST"/material/*.jpg 2>/dev/null | tail -1 | cut -f1) KB"
