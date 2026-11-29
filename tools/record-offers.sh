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
BLANK='kitty -o confirm_os_window_close=0 sh -c "clear; sleep 12" >/dev/null 2>&1 &'
# (the accent changed live, as Settings does: the look's own colours follow)
ACCENT='python3 -I -c "import json, sys; p = sys.argv[1]; c = json.load(open(p)); c.setdefault(\"appearance\", {})[\"accent\"] = sys.argv[2]; json.dump(c, open(p, \"w\"), indent=2)" "$HOME/.config/tessera/config.json"'

# take NAME "x,y wxh" SETUP BODY: SETUP runs before the recording starts (the
# feature opened and settled), BODY while it records; the shell put back after
take() {
    want "$1" || return 0
    A sh "$3" wait 1.2 >/dev/null
    A rec "$L-$1" "$2" "$LEAD" 0.4 "$4" ipc "panels close" wait 1 >/dev/null
    echo "took $L-$1"
}

record_look() {
    L=$1
    A up "$L" "$WALL" 2 dark cfg tour.done true cfg island.enabled true cfg island.hotTemp 200 wait 2 P "move 3830 2150" >/dev/null
    take looks "400,225 1120x630" 'ipc panels settings appearance; sleep 1.6' \
        "sleep 0.8; for a in purple pink orange green blue; do $ACCENT \$a; sleep 1.1; done; sleep 0.6"
    A sh "$NOSETTINGS" wait 1 >/dev/null
    take search "480,60 960x540" 'ipc panels open spotlight TESSERA-TEST; sleep 1' \
        'sleep 0.5; key -d 170 "12*7+5"; sleep 3.2'
    take assistant "400,40 1120x630" 'ipc assistant open centre; sleep 1.5' \
        'sleep 0.6; ipc assistant ask "Set a 10 minute timer" centre; sleep 5.2'
    A ipc "assistant close" ipc "timer stop" wait 1 >/dev/null
    take island "480,0 960x540" 'qa restore; qa streams; qa player dark; sleep 3; ipc island dismissNewest' \
        'P move 1920 900 glide 1920 30 500; sleep 5.5; P glide 3000 1400 400; sleep 0.6'
    A sh 'qa restore' wait 1 >/dev/null
    take windows "0,0 1920x1080" "$BLANK sleep 1.4; $BLANK sleep 1.6" \
        'sleep 0.6; ipc panels open overview TESSERA-TEST; sleep 4.4'
    A wait 6 >/dev/null
    take control "960,0 960x540" 'true' \
        'sleep 0.4; ipc panels open controlCenter TESSERA-TEST; sleep 5'
    take notifications "0,0 1920x1080" 'for t in "Lunch at 1" "Your download is ready" "Maya shared a photo"; do notify-send -a Demo -- "$t" "Tap to open"; sleep 0.4; done; sleep 4; ipc island dismissNewest; ipc island dismissNewest; ipc island dismissNewest' \
        'sleep 0.4; ipc panels open notificationCenter TESSERA-TEST; sleep 3.2; ipc panels close; sleep 0.5; ipc panels open sidebar TESSERA-TEST; sleep 3'
    take privacy "400,225 1120x630" 'ipc panels settings ai; sleep 1.6' \
        'sleep 0.5; P move 1900 900 glide 1900 1300 1500; sleep 3.5'
    A sh "$NOSETTINGS" wait 1 down >/dev/null
}

# A take into its clip: from the lead on, 30 fps, 1280 x 720, the last half
# second faded into the first (a soft loop)
clip() { # mp4 out
    local d
    d=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$1")
    d=$(python3 -c "print(round(max(1.0, $d - $LEAD), 3))")
    ffmpeg -v error -y -ss "$LEAD" -i "$1" -filter_complex \
        "[0:v]fps=30,scale=1280:720:flags=lanczos,format=yuv420p,setpts=PTS-STARTPTS,split[a][b];[b]trim=0:$FADE,setpts=PTS-STARTPTS[h];[a][h]xfade=transition=fade:duration=$FADE:offset=$(python3 -c "print($d - $FADE)"),trim=start=$FADE,setpts=PTS-STARTPTS[v]" \
        -map "[v]" -an -c:v libx264 -preset slow -crf 22 -pix_fmt yuv420p -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -movflags +faststart "$2"
}

case $LOOKS in both) set -- glass material ;; *) set -- "$LOOKS" ;; esac
for look in "$@"; do record_look "$look"; done
for look in glass material; do
    for f in "$OUT/$look"-*.mp4; do
        [[ -f $f ]] || continue
        id=$(basename "$f" .mp4); id=${id#"$look"-}
        want "$id" || continue
        clip "$f" "$DEST/$look/$id.mp4"
        echo "$look/$id: $(ffprobe -v error -show_entries format=duration -of csv=p=0 "$DEST/$look/$id.mp4") s, $(du -k "$DEST/$look/$id.mp4" | cut -f1) KB"
    done
done
# the website's clip where it still shows the shell as it is
if want circle; then
    clip "$ROOT/site/public/media/clips/new-circle.mp4" "$DEST/shared/circle.mp4"
    echo "shared/circle: from the website's new-circle.mp4, $(du -k "$DEST/shared/circle.mp4" | cut -f1) KB"
fi
echo "all: $(du -ck "$DEST"/*/*.mp4 | tail -1 | cut -f1) KB"
