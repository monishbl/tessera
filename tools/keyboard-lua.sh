#!/usr/bin/env bash
# Your keyboard layout as the system has it (localectl: what the console and
# login screens use; only a console keymap set, as Arch's installation guide
# has you do by hand: the layout that belongs to it), written as Hyprland
# Lua. hyprland.lua loads it after its "us" default; custom.lua still wins over it. Run by install.sh (into
# ~/.config/hypr/tessera) and tools/setup-tty.sh (for the test session).
#   tools/keyboard-lua.sh <file> [folder]   writes it, or removes it when no
#                                  layout is set; prints what it did
# folder: your Hyprland config from before Tessera. Its layout is the one you
# typed with, so it's used when the system has none, or only plain "us" (what
# a fresh Arch is left with): a German keyboard became American otherwise, the
# lock screen's password too. Without either, the console's (KEYMAP in
# /etc/vconsole.conf, all the Arch guide asks for), by systemd's own table.
set -uo pipefail
out="${1:?usage: keyboard-lua.sh <file> [folder]}"
from="your system's keyboard layout (localectl status)"
status=$(localectl status 2>/dev/null) || status=""
field() { # X11 Layout, Variant, Model or Options; empty when unset
    local v
    v=$(sed -n "s/^[[:space:]]*X11 $1:[[:space:]]*//p" <<<"$status" | head -1)
    [[ "$v" == "n/a" || "$v" == "(unset)" ]] && v=""
    printf '%s' "$v"
}
# KEY's value in vconsole.conf (where localectl gives no answer: a chroot)
conf() {
    sed -n "s/^[[:space:]]*$1=//p" "$root/etc/vconsole.conf" 2>/dev/null | tail -1 | sed "s/[[:space:]]*\$//; s/^\([\"']\)\(.*\)\1\$/\2/"
}
# The layout of a console keymap, from systemd's own list, when no X11 one is
# set (29 Dec: a hand-written vconsole.conf often sets KEYMAP= alone,
# and localectl then says no X11 layout: a German keyboard typed as US).
# One you can't type a password with (Cyrillic, Greek…) comes after "us", as
# it was until now, with both Shift keys to change over. tessera-root.py's
# keymap_layout is the same for the login screen.
from_console() {
    local keymap _
    keymap=$(sed -n 's/^[[:space:]]*VC Keymap:[[:space:]]*//p' <<<"$status" | head -1)
    [[ -n "$status" ]] || keymap=$(conf KEYMAP)
    [[ -n "$keymap" && "$keymap" != "n/a" && "$keymap" != "(unset)" ]] || return 0
    read -r _ layout model variant options _ < <(awk -v k="$keymap" '!/^#/ && $1 == k { print; exit }' "$root/usr/share/systemd/kbd-model-map" 2>/dev/null)
    [[ "$variant" == "-" ]] && variant=""
    [[ "$options" == *grp:* ]] && options=$(tr ',' '\n' <<<"$options" | grep '^grp' | paste -sd,) || options=""
    if [[ "$layout" == *,us ]]; then
        layout="us,${layout%,us}"
        [[ "$variant" == *,* ]] && variant="${variant#*,},${variant%%,*}"
        options=${options:-grp:shifts_toggle}
    elif [[ " il rs tj " == *" $layout "* && "$variant" != latin* ]]; then
        layout="us,$layout" variant=${variant:+,$variant} options="grp:shifts_toggle"
    fi
}
root=${TESSERA_SYSTEM_ROOT:-}
root=${root%/}
layout=$(field Layout) variant=$(field Variant) model=$(field Model) options=$(field Options)
[[ -n "$status" ]] || { layout=$(conf XKBLAYOUT) variant=$(conf XKBVARIANT) model=$(conf XKBMODEL) options=$(conf XKBOPTIONS); }
if [[ -n "${2:-}" && -d "${2:-}" && ( -z "$layout" || "$layout$variant" == us ) ]]; then
    old=$(python3 -I "$(dirname -- "${BASH_SOURCE[0]}")/old-hypr-config.py" --keyboard "$2" 2>/dev/null || true)
    if [[ -n "$old" ]]; then
        # (a tab is blank to read, so empty fields would run together)
        IFS='|' read -r layout variant model options <<<"${old//$'\t'/|}"
        from="the keyboard layout from your old Hyprland config (hypr.pre-tessera)"
    fi
fi
# (a layout chosen in Settings or custom.lua already, with none written here:
# that one is what you type in, so the console's doesn't come into it.
# tessera-root.py's own_layout is the same for the login screen; 30 Dec)
own_layout() {
    local cfg="${XDG_CONFIG_HOME:-$HOME/.config}"
    [[ ! -e "$out" ]] && { [[ -e "$cfg/tessera/keyboard-layouts.lua" ]] || grep -qsE '^[^-]*kb_layout' "$cfg/hypr/custom.lua"; }
}
[[ -n "$layout" ]] || own_layout || from_console
# Only what layouts are made of (letters, digits and , : _ - + ( ) .), so
# nothing odd ends up inside the Lua strings
for v in "$layout" "$variant" "$model" "$options"; do
    [[ "$v" =~ ^[A-Za-z0-9_,:+().-]*$ ]] || { layout=""; break; }
done
if [[ -z "$layout" ]]; then
    rm -f "$out"
    echo "Keyboard layout: us (the system has none set: localectl set-x11-keymap <layout>, then run this again)"
    exit 0
fi
fields="kb_layout = \"$layout\""
[[ -n "$variant" ]] && fields+=", kb_variant = \"$variant\""
[[ -n "$model" ]] && fields+=", kb_model = \"$model\""
[[ -n "$options" ]] && fields+=", kb_options = \"$options\""
mkdir -p "$(dirname "$out")"
cat >"$out.tmp" <<LUA
-- Written by Tessera from $from; it's
-- written again each time the installer runs. To change it: localectl
-- set-x11-keymap <layout> [model] [variant] [options], or set kb_layout in
-- ~/.config/hypr/custom.lua, which wins over this.
hl.config({ input = { $fields } })
LUA
mv "$out.tmp" "$out"
echo "Keyboard layout: $layout${variant:+ ($variant)}"
