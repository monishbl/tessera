#!/usr/bin/env bash
# Colours apps to match Tessera (Settings → Appearance → Match apps), with
# matugen: from the accent colour or the wallpaper, light or dark.
#   app-theme.sh <dark|light|off> <accent #rrggbb> <source: accent|wallpaper> <wallpaper path> <targets: gtk,qt,terminals,browsers> [desktop dark|light]
# Writes its own colour files and adds one include line (once) to each app's
# config so they're used; "off" empties those files again. Desktop light/dark
# preferences and Dolphin's palette are synced independently of accent matching.
# Apps that can reload do (kitty, Firefox via Pywalfox, Chromium).
set -uo pipefail
mode="$1" accent="$2" source="$3" wall="$4" targets=",$5,"
CFG="${XDG_CONFIG_HOME:-$HOME/.config}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}"
T="$(cd "$(dirname "${BASH_SOURCE[0]}")/../theming" && pwd)"
DESKTOP="$(dirname "${BASH_SOURCE[0]}")/desktop-theme.py"
want() { [[ "$targets" == *",$1,"* ]]; }
desktop_mode="${6:-$mode}"
[[ "$desktop_mode" == light ]] || desktop_mode=dark
# Light/dark is a desktop preference, independent of optional accent matching.
if [[ "$mode" != off ]] && want qt && command -v matugen >/dev/null; then
    python3 -I "$DESKTOP" "$desktop_mode" --keep-kde
else
    python3 -I "$DESKTOP" "$desktop_mode"
fi
# Tessera's desktop look: the prompt's colours and Qt's icons follow light/dark
# and the accent (only what it set and you haven't changed; nothing while the
# look is off: Settings → Appearance)
python3 -I "$(dirname "${BASH_SOURCE[0]}")/desktop-look.py" refresh --mode "$desktop_mode" --accent "$accent" >/dev/null 2>&1 || true

# The generated files (and where their template is)
declare -A out=(
    [gtk3]="$CFG/gtk-3.0/tessera-colors.css|gtk.css|gtk"
    [gtk4]="$CFG/gtk-4.0/tessera-colors.css|gtk.css|gtk"
    [qt6ct]="$CFG/qt6ct/colors/Tessera.conf|qt6ct.conf|qt"
    [kde]="$DATA/color-schemes/Tessera.colors|kde.colors|qt"
    [foot]="$CFG/foot/tessera-colors.ini|foot.ini|terminals"
    [kitty]="$CFG/kitty/tessera-colors.conf|kitty.conf|terminals"
    [alacritty]="$CFG/alacritty/tessera-colors.toml|alacritty.toml|terminals"
    [pywal]="$CACHE/wal/colors.json|pywal.json|browsers"
)

if [[ "$mode" == off ]]; then
    for k in "${!out[@]}"; do
        f="${out[$k]%%|*}"
        [[ -f "$f" && "$k" != pywal ]] && : >"$f"
    done
    command -v pkill >/dev/null && pkill -USR1 -x kitty 2>/dev/null
    exit 0
fi

# ANSI colours for terminals (the design system's semantic hues)
if [[ "$mode" == dark ]]; then
    red=F87171 green=4ADE80 yellow=FBBF24 blue=60A5FA magenta=E087CE cyan=25C2C2
else
    red=B91C1C green=15803D yellow=B45309 blue=1D4ED8 magenta=BB5FAA cyan=1D9999
fi
a="${accent#\#}"
accent_rgb="$((16#${a:0:2})),$((16#${a:2:2})),$((16#${a:4:2}))"
# (the path as a JSON string: backslashes and quotes escaped, so a picture
# named with either doesn't make matugen's JSON invalid)
wall_json="${wall//\\/\\\\}"
wall_json="${wall_json//\"/\\\"}"
extra=$(printf '{"tessera":{"accent":"#%s","accent_stripped":"%s","accent_rgb":"%s","wallpaper":"%s","red":"%s","green":"%s","yellow":"%s","blue":"%s","magenta":"%s","cyan":"%s"}}' \
    "$a" "$a" "$accent_rgb" "$wall_json" "$red" "$green" "$yellow" "$blue" "$magenta" "$cyan")

# A matugen config with just the wanted targets
conf=$(mktemp --suffix=.toml)
trap 'rm -f "$conf"' EXIT
echo "[config]" >"$conf"
for k in "${!out[@]}"; do
    IFS='|' read -r f tpl grp <<<"${out[$k]}"
    want "$grp" || continue
    mkdir -p "$(dirname "$f")"
    printf '\n[templates.%s]\ninput_path = "%s/%s"\noutput_path = "%s"\n' "$k" "$T" "$tpl" "$f" >>"$conf"
