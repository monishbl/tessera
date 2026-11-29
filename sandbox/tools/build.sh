#!/usr/bin/env bash
# Builds sandbox test tools inside the tessera container (not on the host).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
OUT=../../.sandbox/bin
mkdir -p "$OUT" gen
XML=/usr/share/wlr-protocols/unstable/wlr-virtual-pointer-unstable-v1.xml
# (no wlr-protocols package: the copy kept here, nothing downloaded; MIT,
# THIRD_PARTY_NOTICES.md)
[[ -f $XML ]] || XML=wlr-virtual-pointer-unstable-v1.xml
wayland-scanner client-header "$XML" gen/wlr-virtual-pointer-unstable-v1-client-protocol.h
wayland-scanner private-code "$XML" gen/wlr-virtual-pointer-unstable-v1-protocol.c
gcc -O2 -Wall -Igen -o "$OUT/vptr" vptr.c gen/wlr-virtual-pointer-unstable-v1-protocol.c -lwayland-client -lm
echo "built $OUT/vptr"
# the virtual keyboard (real keycodes: vkbd.c; virtual-keyboard-v1 from
# wayland-protocols-misc, kept here: MIT, THIRD_PARTY_NOTICES.md)
VK=virtual-keyboard-unstable-v1.xml
wayland-scanner client-header "$VK" gen/virtual-keyboard-unstable-v1-client-protocol.h
wayland-scanner private-code "$VK" gen/virtual-keyboard-unstable-v1-protocol.c
gcc -O2 -Wall -Igen -o "$OUT/vkbd" vkbd.c gen/virtual-keyboard-unstable-v1-protocol.c -lwayland-client -lxkbcommon
echo "built $OUT/vkbd"
