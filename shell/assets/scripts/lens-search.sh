#!/usr/bin/env bash
# Select an area of the screen and search it with Google Lens (like end4).
# The browser sends the picture to Lens itself (lens-upload.py serves it a
# one-time page on 127.0.0.1, as circle to search's "Search the web" does), so
# the results open in the browser's own Lens session (uploaded from here,
# they belonged to another session and showed "image expired"). Nothing is
# uploaded if the selection is cancelled.
set -uo pipefail
need=(jq python3)
[[ -n "${1:-}" ]] || need+=(grim slurp)
for c in "${need[@]}"; do
    command -v "$c" >/dev/null || { notify-send -a "Screen search" "Can't search the screen" "Install $c first." ; exit 1; }
done
if [[ -n "${1:-}" ]]; then
    # (the shell took the picture and looked whose windows are in it: shortcuts.rs)
    img=$1
    trap 'rm -f "$img"' EXIT
else
    area=$(slurp) || exit 0
    umask 077
    img=$(mktemp --suffix=.jpg)
    trap 'rm -f "$img"' EXIT
    grim -t jpeg -q 90 -g "$area" "$img" || { notify-send -a "Screen search" "Couldn't capture the area" "Try again."; exit 1; }
fi
out=$(python3 -I "$(dirname "$0")/lens-upload.py" "$img")
url=$(jq -r 'select(.ok) | .url' <<<"$out")
if [[ -n "$url" ]]; then
    xdg-open "$url"  # (not exec: the EXIT trap removes the capture; the page holds its own copy)
    exit 0
fi
# Lens changed how it takes pictures: paste it there instead
if [[ $(jq -r '.fallback' <<<"$out") == true ]]; then
    wl-copy --type image/jpeg <"$img"
    notify-send -a "Screen search" "Paste the picture into Lens" "It's on the clipboard: press Ctrl+V on the page that opens."
    xdg-open "https://lens.google.com/"
    exit 0
fi
notify-send -a "Screen search" "Couldn't search the picture" "$(jq -r '.error // "Try again."' <<<"$out")"
exit 1