done
if [[ "$source" == wallpaper && -f "$wall" && "$wall" != *.mp4 && "$wall" != *.webm && "$wall" != *.mkv ]]; then
    matugen image "$wall" -m "$mode" -c "$conf" --import-json-string "$extra" -q --prefer saturation 2>/dev/null ||
        matugen color hex "#$a" -m "$mode" -c "$conf" --import-json-string "$extra" -q || { python3 -I "$DESKTOP" "$desktop_mode"; exit 1; }
else
    matugen color hex "#$a" -m "$mode" -c "$conf" --import-json-string "$extra" -q || { python3 -I "$DESKTOP" "$desktop_mode"; exit 1; }
fi

# Include the colours (once) in each app's own config
include() { # file, line, [create if missing]
    local f="$1" line="$2"
    if [[ -f "$f" ]]; then
        # (written beside the real file and renamed over it: a crash or a full
        # disk never leaves it empty; its last newline is kept)
        if ! grep -qF "tessera-colors" "$f"; then
            local target tmp
            target=$(readlink -f -- "$f")
            tmp=$(mktemp "$target.XXXXXX") || return 0
            if { printf '%s\n' "$line"; cat -- "$target"; } >"$tmp"; then
                chmod --reference="$target" "$tmp" 2>/dev/null
                mv -f -- "$tmp" "$target" || rm -f -- "$tmp"
            else
                rm -f -- "$tmp"
            fi
        fi
    elif [[ "${3:-}" == create ]]; then
        mkdir -p "$(dirname "$f")" && printf '%s\n' "$line" >"$f"
    fi
}
if want gtk; then
    include "$CFG/gtk-3.0/gtk.css" "@import 'tessera-colors.css';" create
    include "$CFG/gtk-4.0/gtk.css" "@import 'tessera-colors.css';" create
    # (GTK's light/dark and its theme: desktop-theme.py, above, which runs
    # whether apps are matched or not; adw-gtk3 there takes these colours)
fi
if want qt; then
    python3 -I "$DESKTOP" "$desktop_mode" --scheme "$DATA/color-schemes/Tessera.colors"
fi
if want terminals; then
    command -v foot >/dev/null && include "$CFG/foot/foot.ini" "include=$CFG/foot/tessera-colors.ini" create
    command -v kitty >/dev/null && include "$CFG/kitty/kitty.conf" "include tessera-colors.conf" create
    if command -v alacritty >/dev/null; then
        f="$CFG/alacritty/alacritty.toml"
        if [[ ! -f "$f" ]]; then
            printf '[general]\nimport = ["%s"]\n' "$CFG/alacritty/tessera-colors.toml" >"$f"
        elif ! grep -qF "tessera-colors" "$f" && ! grep -q '^\[general\]' "$f"; then
            # (an import of their own, before any table, gets one more entry:
            # a second one is an error, and Alacritty then ignored the whole
            # file; 24 Dec. Kept only when it reads back as what they had
            # plus ours, else their file stays as it is)
            python3 -I - "$f" "$CFG/alacritty/tessera-colors.toml" <<'PY'
import json, os, re, shutil, sys, tempfile, tomllib
path, ours = os.path.realpath(sys.argv[1]), sys.argv[2]
try:
    with open(path, encoding="utf-8", newline="") as f:
        text = f.read()
    had = tomllib.loads(text)
except (OSError, ValueError):
    sys.exit(0)
entry = json.dumps(ours, ensure_ascii=False)
theirs = had.get("import")
tries = [("[general]\nimport = [%s]\n\n" % entry + text, dict(had, general={"import": [ours]})),
         ("import = [%s]\n" % entry + text, dict(had, **{"import": [ours]}))]
if theirs is not None:
    more = re.sub(r"(?m)^(import\s*=\s*\[[^\]#]*?),?(\s*\])", lambda m: m[1] + (", " if theirs else "") + entry + m[2], text, count=1)
    tries = [(more, dict(had, **{"import": list(theirs) + [ours]}))]
for new, want in tries:
    try:
        if tomllib.loads(new) != want:
            continue
    except ValueError:
        continue
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".alacritty.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as f:
            f.write(new)
        shutil.copymode(path, tmp)
        os.replace(tmp, path)
    except OSError:
        os.unlink(tmp)
    break
PY
        fi
    fi
    command -v pkill >/dev/null && pkill -USR1 -x kitty 2>/dev/null # kitty reloads its config
fi
if want browsers; then
    command -v pywalfox >/dev/null && pywalfox update >/dev/null 2>&1
    for b in chromium google-chrome-stable brave vivaldi-stable; do
        command -v "$b" >/dev/null && pgrep -x "${b%-stable}" >/dev/null && "$b" --no-startup-window --set-theme-color="$accent_rgb" >/dev/null 2>&1 &
    done
fi
exit 0
