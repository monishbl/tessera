#!/usr/bin/env bash
# Tessera installer for Arch Linux. Installs everything Tessera needs, builds it,
# sets it up and checks the result. Safe to run again (it updates).
#
#   ./install.sh               interactive (full screen) or classic prompts: it asks which
#   ./install.sh --tui         the interactive installer (tools/installer/tui.py)
#   ./install.sh --cli         the classic prompts, one question at a time
#   ./install.sh --yes         no questions: recommended choices, and only the essentials
#                              (no optional features unless --features= names them)
#   ./install.sh --plan        show the whole plan (packages, files, services), change nothing
#   ./install.sh --dry-run     the plan and each step's commands, change nothing
#   ./install.sh --dev         link the shell to this folder instead of copying it
#   ./install.sh --no-deps     skip installing packages
#   ./install.sh --no-greeter  don't set up the Tessera login screen
#   ./install.sh --no-extras   skip the optional extras (apps, pointer, icon themes, emoji)
#   ./install.sh --no-snapshot no snapper or Timeshift snapshot before starting
#   ./install.sh --verify      only check an existing install (same as: tessera doctor)
#   ./install.sh --only=login  only switch to the Tessera login screen (greetd), from the
#                              settings in $XDG_CONFIG_HOME/tessera; nothing else changes
#   ./install.sh --plain       plain lines, everything printed (also when the output isn't a
#                              terminal, or TERM=dumb); else the steps with ticks and a bar,
#                              the commands' output in the log (d shows it while it runs)
# Choices (the interactive installer passes these; with --yes, unset ones are
# the recommended ones, and nothing asked by name is done; Tessera's optional
# features only when --features names them):
#   --look=glass|material  --mode=auto|light|dark  --login=keep|look|text|plain
#   --icons=colloid,tela-circle,numix-circle,flat-remix,papirus|none
#   --aur-helper=yay|paru|none   the AUR helper to set up when there's none (asked; --yes: yay)
#   --extras=apps,pointer|none  --hardware=ID,…|none (see --plan)
#   --features=ID,…|none   Tessera's features, set up in one go with one password
#                          (shell/assets/scripts/features.py list shows them;
#                          everything this computer can use, without it)
#   --replace-pulseaudio  --network=networkmanager|keep
#   --ui-source=auto|build|buildTuned  (advanced) tessera-ui and tessera-events:
#                          auto (the default) ready-made and signed, built here when
#                          there's none; build / buildTuned: built here (tuned: for
#                          this processor only). Kept in Settings (rust.uiSource)
#
# Your Hyprland config is backed up once (~/.config/hypr.pre-tessera) and
# `tessera uninstall` puts it back. Other Quickshell configs are left alone.
# Everything is logged to ~/.cache/tessera/install.log.
set -Euo pipefail
# Some AUR builds fail without a terminal type, which serial consoles and
# non-interactive runs leave unset (the screen goes by the one you had)
ORIG_TERM="${TERM:-}"
export TERM="${TERM:-xterm-256color}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# (run from a bundle's version folder, tools/tessera-bundle.py: nothing is built, the shell is linked)
BUNDLE=0
[[ -f "$ROOT/bundle.json" ]] && BUNDLE=1
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}"
BIN="$HOME/.local/bin"
LOG="$CACHE/tessera/install.log"

YES=0 DEV=0 DEPS=1 DRY=0 PLAIN=0 GREETER=ask EXTRAS=1 VERIFY_ONLY=0 ONLY=""
# (lists: "-" until chosen, then names separated by spaces; "" for none)
UI=ask PLAN_ONLY=0 SNAPSHOT=1 AUR_HELPER="" LOOK="" MODE="" LOGIN_STYLE="" ICONS=- EXTRAS_LIST=- HW=- PULSE=ask NETWORK=ask FEATURES=-
UI_SOURCE="" # (--ui-source; empty: as Settings has it, ready-made by default)
list() { [[ $1 == none ]] && return 0; printf '%s' "${1//,/ }"; }
for a in "$@"; do
    case "$a" in
        --yes|-y) YES=1 ;;
        --dev|--link) DEV=1 ;;
        --no-deps) DEPS=0 ;;
        --dry-run) DRY=1 ;;
        --plain) PLAIN=1 UI=cli ;;
        --greeter) GREETER=yes ;;
        --no-greeter) GREETER=no ;;
        --no-extras) EXTRAS=0 ;;
        --verify) VERIFY_ONLY=1 ;;
        --only=login) ONLY=login ;;
        --tui) UI=tui ;;
        --cli) UI=cli ;;
        --plan) PLAN_ONLY=1 ;;
        --no-snapshot) SNAPSHOT=0 ;;
        --look=glass|--look=material) LOOK=${a#*=} ;;
        --aur-helper=yay|--aur-helper=paru|--aur-helper=none) AUR_HELPER=${a#*=} ;;
        --mode=auto|--mode=light|--mode=dark) MODE=${a#*=} ;;
        --login=keep) GREETER=no ;;
        --login=look|--login=text|--login=plain) GREETER=yes LOGIN_STYLE=${a#*=} ;;
        --icons=*) ICONS=$(list "${a#*=}") ;;
        --extras=*) EXTRAS_LIST=$(list "${a#*=}") ;;
        --hardware=*) HW=$(list "${a#*=}") ;;
        --replace-pulseaudio) PULSE=yes ;;
        --network=networkmanager) NETWORK=yes ;;
        --network=keep) NETWORK=no ;;
        --ui-source=auto|--ui-source=build|--ui-source=buildTuned) UI_SOURCE=${a#*=} ;;
        --features=*) FEATURES=$(list "${a#*=}") ;;
        -h|--help) sed -n '2,36p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "Unknown option: $a (see --help)"; exit 1 ;;
    esac
done

# ── Can it be installed here ────────────────────────────────────────────
# (before the first question or password: pacman, systemd, a system that can
# be written to, sudo. A check of an install that's there needs none of it)
source "$ROOT/tools/system-check.sh"
if [[ $VERIFY_ONLY == 0 ]]; then
    system_check $([[ $DRY == 1 || $PLAN_ONLY == 1 ]] && echo --read-only) || exit 1
fi

# ── Which installer ─────────────────────────────────────────────────────
# The interactive one (tools/installer/tui.py: full screen, with rich)
# decides everything first, shows the plan, then runs this script with the
# choices as flags (--cli --yes …): this script is the only one that installs.
# Without python-rich it offers to install it, else these prompts go on.
with_rich() {
    python3 -I -c 'import rich' 2>/dev/null && return 0
    local reply
    printf '  The interactive installer needs python-rich.\n'
    read -r -p "  Install it now (sudo pacman -S python-rich)? [Y/n] " reply </dev/tty || reply=n
    if [[ -z "$reply" || "$reply" == [yY]* ]] && sudo pacman -S --needed --noconfirm python-rich && python3 -I -c 'import rich' 2>/dev/null; then
        return 0
    fi
    printf '  Using the classic prompts instead.\n\n'
    return 1
}
# (--only=login is one step: never the whole installer; audit #65)
if [[ $UI != cli && $VERIFY_ONLY == 0 && $PLAN_ONLY == 0 && -z ${ONLY:-} && -t 0 && -t 1 ]] && [[ $UI == tui || $YES == 0 ]]; then
    if [[ $UI == ask ]]; then
        printf '\n\033[1mTessera setup\033[0m\n'
        printf '  1  Interactive: pick with the arrow keys and see the whole plan first (recommended)\n'
        printf '  2  Classic: one question at a time\n'
        read -r -p "  Which one? [1/2] " reply </dev/tty || reply=2
        [[ "$reply" == 2* ]] || UI=tui
    fi
    if [[ $UI == tui ]] && command -v python3 >/dev/null && with_rich; then
        exec python3 -I "$ROOT/tools/installer/tui.py" "$@"
    fi
fi

# ── Output ──────────────────────────────────────────────────────────────
# A terminal gets the steps with ticks and one bar while it installs
# (tools/installer/progress.py, the screen, from "Start?" to the checks):
# the commands' own output goes to the log only, d shows it. --plain, TERM=dumb,
# no python3 or output that isn't a terminal (the full-screen installer
# reads this script's lines): everything printed, line by line, as before.
SCREEN=0 SCREEN_WANTED=0 SCREEN_DIR="" STDOUT_TTY=0
# (asked here: inside $(…) the output is a pipe)
[[ -t 1 ]] && STDOUT_TTY=1
if [[ $VERIFY_ONLY == 0 && $PLAN_ONLY == 0 ]] && command -v python3 >/dev/null &&
    [[ "$(TERM=$ORIG_TERM python3 -I "$ROOT/tools/installer/progress.py" mode --stdout-tty "$STDOUT_TTY" $([[ $PLAIN == 1 ]] && echo --plain) 2>/dev/null)" == ui ]]; then
    SCREEN_WANTED=1
fi
# (the terminal itself, for the screen and for questions while it runs)
exec 3>&1 4>&2
if [[ $VERIFY_ONLY == 0 && $DRY == 0 && $PLAN_ONLY == 0 ]]; then
    mkdir -p "$(dirname "$LOG")"
    # Builds show one updating progress line on the terminal itself, while
    # only their result goes through tee into the log (tools/build-progress.py);
    # with the screen their BUILD lines move its bar instead
    [[ $SCREEN_WANTED == 0 && -t 1 && -w /dev/tty && $PLAIN == 0 && $ORIG_TERM != dumb ]] && export TESSERA_PROGRESS_TTY=/dev/tty
    exec > >(tee -a "$LOG") 2>&1
    echo "=== $(date '+%F %T') Tessera install from $ROOT ($*)"
elif [[ $DRY == 1 && $SCREEN_WANTED == 1 ]]; then
    # (a dry run's commands go to a log of its own, which d shows)
    LOG=$(mktemp "${TMPDIR:-/tmp}/tessera-dry-run.XXXXXX.log") || SCREEN_WANTED=0
fi
if [[ -t 1 && $ORIG_TERM != dumb ]]; then
    B=$'\033[1m' DIM=$'\033[2m' RED=$'\033[1;31m' GRN=$'\033[1;32m' YEL=$'\033[1;33m' BLU=$'\033[1;34m' R=$'\033[0m'
else
    B="" DIM="" RED="" GRN="" YEL="" BLU="" R=""
fi
# What the screen is told (a line it reads out of the stream, fields by tab)
screen_send() {
    [[ $SCREEN == 1 ]] || return 0
    local IFS=$'\t' a=("${@//$'\t'/ }")
    printf '\036UI\t%s\n' "${a[*]}" >&6
}
screen_ack() { local _a; read -r -t 15 -u 5 _a || true; }
# The steps (title and how much of the bar each is) and the screen started
screen_start() {
    [[ $SCREEN_WANTED == 1 && $SCREEN == 0 ]] || return 0
    SCREEN_DIR=$(mktemp -d "${TMPDIR:-/tmp}/tessera-install.XXXXXX") || return 0
    mkfifo "$SCREEN_DIR/ack" || return 0
    exec 5<>"$SCREEN_DIR/ack"
    exec > >(exec python3 -I "$ROOT/tools/installer/progress.py" serve --log "$LOG" --ack "$SCREEN_DIR/ack" >&3 2>&4) 2>&1
    exec 6>&1
    SCREEN=1
    # (builds: BUILD lines for the bar, never a line of their own on the
    # terminal; git never asks on it while the screen has it)
    unset TESSERA_PROGRESS_TTY
    export TESSERA_PROGRESS=lines GIT_TERMINAL_PROMPT=0
    screen_send plan "$@"
}
# The terminal handed over (a question, sudo's password), and back
screen_pause() { [[ $SCREEN == 1 ]] || return 0; screen_send pause "$1"; screen_ack; }
screen_resume() { screen_send resume; }
# The last frame, then the terminal as it was (output into the log as before)
screen_stop() {
    [[ $SCREEN == 1 ]] || return 0
    screen_send quit
    screen_ack
    SCREEN=0
    exec 1>&3 2>&4 6>&- 5>&-
    rm -rf "$SCREEN_DIR"
    [[ $DRY == 0 ]] && exec > >(tee -a "$LOG") 2>&1
    return 0
}
trap 'screen_stop; [[ -z "${FRESH_DB:-}" ]] || rm -rf "$FRESH_DB"' EXIT
# Ctrl+C or a kill: the screen says it stopped (the EXIT trap then gives the
# terminal back), not 'Install finished'
screen_interrupted() {
    screen_send error "Stopped (Ctrl+C or the installer was stopped). Run ./install.sh again to go on: finished steps are quick the second time."
    exit "$1"
}
trap 'screen_interrupted 130' INT
trap 'screen_interrupted 143' TERM
say() { if [[ $SCREEN == 1 ]]; then screen_send msg say "$*"; else printf '%s\n' "$*"; fi; }
note() { if [[ $SCREEN == 1 ]]; then screen_send msg note "$*"; else printf '  %s%s%s\n' "$DIM" "$*" "$R"; fi; }
warn() { if [[ $SCREEN == 1 ]]; then screen_send msg warn "$*"; else printf '  %s!%s %s\n' "$YEL" "$R" "$*"; fi; }
die() {
    if [[ $SCREEN == 1 ]]; then
        screen_send error "$*"
        screen_stop
        exit 1
    fi
    printf '\n%s✗ %s%s\n' "$RED" "$*" "$R"
    exit 1
}
# sudo while the screen has the terminal: its password asked with the screen
# paused (the root helper and pacman then go on without asking)
sudo() {
    if [[ $SCREEN == 1 ]] && ! command sudo -n true 2>/dev/null; then
        screen_pause "Your password, for the system changes (sudo)"
        command sudo -v </dev/tty >/dev/tty 2>&1
        screen_resume
    fi
    command sudo "$@"
}
run() {
    if [[ $DRY == 1 ]]; then printf '  %swould run:%s %s\n' "$DIM" "$R" "$*"; else "$@"; fi
}
# pacman with second chances (a mirror that's behind, a stalled download, an
# old keyring): tools/pac.sh, shared with tools/setup-tty.sh
source "$ROOT/tools/pac.sh"
# Tessera's old name: what an install from before it left under it
# (old-names.sh, the one place here that knows it; REMOVE AFTER 2027-02-01)
source "$ROOT/shell/assets/scripts/old-names.sh"
ask() { # question, default (y|n) -> 0 for yes
    local def="${2:-y}" reply
    [[ $YES == 1 || $DRY == 1 || $PLAN_ONLY == 1 ]] && [[ $def == y ]] && return 0
    [[ $YES == 1 || $DRY == 1 || $PLAN_ONLY == 1 ]] && return 1
    if [[ $SCREEN == 1 ]]; then
        screen_pause "$1"
        read -r -p "  $1 [$([[ $def == y ]] && echo Y/n || echo y/N)] " reply </dev/tty 2>/dev/tty || reply=""
        screen_resume
    else
        read -r -p "  $1 [$([[ $def == y ]] && echo Y/n || echo y/N)] " reply </dev/tty || reply=""
    fi
    [[ -z "$reply" ]] && reply=$def
    [[ "$reply" == [yY]* ]]
}

STEP=0 TOTAL=15
# step "Title" function [optional]: runs it; on failure, offer Retry / Skip / Abort
step() {
    local title="$1" fn="$2" optional="${3:-}" ok
    STEP=$((STEP + 1))
    if [[ $SCREEN == 1 ]]; then
        screen_send step "$STEP"
        # (into the log; the terminal is the screen's, and questions pause it: ask)
        printf '\n[%d/%d] %s\n' "$STEP" "$TOTAL" "$title"
    else
        printf '\n%s[%d/%d]%s %s%s%s\n' "$BLU" "$STEP" "$TOTAL" "$R" "$B" "$title" "$R"
    fi
    while true; do
        if [[ $SCREEN == 1 ]]; then "$fn" </dev/null; else "$fn"; fi
        ok=$?
        if [[ $ok == 0 ]]; then
            screen_send done "$STEP"
            return 0
        fi
        if [[ $SCREEN == 1 ]]; then
            printf '  ✗ %s didn'"'"'t finish.\n' "$title"
            if [[ $YES == 1 ]]; then
                [[ -n "$optional" ]] && { screen_send skip "$STEP"; warn "$title was skipped (optional): it didn't finish."; return 0; }
                screen_send fail "$STEP" "Fix the problem above, then run the installer again; finished steps are quick the second time."
                die "Stopped at: $title."
            fi
            screen_send fail "$STEP" "Fix the problem above, then retry (r), skip it (s$([[ -z "$optional" ]] && echo ": Tessera may not work")) or stop (a)."
        else
            printf '  %s✗ %s didn'"'"'t finish.%s Details are in %s\n' "$RED" "$title" "$R" "$LOG"
            if [[ $YES == 1 ]]; then
                [[ -n "$optional" ]] && { warn "Skipped (optional)."; return 0; }
                die "Stopped. Fix the problem above and run the installer again; finished steps are quick the second time."
            fi
        fi
        local reply q="[R]etry, [s]kip$([[ -z "$optional" ]] && echo " (Tessera may not work)"), or [a]bort?"
        if [[ $SCREEN == 1 ]]; then
            screen_pause "$title didn't finish"
            read -r -p "  $q " reply </dev/tty 2>/dev/tty || reply=a
            [[ $reply == [aA]* ]] || screen_resume
        else
            read -r -p "  $q " reply </dev/tty || reply=a
        fi
        case "$reply" in
            [sS]*) screen_send skip "$STEP"; warn "Skipped."; return 0 ;;
            [aA]*) die "Stopped. Run the installer again when ready; finished steps are quick the second time." ;;
        esac
        [[ $SCREEN == 1 ]] && { screen_send step "$STEP"; printf '\n[%d/%d] %s (again)\n' "$STEP" "$TOTAL" "$title"; }
    done
}

# ── What's needed ───────────────────────────────────────────────────────
source "$ROOT/tools/packages.sh"
# shellcheck source=tools/gpu.sh
source "$ROOT/tools/gpu.sh"
# What this Tessera is tested with (compat.json), read as text: python and jq
# may not be installed yet
compat() { # section key
    awk -v s="\"$1\"" -v k="\"$2\":" '
        index($0, s) && /\{/ { on = 1; next }
        on && /\}/ { on = 0 }
        on && index($0, k) { sub(/^[^:]*:[[:space:]]*"/, ""); sub(/".*/, ""); print; exit }' "$ROOT/compat.json" 2>/dev/null
}
NEED_HYPRLAND=$(compat hyprland min) HYPR_MAX=$(compat hyprland max)
NEED_HYPRLAND=${NEED_HYPRLAND:-0.56}   # the Lua config
QS_BUNDLED=$(compat quickshell bundled) NEED_QUICKSHELL=$(compat quickshell min)
NEED_QUICKSHELL=${NEED_QUICKSHELL:-${QS_BUNDLED:-0.3.2}}

version_ge() { [[ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -1)" == "$2" ]]; }
# Whether a Hyprland version is no newer than the one Tessera is tested with
# ("0.56.x": any 0.56 release)
hypr_tested() {
    local v="$1" max="$HYPR_MAX" n
    [[ -z "$v" || -z "$max" ]] && return 0
    if [[ $max == *.x ]]; then
        max=${max%.x}
        n=$(tr -cd . <<<"$max" | wc -c)
        v=$(cut -d. -f1-$((n + 1)) <<<"$v")
    fi
    version_ge "$max" "$v"
}
# Your repositories' package lists as they are now, in a private copy (as
# checkupdates does: the system's own lists stay as they are): the folder in
# FRESH_DB, made once; empty when fakeroot isn't there to make one
FRESH_DB=""
fresh_lists() {
    [[ -n "$FRESH_DB" ]] && return 0
    command -v fakeroot >/dev/null || return 0
    FRESH_DB=$(mktemp -d) || { FRESH_DB=""; return 0; }
    ln -s /var/lib/pacman/local "$FRESH_DB/local"
    LC_ALL=C fakeroot -- pacman -Sy --dbpath "$FRESH_DB" --logfile /dev/null >/dev/null 2>&1 || fresh_lists_gone
    return 0
}
fresh_lists_gone() { [[ -n "$FRESH_DB" ]] && rm -rf "$FRESH_DB"; FRESH_DB=""; return 0; }
# A package's version there, else in the system's lists. (LC_ALL=C: pacman
# translates "Version", and this then found nothing in Spanish or Russian)
repo_version() {
    local v=""
    [[ -n "$FRESH_DB" ]] && v=$(LC_ALL=C pacman -Si --dbpath "$FRESH_DB" "$1" 2>/dev/null | awk '/^Version/ { print $3; exit }')
    [[ -n "$v" ]] || v=$(LC_ALL=C pacman -Si "$1" 2>/dev/null | awk '/^Version/ { print $3; exit }')
    [[ -n "$v" ]] && printf '%s\n' "$v" | sed 's/^[0-9]*://; s/-[^-]*$//'
}
# Packages of yours that can't be there together with ones Tessera needs, one
# line each; returns 1 when there are none. From what the packages say of
# themselves (Conflicts With): pacman checks it only in a real install, its
# --print leaves it out (pacman.c: ALPM_TRANS_FLAG_NOCONFLICTS)
package_clashes() {
    local p c have found=1 want=() db=()
    [[ -n "$FRESH_DB" ]] && db=(--dbpath "$FRESH_DB")
    for p in "${PACKAGES[@]}"; do
        [[ $p == power-profiles-daemon ]] && { power_manager >/dev/null || feature_off power; } && continue
        pacman -T "$p" >/dev/null 2>&1 || want+=("$p")
    done
    (( ${#want[@]} )) || return 1
    while read -r p c; do
        # (one it replaces by itself is swapped without asking: awk left it out)
        pacman -T "$c" >/dev/null 2>&1 || continue
        have=$(LC_ALL=C pacman -Qq "${c%%[<>=]*}" 2>/dev/null | head -1)
        # (PulseAudio has a question of its own: decide)
        [[ -z "$have" || "$have" == "$p" || "$have" == pulseaudio* ]] && continue
        printf '%s (yours) and %s\n' "$have" "$p"
        found=0
    done < <(LC_ALL=C pacman -Si "${db[@]}" "${want[@]}" 2>/dev/null | awk '
        /^Name / { name = $3 }
        /^Conflicts With / { n = 0; for (i = 4; i <= NF; i++) if ($i != "None") c[++n] = $i }
        /^Replaces / { for (i = 3; i <= NF; i++) r[name, $i] = 1
                       for (i = 1; i <= n; i++) if (!((name, c[i]) in r)) print name, c[i]; n = 0 }' | sort -u)
    return $found
}
# Hyprland's own commands need a runtime directory (missing over some SSH
# logins and in containers): give them a private one when there isn't one
hypr() {
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        Hyprland "$@"
    else
        local rt
        rt=$(mktemp -d)
        XDG_RUNTIME_DIR="$rt" Hyprland "$@"
        rm -rf "$rt"
    fi
}
# From the package when there is one (no need to run Hyprland at all)
hypr_version() {
    local v
    v=$(LC_ALL=C pacman -Q hyprland 2>/dev/null | awk '{print $2}' | sed 's/-[0-9.]*$//; s/^[0-9]*://; s/\.r[0-9].*//')
    [[ -n "$v" ]] || v=$(hypr --version 2>/dev/null | sed -n 's/^Hyprland \([0-9.]*\).*/\1/p' | head -1)
    printf '%s\n' "$v"
}
# Tessera's own Quickshell when there is one (launch-shell.sh starts that one), else the system's
qs_version() {
    local qs=qs
    local d
    for d in "$DATA/tessera"; do
        [[ -x "$d/quickshell/bin/qs" && -d "$d/quickshell/lib/qt6/qml/Quickshell" ]] && { qs="$d/quickshell/bin/qs"; break; }
    done
    "$qs" --version 2>/dev/null | grep -o '[0-9]\+\.[0-9]\+\.[0-9]\+' | head -1
}
# Another power manager, which power-profiles-daemon would fight with (TLP's
# package even conflicts with it); tuned-ppd stands in for it
power_manager() {
    local p
    for p in tlp auto-cpufreq tuned-ppd tuned; do
        if pkg_installed "$p" || systemctl is-active --quiet "$p" 2>/dev/null; then
            printf '%s\n' "$p"
            return 0
        fi
    done
    return 1
}
# The file your login shell reads when you log in on a console: where the
# "start Hyprland on tty1" lines go. Nothing for a shell this doesn't know
# (elvish, xonsh): ~/.profile was written then, which they never read, and
# nothing started
login_profile() {
    local sh d
    sh=$(basename "$(getent passwd "$(id -un)" | cut -d: -f7)")
    case "$sh" in
        zsh)
            # (ZDOTDIR is often set in ~/.zshenv, which only zsh reads)
            d=${ZDOTDIR:-}
            [[ -n "$d" ]] || d=$(zsh -c 'print -r -- "$ZDOTDIR"' 2>/dev/null </dev/null | tail -1)
            [[ -n "$d" && -d "$d" ]] || d=$HOME
            printf '%s\n' "$d/.zprofile" ;;
        fish) printf '%s\n' "$CONFIG/fish/conf.d/tessera-start-hyprland.fish" ;;
        nu) printf '%s\n' "$CONFIG/nushell/login.nu" ;; # (nushell.sh/book/configuration.html)
        bash)
            # bash reads the first of these that exists
            local f
            for f in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
                [[ -f "$f" ]] && { printf '%s\n' "$f"; return; }
            done
            printf '%s\n' "$HOME/.bash_profile"
            ;;
        sh | dash | ash | ksh | mksh | "") printf '%s\n' "$HOME/.profile" ;;
    esac
}
# Where a file of yours really is when it's kept elsewhere and linked here
# (stow, a dotfiles folder); nothing when it's where it says
linked_to() { # path (it may not exist yet)
    local real
    real=$(realpath -m -- "$1" 2>/dev/null) || return 0
    # (your home itself may be a link; elsewhere, XDG_CONFIG_HOME moved, the path is asked as it is)
    if [[ "$1" == "$HOME"/* ]]; then [[ "$real" != "$(realpath -m -- "$HOME")${1#"$HOME"}" ]] || return 0
    else [[ "$real" != "$(realpath -ms -- "$1")" ]] || return 0; fi
    printf '%s\n' "$real"
}
note_link() { # path what
    local real
    real=$(linked_to "$1")
    [[ -n "$real" ]] && note "${1/#"$HOME"/"~"} is a link into your dotfiles: $2 ${real/#"$HOME"/"~"}"
    return 0
}
# A login's PAM file with your keyring unlocked by the login password: the
# gnome-keyring lines after its last auth and session lines, each under a
# marker (uninstall.sh takes them out), on stdout. Returns 1 when there's
# nothing to add: no such file, the keyring's lines are there already, or
# KWallet's are (it unlocks its own wallet). The root helper's (pam-keyring,
# run as you), which adds them to greetd's when it switches the login screen
pam_with_keyring() { # pam file
    [[ -f "$1" ]] || return 1
    python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" pam-keyring "$1"
}
# Said at the start when nothing here can draw on a graphics card (VIRT is set)
render_note() {
    local sys="${TESSERA_SYSTEM_ROOT:-}"
    compgen -G "$sys/dev/dri/renderD*" >/dev/null && return 0
    if grep -qw nomodeset "$sys/proc/cmdline" 2>/dev/null; then
        warn "The graphics driver is turned off by the kernel option nomodeset: Hyprland may not start, or"
        warn "will be very slow. Take nomodeset out of your boot loader's kernel options and restart."
    elif [[ $VIRT != none ]]; then
        warn "No GPU render device found: the desktop will be slow. Turn on 3D acceleration for this VM"
        warn "(virt-manager: Video Virtio + 3D acceleration and OpenGL display; VirtualBox: VMSVGA + 3D)."
    else
        warn "No graphics driver that can draw was found: Hyprland may not start, or will be very slow."
        warn "The card may need firmware (linux-firmware) or a driver of its own (NVIDIA)."
    fi
}
# hypr/tessera/gpu.lua for an NVIDIA GPU (what Hyprland's wiki asks for), on
# stdout; returns 1 without one. Only when NVIDIA is the only GPU: on hybrid
# graphics the other one draws the desktop, and forcing NVIDIA's VA-API and
# GLX there would break them, so the lines are left as suggestions. The
# software cursor only for drivers before 555 (no explicit sync: hardware
# cursors flicker or vanish); newer ones work with Hyprland's default.
gpu_lua() { # vendors (gpu_vendors' output)
    local sys="${TESSERA_SYSTEM_ROOT:-}" ver major on=""
    grep -qx nvidia <<<"$1" || return 1
    ver=$(cat "$sys/sys/module/nvidia/version" 2>/dev/null || true)
    major=${ver%%.*}
    printf -- '-- Written by the Tessera installer: an NVIDIA GPU (driver %s). Rewritten at each install;\n' "${ver:-not loaded}"
    printf -- '-- your own changes go in ~/.config/hypr/custom.lua.\n'
    printf -- "-- (only while NVIDIA's own driver runs the card: with nouveau none of this is there)\n"
    printf -- 'local driver = io.open((os.getenv("TESSERA_SYSFS") or "/sys") .. "/module/nvidia/version", "r")\nif not driver then return end\ndriver:close()\n'
    if grep -qvx nvidia <<<"$1"; then
        printf -- '-- Another GPU draws the desktop too (hybrid graphics), so nothing is forced onto NVIDIA.\n'
        printf -- '-- If NVIDIA drives your screens, remove the "-- " from these:\n'
        on="-- "
    fi
    printf -- '%shl.env("LIBVA_DRIVER_NAME", "nvidia")\n' "$on"
    printf -- '%shl.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia")\n' "$on"
    printf -- '%shl.env("NVD_BACKEND", "direct") -- (VA-API through libva-nvidia-driver)\n' "$on"
    if [[ "$major" =~ ^[0-9]+$ ]] && (( major < 555 )); then
        printf -- '-- (a driver before 555: hardware cursors flicker or vanish)\nhl.config({ cursor = { no_hardware_cursors = true } })\n'
    fi
}
# The AUR helper there is (yay or paru), or nothing
aur_helper() { command -v yay || command -v paru || true; }

# ── Choices ─────────────────────────────────────────────────────────────
# Everything is asked before anything is done, so the plan shown is the whole
# plan. With --yes: the recommended answers, but never one that removes or
# turns off something of yours (PulseAudio, another network service, another
# login screen) or that is asked by name (an NVIDIA driver, biometrics).
WANT_APPS=0 WANT_POINTER=0 WANT_STYLE=0 WANT_EMOJI=0 HW_PLAN="" HW_LATER=0 OTHER_NET="" OTHER_DM=""
unattended() { [[ $YES == 1 || $DRY == 1 || $PLAN_ONLY == 1 ]]; }
want_extra() { # name question default
    [[ $EXTRAS == 0 ]] && return 1
    if [[ $EXTRAS_LIST != - ]]; then [[ " $EXTRAS_LIST " == *" $1 "* ]]; return; fi
    ask "$2" "$3"
}
missing_of() { # packages… -> the ones not installed, one a line
    local p
    for p; do [[ -n "$p" ]] && ! pkg_installed "$p" && printf '%s\n' "$p"; done
    return 0
}
icon_package() { # name -> its package (ICON_THEMES)
    local t
    for t in "${ICON_THEMES[@]}"; do [[ ${t%%:*} == "$1" ]] && { printf '%s\n' "${t#*:}"; return 0; }; done
    return 1
}
# No terminal, file manager or browser yet
apps_missing() {
    local t f b
    t=$(command -v foot kitty alacritty wezterm konsole gnome-terminal ghostty 2>/dev/null | head -1)
    f=$(command -v thunar nautilus dolphin nemo pcmanfm 2>/dev/null | head -1)
    b=$(command -v firefox chromium google-chrome-stable brave zen-browser librewolf 2>/dev/null | head -1)
    [[ -z "$t" || -z "$f" || -z "$b" ]]
}
# The hardware plan (tools/installer/hardware.py: only reads), and the items
# you want from it. Without Python yet, after the packages (it comes with them)
decide_hardware() {
    HW_LATER=0
    if ! command -v python3 >/dev/null; then
        HW_LATER=1
        return 0
    fi
    HW_PLAN=$(python3 -I "$ROOT/tools/installer/hardware.py" plan 2>/dev/null || true)
    [[ $HW != - ]] && return 0
    HW=""
    local id ticked asked locked group title why pkgs aur shown=0
    while IFS=$'\t' read -r id ticked asked locked group title why pkgs aur; do
        [[ -z "$id" || $locked == 1 ]] && continue
        [[ $asked == 1 ]] && unattended && continue
        [[ $shown == 0 ]] && { say "  ${B}For this computer${R}"; shown=1; }
        note "$why"
        ask "$title?" "$([[ $ticked == 1 ]] && echo y || echo n)" && HW+=" $id"
    done <<<"$HW_PLAN"
    return 0
}
hw_line() { [[ -n "$HW_PLAN" ]] && awk -F'\t' -v id="$1" '$1 == id' <<<"$HW_PLAN"; }
# What runs the network when NetworkManager doesn't, the first that's on.
# (29 Dec: ConnMan, netctl, wicked and dhcpcd or wpa_supplicant for one card
# (dhcpcd@eth0) weren't looked for: NetworkManager was started beside them,
# and the two fought over the connection in use)
NET_UNITS=(systemd-networkd dhcpcd 'dhcpcd@*' iwd connman 'netctl@*' 'netctl-auto@*' 'netctl-ifplugd@*' wicked
    'wpa_supplicant@*' 'wpa_supplicant-nl80211@*' 'wpa_supplicant-wired@*')
other_network() {
    local u
    for u in "${NET_UNITS[@]}"; do
        systemctl is-active --quiet "$u" 2>/dev/null && { printf '%s' "${u%%@*}"; return 0; }
    done
    return 1
}
# The login manager in use now, when it isn't greetd (ly, SDDM, GDM…). ly has
# no display-manager.service: it's turned on for a console, ly@tty2.service
# (its readme), and went unseen: a second login screen was set up beside it
other_login_manager() {
    local dm f etc="${TESSERA_SYSTEM_ROOT:-}/etc/systemd/system"
    dm=$(basename "$(readlink "$etc/display-manager.service" 2>/dev/null)" .service 2>/dev/null || true)
    if [[ -z "$dm" ]]; then
        for f in "$etc"/*.wants/ly@*.service; do
            [[ -L "$f" ]] && { dm=$(basename "$f" .service); break; }
        done
    fi
    [[ "$dm" == greetd ]] || printf '%s' "$dm"
}

# greetd is this computer's login screen (Tessera's, or another greeter):
# then it has one, and nothing goes on tty1 or into /etc/pam.d/login (audit
# #68: tessera update's --no-greeter on such a machine made tty1 start Hyprland)
greetd_on() {
    [[ "$(basename "$(readlink /etc/systemd/system/display-manager.service 2>/dev/null)" .service 2>/dev/null)" == greetd ]] \
        || systemctl is-enabled --quiet greetd.service 2>/dev/null
}

decide() {
    VIRT=$(systemd-detect-virt --vm 2>/dev/null || true)
    VIRT=${VIRT:-none}
    if [[ $EXTRAS == 1 ]]; then
        if [[ $DEPS == 1 ]]; then
            apps_missing && want_extra apps "Install basic apps (kitty terminal, Files, Firefox, mpv, image viewer)?" y && WANT_APPS=1
            [[ -n "$(missing_of "${AUR[@]}")" ]] && want_extra pointer "Install the Bibata pointer (from the AUR)?" y && WANT_POINTER=1
        fi
    fi
    # Icon themes: none unless chosen (Tessera styles the apps' own icons)
    local t
    if [[ $ICONS == - ]]; then
        ICONS=""
        if [[ $EXTRAS == 1 && $DEPS == 1 ]] && ask "Install extra icon themes (Tessera styles the apps' own icons without one)?" n; then
            for t in "${ICON_THEMES[@]}"; do ask "  ${t%%:*}?" n && ICONS+=" ${t%%:*}"; done
        fi
    fi
    for t in $ICONS; do
        icon_package "$t" >/dev/null || die "No icon theme called $t (there are: $(for t in "${ICON_THEMES[@]}"; do printf '%s ' "${t%%:*}"; done))"
    done
    # PipeWire replaces PulseAudio: removed only when you say so
    if [[ $DEPS == 1 && $PULSE == ask ]] && pkg_installed pulseaudio; then
        if [[ $YES == 1 || $PLAN_ONLY == 1 ]]; then
            PULSE=no
        else
            warn "PulseAudio is installed; Tessera uses PipeWire, which replaces it."
            ask "Replace PulseAudio with PipeWire?" y && PULSE=yes || PULSE=no
        fi
    fi
    # Another network service: switched to NetworkManager only when you say so
    if OTHER_NET=$(other_network); then
        if systemctl is-enabled --quiet NetworkManager 2>/dev/null; then
            OTHER_NET=""
        else
            if [[ $NETWORK == ask ]]; then
                if [[ $YES == 1 || $PLAN_ONLY == 1 ]]; then
                    NETWORK=no
                else
                    warn "Your network is run by $OTHER_NET."
                    ask "Switch it to NetworkManager (Tessera's Wi-Fi menus use it; takes effect after a reboot)?" y && NETWORK=yes || NETWORK=no
                fi
            fi
        fi
    fi
    OTHER_DM=$(other_login_manager)
    decide_hardware
    # Tessera's features, the login screen among them: one list, everything
    # ticked (decide_features)
    decide_features
    decide_aur_helper
    decide_ui_source
}

# The AUR helper (Tessera's extras come from the AUR; tessera update keeps
# them current with yay or paru): the one there is, else yours to pick (yay,
# paru or none; --yes: yay)
decide_aur_helper() {
    local have reply
    have=$(aur_helper)
    if [[ -n "$have" ]]; then AUR_HELPER=$(basename "$have"); return 0; fi
    [[ -n "$AUR_HELPER" ]] && return 0
    if [[ $DEPS == 0 ]] || feature_off aur; then AUR_HELPER=none; return 0; fi
    if unattended; then AUR_HELPER=yay; return 0; fi
    say "  ${B}AUR helper${R}  (Tessera's extras come from the AUR, and tessera update keeps them current with it)"
    note "    1  yay (recommended)    2  paru    3  none: the AUR extras are left out"
    if [[ $SCREEN == 1 ]]; then
        screen_pause "AUR helper"
        read -r -p "  Which one? [1] " reply </dev/tty 2>/dev/tty || reply=""
        screen_resume
    else
        read -r -p "  Which one? [1] " reply </dev/tty || reply=""
    fi
    case "${reply,,}" in
        2 | paru) AUR_HELPER=paru ;;
        3 | n | no | none) AUR_HELPER=none ;;
        *) AUR_HELPER=yay ;;
    esac
}

# ── Features ────────────────────────────────────────────────────────────
# Tessera's features (shell/assets/scripts/features.py: the same list
# Settings' "Set up the rest of Tessera" goes by): hardware (fingerprint,
# face, Bluetooth, battery, energy modes), sharing, the look and login, and
# extras. Only what this computer can use; the ones already set up aren't
# asked. One question for all of them (each on its own if you say no), and
# one step that sets them all up: the packages in one pacman, the AUR's in
# one go, root's part in one sudo (tessera-root features), the rest as you.
# One that fails is listed at the end with how to finish it; the rest go on.
# The login screen, the desktop look, the glass plugin and the AUR helper
# are done by their own steps (Login, Desktop look, Building, AUR helper).
FEAT_PLAN="" FEAT_LATER=0 FEAT_FAILED=() FEAT_DONE=()
# With --yes and no --features (tessera update, scripted installs): only the
# essentials, the parts of Tessera itself; never an optional one (biometrics,
# another login screen, the desktop look, Bluetooth's settings...), and
# nothing recorded as declined, since nobody was asked (Settings still offers them)
ESSENTIAL_FEATURES="glass power monitors"
FEAT_UNASKED=0
essentials_only() { [[ $YES == 1 && $FEATURES == - ]]; }
# The essentials not set up yet, from FEAT_PLAN
essential_features() {
    local id setup rest out=""
    while IFS=$'\t' read -r id setup rest; do
        [[ -z "$id" || $setup == 1 ]] && continue
        [[ " $ESSENTIAL_FEATURES " == *" $id "* ]] && out+=" $id"
    done <<<"$FEAT_PLAN"
    printf '%s' "${out# }"
}
feat_line() { [[ -n "$FEAT_PLAN" ]] && awk -F'\t' -v id="$1" '$1 == id' <<<"$FEAT_PLAN"; }
feat_title() { local l; l=$(feat_line "$1"); [[ -n "$l" ]] && cut -f4 <<<"$l" || printf '%s' "$1"; }
feature_on() { [[ " $FEATURES " == *" $1 "* ]]; }
decide_features() {
    FEAT_LATER=0
    if essentials_only; then
        FEAT_UNASKED=1
        FEATURES=""
    fi
    if ! command -v python3 >/dev/null; then
        # (Python comes with the packages: asked then, everything ticked;
        # with --yes alone, the essentials then)
        FEAT_LATER=1
        [[ $FEATURES == - ]] && FEATURES=all
        features_follow
        return 0
    fi
    FEAT_PLAN=$(python3 -I "$ROOT/shell/assets/scripts/features.py" list 2>/dev/null || true)
    [[ $FEAT_UNASKED == 1 ]] && FEATURES=$(essential_features)
    local id setup group title detail pkgs aur last="" offered=()
    if [[ $FEATURES == - || $FEATURES == all ]]; then
        while IFS=$'\t' read -r id setup group title detail pkgs aur; do
            [[ -z "$id" || $setup == 1 ]] && continue
            # (with --yes: another login screen is only replaced when asked by name)
            [[ $id == login && -n "$OTHER_DM" ]] && unattended && [[ $GREETER != yes ]] && continue
            offered+=("$id")
        done <<<"$FEAT_PLAN"
        # (a dry run shows the list too: its answers are the defaults, all of them)
        if [[ $FEATURES == all || $YES == 1 || $PLAN_ONLY == 1 ]] || (( ${#offered[@]} == 0 )); then
            FEATURES="${offered[*]}"
        else
            say "  ${B}Features${R}  (everything this computer can use; Settings sets up any you leave out)"
            while IFS=$'\t' read -r id setup group title detail pkgs aur; do
                [[ " ${offered[*]} " == *" $id "* ]] || continue
                [[ $group != "$last" ]] && { say "  $group"; last=$group; }
                say "    ${GRN}✓${R} $title"
                note "    $detail"
            done <<<"$FEAT_PLAN"
            FEATURES=""
            if ask "Set up all of these?" y; then
                FEATURES="${offered[*]}"
            else
                while IFS=$'\t' read -r id setup group title detail pkgs aur; do
                    [[ " ${offered[*]} " == *" $id "* ]] || continue
                    ask "  $title?" y && FEATURES+=" $id"
                done <<<"$FEAT_PLAN"
            fi
        fi
    fi
    features_follow
}
# What the other choices take from the features (and the older flags that
# meant the same: --extras=style,emoji, --login, --greeter)
features_follow() {
    if [[ $FEATURES == all ]]; then
        # (not known yet, Python comes with the packages: everything, and
        # another login screen only replaced when asked)
        [[ $GREETER == ask ]] && { [[ -z "$OTHER_DM" ]] && GREETER=yes || GREETER=no; }
        [[ $EXTRAS == 1 && -n "$(missing_of "${STYLE_AUR[@]}")" ]] && WANT_STYLE=1
        [[ $EXTRAS == 1 && -n "$(missing_of "${EMOJI_AUR[@]}")" ]] && WANT_EMOJI=1
        return 0
    fi
    [[ " $EXTRAS_LIST " == *" style "* ]] && ! feature_on look && FEATURES+=" look"
    [[ " $EXTRAS_LIST " == *" emoji "* ]] && ! feature_on emoji && FEATURES+=" emoji"
    case "$GREETER" in
        yes) feature_on login || [[ -z "$FEAT_PLAN" ]] || [[ -z "$(feat_line login)" ]] || FEATURES+=" login" ;;
        no) FEATURES=" $FEATURES "; FEATURES=${FEATURES// login / }; FEATURES=${FEATURES# }; FEATURES=${FEATURES% } ;;
        ask)
            if feature_on login; then GREETER=yes
            elif [[ -n "$(feat_line login)" && "$(feat_line login | cut -f2)" == 1 ]]; then GREETER=yes # (set up already: kept up to date)
            else GREETER=no
            fi ;;
    esac
    feature_on look && [[ -n "$(missing_of "${STYLE_AUR[@]}")" ]] && WANT_STYLE=1
    feature_on emoji && [[ -n "$(missing_of "${EMOJI_AUR[@]}")" ]] && WANT_EMOJI=1
    return 0
}
# Whether a feature is left out on purpose: listed, not set up, not chosen
feature_off() {
    [[ $FEATURES == all || -z "$FEAT_PLAN" ]] && return 1
    local l
    l=$(feat_line "$1")
    [[ -n "$l" && "$(cut -f2 <<<"$l")" == 0 ]] && ! feature_on "$1"
}

# tessera-ui and tessera-events (tools/native-install.py): ready-made and
# signed unless --ui-source asks to build them here (the interactive
# installer's Advanced choice). Building needs cargo (Rust comes with the
# packages), about 4 GB of free memory and 4 GB of disk: when it can't work,
# the plan says why and the install stops before changing anything.
UI_BLOCKED=""
ui_source_now() {
    [[ -n "$UI_SOURCE" ]] && { echo "$UI_SOURCE"; return 0; }
    python3 -I -c 'import json,sys
try: s = json.load(open(sys.argv[1])).get("rust", {}).get("uiSource")
except Exception: s = None
print(s if s in ("auto", "build", "buildTuned") else "auto")' "$CONFIG/tessera/config.json" 2>/dev/null || echo auto
}
decide_ui_source() {
    UI_BLOCKED=""
    # (ready-made ones are for x86-64 only: elsewhere auto builds them too)
    [[ "$(ui_source_now)" == auto && "$(uname -m)" == x86_64 ]] && return 0
    command -v python3 >/dev/null || return 0 # (it comes with the packages; the build says if it can't)
    local can
    can=$(python3 -I "$ROOT/tools/native-install.py" can-build $([[ $DEPS == 1 ]] && echo --packages) 2>/dev/null || true)
    [[ "$can" == yes || -z "$can" ]] || UI_BLOCKED=${can#no: }
}

# Where a snapshot can be taken before anything changes (set up already)
snapshot_tool() {
    if command -v snapper >/dev/null && [[ -f /etc/snapper/configs/root ]]; then
        echo snapper
    elif command -v timeshift >/dev/null && [[ -f /etc/timeshift/timeshift.json ]]; then
        echo timeshift
    fi
}

# Everything the install will do, before it does any of it
plan_row() { # label text: wrapped under the label, your home as ~
    local text=${2//"$HOME"/"~"} line first=1 w
    w=${COLUMNS:-$( [[ -t 1 ]] && tput cols 2>/dev/null || echo 100)}
    w=$((w - 16))
    (( w < 40 )) && w=40
    while IFS= read -r line; do
        if [[ $first == 1 ]]; then printf '  %s%-12s%s %s\n' "$DIM" "$1" "$R" "$line"; else printf '  %-12s %s\n' "" "$line"; fi
        first=0
    done < <(fold -s -w "$w" <<<"$text")
}
show_plan() {
    local want=() need=() aur=() p t id line title pkgs paur first pm tool
    printf '\n%sThe plan%s\n' "$B" "$R"
    tool=$(snapshot_tool)
    if [[ $SNAPSHOT == 0 ]]; then plan_row Snapshot "none (--no-snapshot)"
    elif [[ -n "$tool" ]]; then plan_row Snapshot "a $tool snapshot of the system first, to go back to"
    else plan_row Snapshot "none (no snapper or Timeshift set up); what's replaced is backed up as it goes"
    fi
    if [[ $DEPS == 1 ]]; then
        for p in "${PACKAGES[@]}"; do want+=("$p"); done
        # (Dolphin's picker for the apps that ask the desktop for one: file-picker.py)
        command -v dolphin >/dev/null && want+=(xdg-desktop-portal-kde)
        pm=$(power_manager) && want=("${want[@]/power-profiles-daemon/}")
        mapfile -t -O "${#want[@]}" want < <(gpu_video_packages)
        [[ $WANT_APPS == 1 ]] && want+=("${APPS[@]}")
        case "$VIRT" in
            kvm|qemu) want+=(qemu-guest-agent spice-vdagent) ;;
            oracle) want+=(virtualbox-guest-utils) ;;
            vmware) want+=(open-vm-tools) ;;
        esac
        mapfile -t need < <(missing_of "${want[@]}")
        plan_row Packages "updates the system (pacman -Syu)$( ((${#need[@]})) && printf ' and installs %d: %s' ${#need[@]} "${need[*]}")"
        # (mirror lists that are behind: re-ranked first, tools/pac.sh)
        local stale
        stale=$(pac_mirrors_stale 2>/dev/null)
        [[ -n "$stale" ]] && plan_row Mirrors "re-ranked first ($(cut -f1 <<<"$stale" | xargs -n1 basename | paste -sd, - | sed 's/,/, /g'): $(cut -f2 <<<"$stale" | head -1)); the old lists kept as *.tessera-backup"
        if [[ $PULSE == yes ]]; then
            plan_row "" "removes $(pacman -Qq pulseaudio pulseaudio-bluetooth 2>/dev/null | xargs): PipeWire replaces it"
        elif [[ $PULSE == no ]]; then
            plan_row "" "${YEL}keeps PulseAudio, so PipeWire can't be installed: the install stops there${R} (--replace-pulseaudio)"
        fi
        [[ -z "$(aur_helper)" && $AUR_HELPER != none ]] && aur+=("${AUR_HELPER:-yay}")
        [[ $WANT_POINTER == 1 ]] && mapfile -t -O "${#aur[@]}" aur < <(missing_of "${AUR[@]}")
        [[ $WANT_STYLE == 1 ]] && mapfile -t -O "${#aur[@]}" aur < <(missing_of "${STYLE_AUR[@]}")
        [[ $WANT_EMOJI == 1 ]] && mapfile -t -O "${#aur[@]}" aur < <(missing_of "${EMOJI_AUR[@]}")
        (( ${#aur[@]} )) && plan_row AUR "${aur[*]}"
        if [[ -n "${ICONS// /}" ]]; then
            need=()
            for t in $ICONS; do p=$(icon_package "$t"); pkg_installed "$p" || need+=("$p"); done
            plan_row "Icon themes" "${need[*]:-installed}"
        else
            plan_row "Icon themes" "none: the apps' own icons, styled by Tessera"
        fi
    else
        plan_row Packages "none (--no-deps)"
    fi
    if [[ $HW_LATER == 1 ]]; then
        plan_row Hardware "asked after the packages (the check needs Python, which comes with them)"
    elif [[ -n "${HW// /}" ]]; then
        first=Hardware
        for id in $HW; do
            line=$(hw_line "$id")
            [[ -z "$line" ]] && { plan_row "$first" "($id: nothing to do on this computer)"; first=""; continue; }
            IFS=$'\t' read -r _ _ _ _ _ title _ pkgs paur <<<"$line"
            if [[ $id == scale-* ]]; then pkgs="writes $CONFIG/tessera/monitors.lua"; fi
            plan_row "$first" "$title: ${pkgs}${paur:+${pkgs:+, }AUR: $paur}"
            first=""
        done
    else
        plan_row Hardware "nothing chosen"
    fi
    if [[ $FEAT_LATER == 1 && $FEAT_UNASKED == 1 ]]; then
        plan_row Features "only the essentials (the glass plugin, energy modes), set up after the packages; Settings offers the rest"
    elif [[ $FEAT_LATER == 1 ]]; then
        plan_row Features "everything this computer can use, set up after the packages (the check needs Python, which comes with them)"
    elif [[ -n "${FEATURES// /}" ]]; then
        first=Features
        local fl fid fsetup fgroup ftitle fdetail fpkgs faur
        while IFS=$'\t' read -r fid fsetup fgroup ftitle fdetail fpkgs faur; do
            [[ -n "$fid" ]] && feature_on "$fid" || continue
            plan_row "$first" "$ftitle${fpkgs:+: $fpkgs}${faur:+${fpkgs:+,}${fpkgs:-:} AUR: $faur}"
            first=""
        done <<<"$FEAT_PLAN"
        plan_row "" "one password for all of them; one that doesn't finish is listed at the end with how to finish it"
    else
        plan_row Features "none chosen (Settings sets each up later)"
    fi
    plan_row Builds "shaders$(feature_off glass || echo ", the glass plugin") and native helpers, for this machine ($DATA/tessera)"
    case "$(ui_source_now)" in
        build) t="built here, for any x86-64 (several minutes)" ;;
        buildTuned) t="built here, tuned for this processor (several minutes; they run only on it)" ;;
        *) if [[ "$(uname -m)" != x86_64 ]]; then t="built here: there are no ready-made ones for this processor ($(uname -m)); several minutes, about 4 GB of free memory and disk. Tessera isn't tested on it"
           else t="ready-made and signed, for this processor ($(python3 -I "$ROOT/tools/native-install.py" cpu 2>/dev/null || true)); built here when there's none. Advanced: --ui-source=build or buildTuned"; fi ;;
    esac
    plan_row Rust "tessera-ui and tessera-events, $t"
    [[ -n "$UI_BLOCKED" ]] && plan_row "" "${YEL}can't be built here: $UI_BLOCKED${R} (the install stops there$([[ "$(uname -m)" == x86_64 ]] && echo "; --ui-source=auto downloads them"))"
    plan_row Files "$CONFIG/quickshell/tessera and $CONFIG/hypr (the current ones copied to $DATA/tessera/backups first;"
    plan_row "" "  your own Hyprland config also kept once in $CONFIG/hypr.pre-tessera), $BIN/tessera"
    [[ -n "$LOOK$MODE$LOGIN_STYLE$UI_SOURCE" ]] && plan_row "" "$CONFIG/tessera/config.json:${LOOK:+ look $LOOK}${MODE:+, ${MODE} appearance}${LOGIN_STYLE:+, login style $LOGIN_STYLE}${UI_SOURCE:+, Rust programs $UI_SOURCE} (backed up first)"
    if [[ $GREETER == yes ]]; then
        plan_row Login "the Tessera login screen (greetd): /etc/greetd/config.toml (kept as .pre-tessera), /usr/share/tessera$([[ -n "$OTHER_DM" ]] && echo "; ${OTHER_DM%@*} turned off (tessera uninstall turns it back on)")"
        plan_row "" "a quiet start: the splash held until the login screen, quiet on GRUB's kernel line (/etc/default/grub kept as .pre-tessera)"
    elif [[ -n "$OTHER_DM" ]]; then
        plan_row Login "keeps ${OTHER_DM%@*} (pick Hyprland there)"
    else
        line=$(login_profile)
        if [[ -n "$line" ]]; then plan_row Login "Hyprland starts when you log in on tty1 ($line$([[ -n "$(linked_to "$line")" ]] && echo ", a link: $(linked_to "$line") changes"))"
        else plan_row Login "nothing: Tessera can't set up your login shell to start it. Run start-hyprland after you log in, or choose the Tessera login screen"
        fi
    fi
    plan_row "" "your keyring unlocks with your login password (a marked line in its PAM file, kept as .pre-tessera)"
    feature_off look && plan_row Look "kept as it is (Tessera's desktop look isn't chosen)" ||
    plan_row Look "Tessera's desktop look: Tessera Sans Flex for apps (~/.local/share/fonts/tessera; SIL Open Font License), grayscale font smoothing,$([[ $WANT_STYLE == 1 ]] && echo " Darkly and Breeze Plus for Qt apps,") no greeting in the terminal, the starship prompt in Tessera's colours for fish (icon-less in editors' terminals; bash and zsh left alone), kitty to match (what it replaces kept as *.pre-tessera; Settings → Appearance turns it off)"
    p="NetworkManager"
    if [[ -n "$OTHER_NET" ]]; then
        [[ $NETWORK == yes ]] && p="NetworkManager instead of $OTHER_NET (after a reboot)" || p="(keeps $OTHER_NET: Tessera's Wi-Fi menus won't work)"
    fi
    pm=$(power_manager) || pm=""
    plan_row Services "$p, bluetooth, avahi-daemon$([[ -z $pm ]] && ! feature_off power && echo ", power-profiles-daemon"), plocate-updatedb.timer, Tessera's root helper and polkit rule"
    say "  Nothing else of yours is changed or removed."
}

# ── Steps ───────────────────────────────────────────────────────────────
VIRT=none
# Is there internet: any of the first mirror, GitHub (Tessera) or
# archlinux.org answering (no one site's outage, or a network blocking it,
# stops the install)
online() {
    local first u
    first=$(sed -nE 's/^\s*Server\s*=\s*(https?:\/\/[^/$]+).*/\1/p' /etc/pacman.d/mirrorlist 2>/dev/null | head -1)
    for u in ${first:+"$first"} https://github.com https://archlinux.org; do
        # (any HTTP answer counts: a mirror's root may say 403)
        curl -sS --max-time 8 -o /dev/null "$u" 2>/dev/null && return 0
    done
    return 1
}
# Room for it: the packages go to the system's disk, the builds and Tessera
# itself to your home's, which may be another one (only home's was looked at)
disk_space() {
    local where free seen="" dev
    for where in "${TESSERA_SYSTEM_ROOT:-}/usr" "${TESSERA_SYSTEM_ROOT:-}/var/cache/pacman" "$HOME"; do
        read -r dev free < <(df -Pm "$where" 2>/dev/null | awk 'NR==2 {print $1, $4}')
        [[ -n "${free:-}" && " $seen " != *" $dev "* ]] || continue
        seen+=" $dev"
        (( free > 3000 )) || warn "Only ${free} MB free where $([[ $where == "$HOME" ]] && echo "your home folder" || echo "the system's packages") is ($where); the install needs about 3 GB there."
    done
    return 0
}
# The package that gives this computer its Hyprland ("hyprland", or one that
# stands in for it: hyprland-git…); nothing when there's none
hypr_package() { LC_ALL=C pacman -Qq hyprland 2>/dev/null | head -1; }
# Why a Hyprland is too old and what to do about it: Manjaro's branch, a
# package from the AUR that pacman -Syu never updates
hypr_too_old() { # version
    local pkg
    pkg=$(hypr_package)
    say "  Hyprland ${1:-is missing}; Tessera needs $NEED_HYPRLAND or newer."
    if [[ -n "$pkg" && "$pkg" != hyprland ]]; then
        say "  Yours is the package $pkg, which the system's updates don't touch. Update it"
        say "  (yay -S $pkg), or change to the repositories' own: sudo pacman -S hyprland"
    elif [[ "$(. "${TESSERA_SYSTEM_ROOT:-}/etc/os-release" 2>/dev/null && echo "${ID:-}")" == manjaro ]]; then
        say "  Manjaro's stable branch gets Arch's updates a few weeks later, so its Hyprland can be too old."
        say "  Wait for it to arrive there, or move to the unstable branch, which follows Arch closely:"
        say "    sudo pacman-mirrors --api --set-branch unstable && sudo pacman -Syyu"
    elif [[ -z "$1" ]]; then
        say "  Your repositories don't have it (pacman -Si hyprland); Tessera needs Arch's, or a repository that carries it."
    fi
}
preflight() {
    local l
    if [[ $DRY == 0 ]]; then
        sudo -v || { say "  Your user can't use sudo yet (add it to the wheel group)."; return 1; }
        # Keep sudo from timing out during long builds
        # (command sudo: never the screen's password pause, nothing on its stream)
        (while kill -0 $$ 2>/dev/null; do command sudo -n true 2>/dev/null; sleep 50; done) >/dev/null 2>&1 &
    fi
    if [[ $DEPS == 1 ]] && ! online; then
        say "  No internet connection. Connect first (e.g. nmtui or iwctl), then run this again."
        return 1
    fi
    disk_space
    if [[ -f /var/lib/pacman/db.lck ]] && ! pgrep -x pacman >/dev/null; then
        say "  pacman's lock is left over from an interrupted run. Remove it with: sudo rm /var/lib/pacman/db.lck"
        return 1
    fi
    # (systemd-detect-virt prints "none" itself and then exits non-zero)
    VIRT=$(systemd-detect-virt --vm 2>/dev/null || true)
    VIRT=${VIRT:-none}
    note "System: $(. /etc/os-release && echo "$PRETTY_NAME"), $(uname -m)$([[ $VIRT != none ]] && echo ", virtual machine ($VIRT)")"
    render_note
    # A Hyprland newer than this Tessera is tested with: the update in the next
    # step installs it. Holding it back alone (--ignore) would be a partial
    # upgrade, which Arch doesn't support, so it's go on or stop
    if [[ $DEPS == 1 ]]; then
        local repo_hv hv pkg clash
        fresh_lists
        repo_hv=$(repo_version hyprland) hv=$(hypr_version) pkg=$(hypr_package)
        # Too old, and the update wouldn't bring a newer one (Manjaro's stable
        # branch, an old hyprland-git): said now, not after a whole system
        # update that can't end in a working Tessera
        [[ -z "$pkg" || "$pkg" == hyprland ]] && [[ -n "$repo_hv" ]] && ! version_ge "${hv:-0}" "$repo_hv" && hv=$repo_hv
        if [[ -n "$hv" ]] && ! version_ge "$hv" "$NEED_HYPRLAND"; then
            hypr_too_old "$hv"
            say "  No packages were installed or changed."
            return 1
        fi
        # Packages of yours that can't be there together with Tessera's
        # (mlocate, pipewire-media-session…): pacman would stop at them halfway
        # through the install, with an English question nobody sees
        if clash=$(package_clashes); then
            say "  Some packages here can't be installed together with the ones Tessera needs:"
            while IFS= read -r l; do say "    $l"; done <<<"$clash"
            say "  Remove the ones of yours you can do without (sudo pacman -R <name>), then run this again. No packages were installed or changed."
            return 1
        fi
        if [[ -n "$repo_hv" && ( -z "$pkg" || "$pkg" == hyprland ) ]] && ! hypr_tested "$repo_hv"; then
            warn "Your repositories have Hyprland $repo_hv; this Tessera is tested with $HYPR_MAX."
            note "Installing updates the whole system, Hyprland included (Arch doesn't support holding one"
            note "package back). Most of Tessera works; the glass plugin or some settings may not until"
            note "a Tessera update supports $repo_hv (tessera update, or Settings → Software Update)."
            ask "Continue with Hyprland $repo_hv anyway?" y ||
                die "Stopped: nothing was changed. Run the installer again once Tessera supports Hyprland $repo_hv."
        fi
    fi
    return 0
}

pkg_installed() { pacman -Qq "$1" >/dev/null 2>&1; }
install_packages() {
    [[ $DEPS == 0 ]] && { note "Skipped (--no-deps)."; return 0; }
    local want=("${PACKAGES[@]}")
    command -v dolphin >/dev/null && want+=(xdg-desktop-portal-kde)
    # Things that would conflict with what Tessera uses
    if pkg_installed pulseaudio; then
        if [[ $PULSE != yes ]]; then
            say "  PulseAudio is installed, and PipeWire (what Tessera uses) can't be installed next to it."
            say "  Nothing was removed. Run the installer again and say yes to replacing it (or pass --replace-pulseaudio)."
            return 1
        fi
        # (only the ones installed: pacman stops at a name it doesn't have)
        local pa=()
        mapfile -t pa < <(pacman -Qq pulseaudio pulseaudio-bluetooth 2>/dev/null)
        run sudo pacman -Rdd --noconfirm "${pa[@]}" ||
            { say "  PulseAudio wasn't removed (see above), and PipeWire can't be installed next to it."; return 1; }
    fi
    local pm
    if pm=$(power_manager); then
        note "Keeping your power manager ($pm); power-profiles-daemon isn't installed."
        want=("${want[@]/power-profiles-daemon/}")
    elif feature_off power; then
        want=("${want[@]/power-profiles-daemon/}")
    fi
    # The GPUs' video drivers (VA-API: video decoding, recording)
    mapfile -t -O "${#want[@]}" want < <(gpu_video_packages)
    # Some repositories don't carry every package; leave those out with a note
    local avail=() p
    for p in "${want[@]}"; do
        [[ -z "$p" ]] && continue
        # (pacman -Qq answers for a provider too, printing its name: only the package itself counts)
        if [[ "$(pacman -Qq "$p" 2>/dev/null)" == "$p" ]]; then avail+=("$p")
        # (another installed package provides it, say adw-gtk-theme-git from end4's
        # dots: asking for it by name would make pacman swap them, which --noconfirm
        # refuses; the versions Tessera needs are checked after, Hyprland's and Quickshell's)
        elif pacman -T "$p" >/dev/null 2>&1; then note "$p: an installed package provides it (kept)"
        elif pacman -Si "$p" >/dev/null 2>&1; then avail+=("$p"); else warn "$p isn't in your repositories (left out)"; fi
    done
    # Guest tools so the VM resizes and shares the clipboard with its host
    case "$VIRT" in
        kvm|qemu) avail+=(qemu-guest-agent spice-vdagent) ;;
        oracle) avail+=(virtualbox-guest-utils) ;;
        vmware) avail+=(open-vm-tools) ;;
    esac
    # A terminal, file manager, browser, player and viewer if there aren't any
    [[ $WANT_APPS == 1 ]] && avail+=("${APPS[@]}")
    say "  Updating the system and installing ${#avail[@]} packages (already installed ones are kept)…"
    note "Arch needs the system up to date for new packages (pacman -Syu)."
    # (mirror lists that are behind are re-ranked first: tools/pac.sh)
    pac_mirrors_check
    pac -Syu --needed --noconfirm "${avail[@]}" || return 1
    [[ $DRY == 1 ]] && return 0
    local hv qv
    hv=$(hypr_version)
    if ! version_ge "${hv:-0}" "$NEED_HYPRLAND"; then
        hypr_too_old "$hv"
        return 1
    fi
    hypr_tested "$hv" || warn "Hyprland $hv is newer than this Tessera is tested with ($HYPR_MAX)."
    qv=$(qs_version)
    if ! version_ge "${qv:-0}" "$NEED_QUICKSHELL"; then
        if [[ -n "$qv" ]]; then
            say "  Your Quickshell is $qv; Tessera needs $NEED_QUICKSHELL or newer."
        else
            say "  Quickshell isn't in your repositories."
        fi
        say "  Building Tessera its own Quickshell instead (a few minutes; your system's stays as it is)…"
        build_quickshell || return 1
        qv=$(qs_version)
    fi
    # Every other version this Tessera needs (tools/packages.sh's MINIMUM,
    # compat.json; tools/tessera_deps.py, the check every update makes):
    # after the pacman -Syu above, one still too old has no newer version
    # in your repositories yet
    if [[ -f "$ROOT/tools/tessera_deps.py" ]] && ! python3 -I "$ROOT/tools/tessera_deps.py" check --root "$ROOT"; then
        say "  Run the installer again once your repositories have it (sudo pacman -Syu, then $ROOT/install.sh)."
        return 1
    fi
    note "Hyprland $hv, Quickshell $qv"
}

# Tessera's own Quickshell (tools/build-quickshell.sh: a release, in
# ~/.local/share/tessera/quickshell), with what it needs to build
build_quickshell() {
    local need=()
    mapfile -t need < <(pacman -T -- "${QUICKSHELL_BUILD[@]}" 2>/dev/null)
    if (( ${#need[@]} > 0 )); then
        pac -S --needed --noconfirm -- "${need[@]}" || return 1
    fi
    run "$ROOT/tools/build-quickshell.sh" "v${QS_BUNDLED:-$NEED_QUICKSHELL}" || return 1
    version_ge "$(qs_version)" "$NEED_QUICKSHELL" || { say "  The build finished, but Quickshell still isn't $NEED_QUICKSHELL or newer."; return 1; }
}

# The AUR helper you picked (yay or paru, decide_aur_helper): set up unless
# there's one (Tessera's extras come from the AUR, and `tessera update` uses
# yay or paru to keep them current). On Manjaro, whose own software app
# (pamac) builds from the AUR too, only when you say so
install_aur_helper() {
    [[ $DEPS == 0 ]] && { note "Skipped."; return 0; }
    local have name=${AUR_HELPER:-yay}
    have=$(aur_helper)
    if [[ -n "$have" ]]; then
        note "$(basename "$have") is installed: Tessera uses it for the AUR."
        return 0
    fi
    if [[ $name == none ]] || feature_off aur; then
        note "Skipped: no AUR helper chosen. The features from the AUR are left out (Settings sets them up later)."
        return 0
    fi
    if command -v pamac >/dev/null && ! ask "Install $name too (Tessera's AUR extras and tessera update use it; pamac stays as it is)?" n; then
        note "Skipped: no $name. The AUR extras are left out (pamac build <name> installs one by hand)."
        return 0
    fi
    say "  Installing $name (an AUR helper)…"
    local tmp
    tmp=$(mktemp -d)
    # (the -bin package: no Go or Rust toolchain to build it; from the AUR,
    # else Arch's GitHub mirror of it: aur_clone, tools/pac.sh)
    if [[ $DRY == 1 ]]; then
        run git clone --depth 1 "https://aur.archlinux.org/$name-bin.git" "$tmp/$name-bin"
    else
        aur_clone "$name-bin" "$tmp/$name-bin" || return 1
    fi
    (cd "$tmp/$name-bin" && run makepkg -si --noconfirm) || return 1
    rm -rf "$tmp"
    command -v "$name" >/dev/null || [[ $DRY == 1 ]]
}

# AUR packages, when chosen (want: 1 or 0): missing ones only; with pamac
# and no yay or paru, how to build them yourself
aur_install() { # want "what" packages…
    local want=$1 what=$2 missing=() helper
    shift 2
    mapfile -t missing < <(missing_of "$@")
    [[ ${#missing[@]} == 0 ]] && { note "$what: installed."; return 0; }
    [[ $want == 1 ]] || { note "Skipped."; return 0; }
    # The AUR down: yay and paru can't work, so each is built from Arch's
    # GitHub mirror of the AUR instead (tools/pac.sh)
    if [[ $DRY == 0 ]] && ! aur_reachable; then
        warn "The AUR (aur.archlinux.org) isn't answering: building ${missing[*]} from Arch's GitHub mirror of it."
        aur_build_from_mirror "${missing[@]}"
        return
    fi
    helper=$(aur_helper)
    if [[ -z "$helper" && $AUR_HELPER == none ]]; then
        note "Skipped: no AUR helper chosen (${missing[*]} come from the AUR)."
        return 0
    fi
    if [[ -z "$helper" && $DRY == 0 ]] && command -v pamac >/dev/null; then
        note "Skipped: no yay or paru (with pamac: pamac build ${missing[*]})"
        return 0
    fi
    [[ -n "$helper" || $DRY == 1 ]] || { say "  ${AUR_HELPER:-yay} isn't installed (the AUR helper step installs it)."; return 1; }
    run "${helper:-${AUR_HELPER:-yay}}" -S --needed --noconfirm --answerdiff None --answerclean None "${missing[@]}"
}
# The Bibata pointer and the app style (Darkly, Breeze Plus; default: yes)
aur_extras() {
    [[ $EXTRAS == 0 || $DEPS == 0 ]] && { note "Skipped."; return 0; }
    aur_install "$WANT_POINTER" "The Bibata pointer" "${AUR[@]}" || return 1
    aur_install "$WANT_STYLE" "Darkly and Breeze Plus" "${STYLE_AUR[@]}"
}
# Optional emoji styles (default: no)
emoji_extras() {
    [[ $EXTRAS == 0 || $DEPS == 0 ]] && { note "Skipped."; return 0; }
    aur_install "$WANT_EMOJI" "Apple and Fluent emoji" "${EMOJI_AUR[@]}"
}
# Icon themes, only the ones chosen: Tessera styles the apps' own icons without
# one. Papirus from the repositories, the others from the AUR
icon_themes() {
    [[ $DEPS == 0 ]] && { note "Skipped."; return 0; }
    [[ -z "${ICONS// /}" ]] && { note "None chosen: the apps' own icons, styled by Tessera."; return 0; }
    local t p repo=() aur=()
    for t in $ICONS; do
        p=$(icon_package "$t") || continue
        if [[ " ${ICON_THEMES_REPO[*]} " == *" $p "* ]]; then repo+=("$p"); else aur+=("$p"); fi
    done
    mapfile -t repo < <(missing_of "${repo[@]}")
    if (( ${#repo[@]} )); then pac -S --needed --noconfirm "${repo[@]}" || return 1; fi
    (( ${#aur[@]} == 0 )) || aur_install 1 "The icon themes from the AUR" "${aur[@]}"
}

# What's chosen from the hardware plan (tools/installer/hardware.py), each
# item on its own: one that fails is reported and the rest go on
hardware() {
    [[ $HW_LATER == 1 ]] && decide_hardware
    [[ -z "${HW// /}" ]] && { note "Nothing chosen."; return 0; }
    local id line title failed=()
    for id in $HW; do
        line=$(hw_line "$id")
        [[ -z "$line" ]] && { note "$id: nothing to do on this computer."; continue; }
        IFS=$'\t' read -r _ _ _ _ _ title _ <<<"$line"
        say "  $title"
        hardware_item "$id" || { warn "$title didn't finish (see above); the rest goes on."; failed+=("$id"); }
    done
    (( ${#failed[@]} == 0 )) || note "To try again: ./install.sh --hardware=$(IFS=,; echo "${failed[*]}")"
    return 0
}
hardware_item() { # id
    local kind name value pkgs=() aur=() svcs=() s
    while read -r kind name value; do
        case "$kind" in
            pkg) pkgs+=("$name") ;;
            aur) aur+=("$name") ;;
            svc) svcs+=("$name") ;;
            scale) write_scale "$name" "$value" || return 1 ;;
        esac
    done < <(python3 -I "$ROOT/tools/installer/hardware.py" apply "$1")
    mapfile -t pkgs < <(missing_of "${pkgs[@]}")
    if (( ${#pkgs[@]} )); then pac -S --needed --noconfirm "${pkgs[@]}" || return 1; fi
    if (( ${#aur[@]} )); then aur_install 1 "Its AUR packages" "${aur[@]}" || return 1; fi
    for s in "${svcs[@]}"; do svc_on "$s" || return 1; done
    return 0
}
# A display's scale (the hardware plan's suggestion), only while Settings →
# Displays hasn't saved its own (monitors.lua is then its)
write_scale() { # output scale
    local f="$CONFIG/tessera/monitors.lua" mark="-- Written by the Tessera installer" first="" keep=""
    [[ -e "$f" ]] && IFS= read -r first <"$f"
    # (a file this wrote, for another screen: one line a screen, each kept)
    [[ -e "$f" && "$first" != "$mark"* ]] && { note "Settings → Displays has your displays' settings: the scale is left to it."; return 0; }
    if [[ $DRY == 1 ]]; then note "would write scale $2 for $1 to $f"; return 0; fi
    mkdir -p "$CONFIG/tessera"
    [[ -e "$f" ]] && keep=$(grep -F 'hl.monitor(' "$f" | grep -vF "output = \"$1\"")
    {
        printf -- '%s: a scale for each screen. Settings → Displays replaces this file.\n' "$mark"
        [[ -n "$keep" ]] && printf '%s\n' "$keep"
        printf 'hl.monitor({ output = "%s", mode = "preferred", position = "auto", scale = %s })\n' "$1" "$2"
    } >"$f.new" && mv -f "$f.new" "$f"
    note "Scale $2 for $1 (Settings → Displays changes it)"
}

# Tessera's features (decide_features): everything chosen in one go. The
# packages in one pacman, the AUR's in one go (a driver that replaces one
# from the repositories, Dell's fingerprint driver, swapped in first and the
# old one put back if it doesn't install), root's part in one sudo
# (tessera-root features), then the parts done as you (features.py
# apply-user). One that fails is said with how to finish it, and the rest go
# on; FEAT_FAILED lists them at the end. The login screen, the desktop look,
# the glass plugin and the AUR helper have steps of their own.
features_step() {
    if [[ $FEAT_LATER == 1 ]]; then
        FEAT_PLAN=$(python3 -I "$ROOT/shell/assets/scripts/features.py" list 2>/dev/null || true)
        if [[ $FEAT_UNASKED == 1 ]]; then
            FEATURES=$(essential_features)
        else
            FEATURES=$(awk -F'\t' '$2 == 0 {print $1}' <<<"$FEAT_PLAN" | grep -vx login | xargs)
        fi
        FEAT_LATER=0
        features_follow
    fi
    local ids=() id
    for id in $FEATURES; do
        case "$id" in login|look|glass|aur) ;; *) ids+=("$id") ;; esac
    done
    if (( ${#ids[@]} == 0 )); then
        note "Nothing else to set up."
        record_features
        return 0
    fi
    local plan install=() aur=() rootargs=() user=() kind rest
    plan=$(python3 -I "$ROOT/shell/assets/scripts/features.py" plan "${ids[@]}") || { warn "The features couldn't be planned."; return 1; }
    while IFS=$'\t' read -r kind rest; do
        case "$kind" in
            install) read -r -a install <<<"$rest" ;;
            aur) read -r -a aur <<<"$rest" ;;
            root) mapfile -t rootargs < <(tr '\037' '\n' <<<"$rest") ;;
            user) read -r -a user <<<"$rest" ;;
        esac
    done < <(python3 -I -c 'import json, sys
p = json.load(sys.stdin)
for k in ("install", "aur", "user"):
    print(k + "\t" + " ".join(p[k]))
print("root\t" + "\x1f".join(p["rootArgs"]))' <<<"$plan")
    # (an empty rootargs line: no root part)
    [[ ${#rootargs[@]} == 1 && -z "${rootargs[0]}" ]] && rootargs=()
    local titles
    titles=""
    for id in "${ids[@]}"; do titles+="${titles:+, }$(feat_title "$id")"; done
    say "  Setting up: $titles"
    local pkg_ok=1 aur_ok=1
    mapfile -t install < <(missing_of "${install[@]}")
    if (( ${#install[@]} )); then
        pac -S --needed --noconfirm "${install[@]}" || { pkg_ok=0; warn "Their packages didn't all install (${install[*]})."; }
    fi
    mapfile -t aur < <(missing_of "${aur[@]}")
    if (( ${#aur[@]} )); then
        aur_with_swap "${aur[@]}" || { aur_ok=0; warn "The AUR's packages didn't all install (${aur[*]})."; }
    fi
    # Root's part: one sudo, each feature on its own
    local line fid fstate why
    if (( ${#rootargs[@]} )); then
        if [[ $DRY == 1 ]]; then
            run sudo /usr/bin/python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" features "${rootargs[@]}"
        else
            while IFS= read -r line; do
                if [[ $line =~ ^@@feature\ ([a-z]+)\ (ok|failed)\ ?(.*)$ ]]; then
                    fid=${BASH_REMATCH[1]} fstate=${BASH_REMATCH[2]} why=${BASH_REMATCH[3]}
                    if [[ $fstate == ok ]]; then FEAT_DONE+=("$fid"); else feature_failed "$fid" "$why"; fi
                elif [[ $line != "@@feature "* ]]; then
                    printf '  %s\n' "$line"
                fi
            done < <(sudo /usr/bin/python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" features "${rootargs[@]}" 2>&1)
        fi
    fi
    # The parts done as you
    if (( ${#user[@]} )); then
        if [[ $DRY == 1 ]]; then
            run python3 -I "$ROOT/shell/assets/scripts/features.py" apply-user "${user[@]}"
        else
            while IFS= read -r line; do
                fid=$(python3 -I -c 'import json, sys
r = json.loads(sys.argv[1])
print(r["id"] + "\t" + ("ok" if r["ok"] else "failed") + "\t" + r.get("error", ""))' "$line" 2>/dev/null) || continue
                IFS=$'\t' read -r fid fstate why <<<"$fid"
                if [[ $fstate == failed ]]; then feature_failed "$fid" "$why"; else FEAT_DONE+=("$fid"); fi
            done < <(python3 -I "$ROOT/shell/assets/scripts/features.py" apply-user "${user[@]}" 2>/dev/null)
        fi
    fi
    # The ones whose packages didn't come: said, unless their own part said so
    for id in "${ids[@]}"; do
        [[ " ${FEAT_FAILED[*]%%:*} " == *" $id "* ]] && continue
        if [[ $pkg_ok == 0 || $aur_ok == 0 ]] && feature_needs_missing "$id"; then
            feature_failed "$id" "its packages didn't install"
        fi
    done
    record_features
    (( ${#FEAT_FAILED[@]} == 0 )) && note "All set up." || note "${#FEAT_FAILED[@]} didn't finish; the rest are set up (listed again at the end)."
    return 0
}
feature_failed() { # id why
    local l fix
    l=$(feat_line "$1")
    fix=$(python3 -I -c 'import importlib.util, sys
spec = importlib.util.spec_from_file_location("f", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
print(m.FIX.get(sys.argv[2], ""))' "$ROOT/shell/assets/scripts/features.py" "$1" 2>/dev/null)
    FEAT_FAILED+=("$1:$(feat_title "$1"): ${2:-it stopped}.${fix:+ $fix}")
    warn "$(feat_title "$1") didn't finish: ${2:-see the log}.${fix:+ $fix}"
}
# Whether a feature's packages (from the plan) are still missing
feature_needs_missing() {
    local l p
    l=$(feat_line "$1")
    for p in $(cut -f6,7 <<<"$l" | tr '\t' ' '); do pkg_installed "$p" || return 0; done
    return 1
}
# What was chosen, into your settings: the chosen and the left out (Settings'
# offer after an update leaves those out), and the offer as done (the
# installer asked)
record_features() {
    [[ $DRY == 1 || -z "$FEAT_PLAN" ]] && return 0
    local chosen declined
    chosen=$(tr ' ' ',' <<<"$(xargs <<<"$FEATURES")")
    if [[ $FEAT_UNASKED == 1 ]]; then
        # (nobody was asked: what was set up is recorded, nothing as declined,
        # and Settings' offer stays as it was)
        [[ -n "$chosen" ]] || return 0
        python3 -I "$ROOT/shell/assets/scripts/features.py" record --chosen "$chosen" >/dev/null 2>&1 || true
        return 0
    fi
    declined=$(awk -F'\t' '$2 == 0 {print $1}' <<<"$FEAT_PLAN" | while read -r id; do feature_on "$id" || printf '%s,' "$id"; done)
    python3 -I "$ROOT/shell/assets/scripts/features.py" record --chosen "$chosen" --declined "${declined%,}" --offer done >/dev/null 2>&1 || true
}
# AUR packages, one that replaces a repository package swapped in first
# (yay won't with --noconfirm: libfprint-tod for libfprint), and the old one
# back if the AUR's doesn't install
aur_with_swap() {
    local swap=()
    [[ " $* " == *" libfprint-tod "* ]] && pkg_installed libfprint && ! pkg_installed libfprint-tod && swap=(libfprint)
    if (( ${#swap[@]} )); then
        run sudo pacman -Rdd --noconfirm "${swap[@]}" || return 1
    fi
    if ! aur_install 1 "The features' AUR packages" "$@"; then
        (( ${#swap[@]} )) && run sudo pacman -S --needed --noconfirm "${swap[@]}"
        return 1
    fi
    return 0
}

# A snapper or Timeshift snapshot of the system before anything changes,
# when one of them is set up (nothing is set up for you)
snapshot() {
    [[ $SNAPSHOT == 0 ]] && { note "Skipped (--no-snapshot)."; return 0; }
    case "$(snapshot_tool)" in
        snapper) run sudo snapper -c root create --description "Before the Tessera install" --cleanup-algorithm number ;;
        timeshift)
            note "Timeshift's first snapshot can take a while."
            run sudo timeshift --create --comments "Before the Tessera install" --scripted
            ;;
        *) note "No snapper or Timeshift set up: no snapshot (what Tessera replaces is backed up as it goes)." ;;
    esac
}

# The look, light or dark and the login screen's style you chose, into your
# settings (only those; the file is backed up first, and left alone if it
# isn't valid JSON)
settings() {
    [[ -z "$LOOK$MODE$LOGIN_STYLE$UI_SOURCE" ]] && { note "Kept as they are."; return 0; }
    local cfg="$CONFIG/tessera/config.json"
    if [[ $DRY == 1 ]]; then note "would set${LOOK:+ look=$LOOK}${MODE:+ mode=$MODE}${LOGIN_STYLE:+ loginStyle=$LOGIN_STYLE}${UI_SOURCE:+ rust.uiSource=$UI_SOURCE} in $cfg"; return 0; fi
    mkdir -p "$CONFIG/tessera"
    if [[ -f "$cfg" ]]; then
        mkdir -p "$DATA/tessera/backups"
        cp -a "$cfg" "$DATA/tessera/backups/config-$(date +%Y%m%d-%H%M%S).json" || return 1
    fi
    # (under the shell's own settings lock, through settings_file.py: a
    # running shell's change at the same moment is never lost; audit #815)
    python3 -I - "$cfg" "$LOOK" "$MODE" "$LOGIN_STYLE" "$UI_SOURCE" "$ROOT/shell/assets/scripts/settings_file.py" <<'PY'
import importlib.util, json, sys
path, look, mode, style, ui_source, helper = sys.argv[1:7]
spec = importlib.util.spec_from_file_location("settings_file", helper)
SF = importlib.util.module_from_spec(spec)
spec.loader.exec_module(SF)
try:
    with open(path) as f:
        c = json.load(f)
    if not isinstance(c, dict):
        sys.exit(f"  {path} isn't Tessera's settings: left as it is")
except FileNotFoundError:
    pass
except (OSError, ValueError) as e:
    sys.exit(f"  {path} couldn't be read ({e}): left as it is")
def change(c):
    for key, v in (("appearance.look", look), ("appearance.mode", mode), ("lock.loginStyle", style), ("rust.uiSource", ui_source)):
        if v:
            SF.put(c, key, v)
if not SF.edit(change, path=path):
    sys.exit(f"  {path} couldn't be changed: left as it is")
PY
}

# Tessera's desktop look (shell/assets/scripts/desktop-look.py): the apps'
# font (Tessera Sans Flex, Tessera's copy of Google Sans Flex, installed for apps),
# JetBrains Mono Nerd Font as the fixed one, Darkly and Breeze Plus for Qt
# apps (when the app style was installed), grayscale font smoothing; no
# greeting in fish (CachyOS's fastfetch one too), the starship prompt (fish only) in
# Tessera's colours, kitty to match. What it replaces is kept as
# *.pre-tessera; a prompt framework (oh-my-zsh, powerlevel10k, tide…) is
# left alone. Settings → Appearance → Tessera's desktop look turns it off
# again (and then an install leaves it off).
desktop_look() {
    local out
    # The open/save picker apps ask the desktop for: your Files app's (KDE's
    # for Dolphin, GNOME's for Nautilus, else GTK's), whatever the look
    if [[ $DRY == 1 ]]; then
        note "$(python3 -I "$ROOT/shell/assets/scripts/file-picker.py" show 2>/dev/null) (would be set)"
    else
        note "$(python3 -I "$ROOT/shell/assets/scripts/file-picker.py" apply 2>&1)"
    fi
    feature_off look && { note "Not chosen: your apps' look stays as it is (Settings → Appearance turns it on)."; return 0; }
    if [[ $DRY == 1 ]]; then
        out=$(python3 -I "$ROOT/shell/assets/scripts/desktop-look.py" install --dry-run --text 2>&1)
    else
        out=$(python3 -I "$ROOT/shell/assets/scripts/desktop-look.py" install --text 2>&1)
    fi
    local rc=$?
    local line
    while IFS= read -r line; do
        [[ -z "$line" ]] && continue
        if [[ $line == "! "* ]]; then warn "${line#! }"; else note "$line"; fi
    done <<<"$out"
    return $rc
}

build() {
    # A copy that runs from a bundle (tools/tessera-bundle.py) has all of it
    # built already, for the Hyprland it holds: its files are checked against
    # their signature, so nothing is built into them
    if [[ $BUNDLE == 1 ]]; then
        note "This Tessera came as a bundle: its shaders, glass plugin, helpers and programs are built already"
        return 0
    fi
    # Shaders (compiled with Qt's qsb) and the Liquid Glass plugin, built
    # against the installed Hyprland. The plugin source is kept so it can be
    # rebuilt after Hyprland updates (tessera rebuild, or Settings).
    say "  Compiling shaders…"
    run "$ROOT/tools/build-shaders.sh" || return 1
    # (the plugin's source is kept either way: Settings → Appearance builds it later)
    # (only Tessera's own plugin folder: anything else a checkout keeps under
    # hypr/plugin, an old build under another name, stays out)
    run mkdir -p "$DATA/tessera/src/tools" "$DATA/tessera/src/hypr"
    run rm -rf "$DATA/tessera/src/hypr/plugin"
    run mkdir -p "$DATA/tessera/src/hypr/plugin"
    run cp -r "$ROOT/hypr/plugin/tessera-glass" "$DATA/tessera/src/hypr/plugin/tessera-glass"
    run cp "$ROOT/tools/build-plugin.sh" "$ROOT/tools/build-progress.py" "$ROOT/tools/glass-abi.py" "$DATA/tessera/src/tools/"
    if feature_off glass; then
        note "The glass plugin isn't chosen: glass looks frosted (Settings → Appearance builds it)."
    else
        say "  Building the glass plugin for Hyprland $(hypr_version)…"
        run make -C "$DATA/tessera/src/hypr/plugin/tessera-glass" clean >/dev/null 2>&1
        run "$DATA/tessera/src/tools/build-plugin.sh" || return 1
        [[ $DRY == 1 ]] || hypr_version >"$DATA/tessera/tessera-glass.built-for"
    fi
    # Native helpers (glass kept in step from C++, the C request helper),
    # built inside the shell so they're copied with it. Optional: without
    # them the shell uses its QML and Python fall-backs.
    say "  Building the native helpers…"
    run "$ROOT/shell/native/build.sh" || note "Native helpers skipped: the shell uses its slower fall-backs (rebuild later with: tessera rebuild)"
    # tessera-events, the one process that follows the system for the shell,
    # and tessera-ui, the interface in Rust: ready-made and signed, or built
    # here (--ui-source). Optional too: without them the shell runs a watcher
    # per thing it follows and draws everything in QML.
    say "  Installing tessera-ui and tessera-events ($(ui_source_now | sed 's/^auto$/ready-made/; s/^buildTuned$/built here, tuned/; s/^build$/built here/'))…"
    run "$ROOT/tools/build-native.sh" ${UI_SOURCE:+--source=$UI_SOURCE} || note "tessera-events skipped: the shell uses its separate watchers (try again later with: tessera rebuild)"
}

# ~/.local/bin on your PATH (for the tessera command), in bash, zsh and fish
add_to_path() {
    [[ $DRY == 1 ]] && { note "would add ~/.local/bin to your PATH"; return 0; }
    local rc
    for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
        if [[ -f "$rc" ]] && ! grep -q -e 'tessera: local bin' -e "$OLD_LINE_MARK: local bin" "$rc"; then
            note_link "$rc" "~/.local/bin on your PATH goes into"
            printf '\nexport PATH="$HOME/.local/bin:$PATH" # tessera: local bin\n' >>"$rc"
        fi
    done
    if [[ -d "$CONFIG/fish" ]]; then
        mkdir -p "$CONFIG/fish/conf.d"
        printf 'fish_add_path -g $HOME/.local/bin\n' >"$CONFIG/fish/conf.d/tessera.fish"
    fi
}

unlink_mine() { # file: out of the way when it's a link (what it leads to stays)
    [[ -L "$1" ]] || return 0
    note "${1/#"$HOME"/"~"} was a link to $(readlink "$1"): that file is left as it is, and Tessera's takes the link's place"
    run rm -f "$1"
}
install_files() {
    # Preserve locally edited installed copies before replacing managed files.
    local installed_backup="$DATA/tessera/backups/installed-$(date +%Y%m%d-%H%M%S-%N)"
    if [[ -e "$CONFIG/quickshell/tessera" || -d "$CONFIG/hypr" ]]; then
        run mkdir -p -m 700 "$installed_backup" || return 1
        if [[ -e "$CONFIG/quickshell/tessera" || -L "$CONFIG/quickshell/tessera" ]]; then
            run cp -a "$CONFIG/quickshell/tessera" "$installed_backup/shell" || return 1
        fi
        if [[ -d "$CONFIG/hypr" ]]; then
            # (-H: a dotfiles link's files, not the link)
            run cp -aH "$CONFIG/hypr" "$installed_backup/hypr" || return 1
        fi
        note "Installed configuration backup: $installed_backup"
        # Only the last five are kept (each holds the whole shell and hypr)
        local old
        while IFS= read -r old; do
            [[ -n "$old" && "$old" == "$DATA/tessera/backups/installed-"* ]] && run rm -rf -- "$old"
        done < <(ls -1d "$DATA/tessera/backups/installed-"* 2>/dev/null | sort | head -n -5)
    fi
    # The shell: made beside, then swapped in (audit #66: removed first and
    # copied after, a full disk or Ctrl-C between left no shell, and the
    # step was still ticked)
    run mkdir -p "$CONFIG/quickshell" "$BIN"
    local qs_new="$CONFIG/quickshell/.tessera.new-$$" qs_old="$CONFIG/quickshell/.tessera.old-$$"
    run rm -rf "$qs_new" "$qs_old"
    if [[ $BUNDLE == 1 ]]; then
        # (a bundle's: the link through current, tessera-bundle.py ensure
        # below, so an update's one rename swaps the shell too)
        run ln -s "$DATA/tessera/current/shell" "$qs_new" || return 1
    elif [[ $DEV == 1 ]]; then
        run ln -s "$ROOT/shell" "$qs_new" || return 1
    elif ! run cp -r "$ROOT/shell" "$qs_new"; then
        run rm -rf "$qs_new"
        warn "The shell couldn't be copied to $CONFIG/quickshell (is the disk full?): the one there stays"
        return 1
    fi
    if [[ -e "$CONFIG/quickshell/tessera" || -L "$CONFIG/quickshell/tessera" ]]; then
        run mv -T "$CONFIG/quickshell/tessera" "$qs_old" || { run rm -rf "$qs_new"; return 1; }
    fi
    run mv -T "$qs_new" "$CONFIG/quickshell/tessera" || { run mv -T "$qs_old" "$CONFIG/quickshell/tessera"; return 1; }
    run rm -rf "$qs_old"
    # (the copy installed under the old name goes)
    old_names_quickshell "$CONFIG" "$DRY"
    note_link "$CONFIG/quickshell" "Tessera's shell goes into"
    # Hyprland config: yours is backed up once, before Tessera first replaces it
    # (another set of dotfiles put in over Tessera since: what's there now is
    # yours too. The older backup moves aside by its date, and this one is kept)
    if [[ -d "$CONFIG/hypr" && ! -d "$CONFIG/hypr/tessera" && -e "$CONFIG/hypr.pre-tessera" ]]; then
        local was
        was="$CONFIG/hypr.pre-tessera-$(date -r "$CONFIG/hypr.pre-tessera" '+%Y%m%d-%H%M%S')"
        [[ -e "$was" ]] && was="$was-$RANDOM"
        run mv -T "$CONFIG/hypr.pre-tessera" "$was" || return 1
        note "The Hyprland config from before your first Tessera is kept in $was"
    fi
    local first=0
    if [[ -d "$CONFIG/hypr" && ! -d "$CONFIG/hypr/tessera" && ! -e "$CONFIG/hypr.pre-tessera" ]]; then
        first=1
        if [[ -L "$CONFIG/hypr" ]]; then
            # (a dotfiles link: the link itself is the backup, and a folder of
            # its own with the same files takes its place. Copied as it was, the
            # "backup" was a second link and Tessera's config went into your
            # dotfiles; 24 Dec)
            run rm -rf "$CONFIG/.hypr.new-$$"
            run cp -aL "$CONFIG/hypr/." "$CONFIG/.hypr.new-$$" || warn "Some of $CONFIG/hypr couldn't be copied (a link to nothing?): your own is kept whole"
            [[ $DRY == 1 || -d "$CONFIG/.hypr.new-$$" ]] || return 1
            run mv -T "$CONFIG/hypr" "$CONFIG/hypr.pre-tessera" || return 1
            run mv -T "$CONFIG/.hypr.new-$$" "$CONFIG/hypr" || { run mv -T "$CONFIG/hypr.pre-tessera" "$CONFIG/hypr"; return 1; }
        else
            run cp -a "$CONFIG/hypr" "$CONFIG/hypr.pre-tessera"
        fi
        note "Your Hyprland config is backed up to $CONFIG/hypr.pre-tessera"
    fi
    run mkdir -p "$CONFIG/hypr/tessera"
    # (Tessera's own config kept in your dotfiles, linked whole: updated there)
    note_link "$CONFIG/hypr" "Tessera's Hyprland files are updated in"
    if [[ -d "${XDG_DATA_HOME:-$HOME/.local/share}/chezmoi/dot_config/hypr" || -d "${XDG_DATA_HOME:-$HOME/.local/share}/chezmoi/private_dot_config/hypr" ]]; then
        warn "chezmoi looks after ~/.config/hypr: its next apply would put your old config over Tessera's. To stop that: chezmoi forget ~/.config/hypr"
    fi
    local f
    if [[ -n "${TESSERA_UPDATE_FROM:-}" && -f "$CONFIG/hypr/hyprland.lua" ]]; then
        # tessera update: your edits to these files stay, merged with the
        # update's (three ways, against what was shipped last: tools/config-sync.py;
        # a clash keeps yours, with the new one beside it as <file>.new)
        run python3 -I "$ROOT/tools/config-sync.py" sync --no-shell --old-rev "$TESSERA_UPDATE_FROM" --backup "$installed_backup/merge" ||
            warn "Couldn't merge the update into $CONFIG/hypr: yours stay as they were"
    else
        # (a file that's a link, into a dotfiles folder: Tessera's is a file of
        # its own here, never written through it. Every time, not only the
        # first: linked again since, a second install wrote into the dotfiles)
        unlink_mine "$CONFIG/hypr/hyprland.lua"
        run cp "$ROOT/hypr/hyprland.lua" "$CONFIG/hypr/hyprland.lua"
        # Everything in hypr/tessera (Lua modules and the json they read), but leave
        # files the installer or the user added there (vm.lua) alone
        [[ -L "$CONFIG/hypr/tessera" ]] && note "$CONFIG/hypr/tessera is a link to $(readlink "$CONFIG/hypr/tessera"): the files there are left as they are"
        for f in "$ROOT/hypr/tessera/"*; do
            [[ -f "$f" && ! -L "$CONFIG/hypr/tessera" ]] || continue
            unlink_mine "$CONFIG/hypr/tessera/$(basename "$f")"
            run cp "$f" "$CONFIG/hypr/tessera/"
        done
        # (what was shipped, kept as the base the next update merges against:
        # $DATA/tessera/hypr-base)
        run python3 -I "$ROOT/tools/config-sync.py" base >/dev/null || true
    fi
    # Idle timers come from Settings → Battery & Power (start-idle.sh); a
    # hypridle.conf here is yours and wins over them. Earlier installers copied
    # one in: take that out again when it's unchanged, so the settings work
    if [[ -f "$CONFIG/hypr/hypridle.conf" ]] && ! "$ROOT/shell/assets/scripts/own-hypridle.sh" "$CONFIG/hypr/hypridle.conf"; then
        run rm -f "$CONFIG/hypr/hypridle.conf"
    fi
    # Your keyboard layout, as the system has it (localectl), over the "us" default
    if [[ $DRY == 1 ]]; then
        note "would write your keyboard layout (localectl) to $CONFIG/hypr/tessera/keyboard.lua"
    else
        # (your old config's layout only the first time, and from then on: one
        # you've typed with since isn't changed under you)
        [[ $first == 1 ]] || grep -qs 'from your old Hyprland config' "$CONFIG/hypr/tessera/keyboard.lua" && first=1
        local old_hypr=()
        [[ $first == 1 ]] && old_hypr=("$CONFIG/hypr.pre-tessera")
        note "$("$ROOT/tools/keyboard-lua.sh" "$CONFIG/hypr/tessera/keyboard.lua" "${old_hypr[@]}")"
    fi
    # A hyprland.conf next to hyprland.lua would be ambiguous; move it aside
    if [[ -f "$CONFIG/hypr/hyprland.conf" ]]; then
        run mv "$CONFIG/hypr/hyprland.conf" "$CONFIG/hypr/hyprland.conf.pre-tessera"
    fi
    # What yours set (displays, keyboard, environment, programs) as suggestions
    # you can turn on, written once; nothing of it is applied. From the backup,
    # hyprland.lua or hyprland.conf, whichever Hyprland read (lua first)
    local mine=""
    for f in "$CONFIG/hypr.pre-tessera/hyprland.lua" "$CONFIG/hypr.pre-tessera/hyprland.conf" "$CONFIG/hypr/hyprland.conf.pre-tessera"; do
        [[ -f "$f" ]] && ! grep -q TESSERA_HYPR_DIR "$f" && { mine=$f; break; }
    done
    if [[ -n "$mine" && ! -f "$CONFIG/hypr/tessera/from-your-old-config.lua" ]]; then
        if [[ $DRY == 1 ]]; then
            note "would write your old Hyprland config's settings as suggestions to $CONFIG/hypr/tessera/from-your-old-config.lua"
        else
            OLD_CONFIG=$(python3 -I "$ROOT/tools/old-hypr-config.py" "$mine" \
                "$CONFIG/hypr/tessera/from-your-old-config.lua" 2>/dev/null || true)
        fi
    fi
    # Virtual machines: software cursor (hardware cursors often don't show)
    if [[ $VIRT != none ]]; then
        [[ $DRY == 1 ]] || printf -- '-- Written by the Tessera installer: this is a virtual machine (%s)\nhl.config({ cursor = { no_hardware_cursors = true } })\n' "$VIRT" >"$CONFIG/hypr/tessera/vm.lua"
    else
        run rm -f "$CONFIG/hypr/tessera/vm.lua"
    fi
    # NVIDIA: the environment Hyprland's wiki asks for (gpu.lua)
    local gpus lua
    gpus=$(gpu_vendors)
    if lua=$(gpu_lua "$gpus"); then
        if [[ $DRY == 1 ]]; then note "would write NVIDIA's settings to $CONFIG/hypr/tessera/gpu.lua"; else printf '%s\n' "$lua" >"$CONFIG/hypr/tessera/gpu.lua"; fi
        # (most of its drivers let only root read it: asked with sudo when it
        # needs no password now, and not said when it can't be read)
        local modeset="${TESSERA_SYSTEM_ROOT:-}/sys/module/nvidia_drm/parameters/modeset"
        if [[ -e "$modeset" && "$(cat "$modeset" 2>/dev/null || sudo -n cat "$modeset" 2>/dev/null)" == N ]]; then
            warn "NVIDIA's kernel mode setting is off; Hyprland needs it: add nvidia_drm.modeset=1 to your kernel parameters"
        fi
    else
        run rm -f "$CONFIG/hypr/tessera/gpu.lua"
    fi
    # The tessera command (doctor, update, rebuild, repair, uninstall) and where Tessera came from
    run mkdir -p "$DATA/tessera"
    if [[ $BUNDLE == 1 ]]; then
        # (current, not this version's own folder; and the programs' and
        # plugin's links through it)
        run python3 -I "$ROOT/tools/tessera-bundle.py" ensure >/dev/null
    else
        [[ $DRY == 1 ]] || printf '%s\n' "$ROOT" >"$DATA/tessera/source"
    fi
    run install -m 755 "$ROOT/tools/tessera" "$BIN/tessera"
    # (tessera-run <command>: a command as a live activity in the island)
    run install -m 755 "$ROOT/tools/tessera-run" "$BIN/tessera-run"
    case ":$PATH:" in
        *":$BIN:"*) ;;
        *) add_to_path ;;
    esac
    # Your usual folders (Downloads, Pictures...), which Tessera uses
    command -v xdg-user-dirs-update >/dev/null && run xdg-user-dirs-update
    run mkdir -p "$HOME/Pictures/Wallpapers" "$HOME/Pictures/Screenshots"
    # "Send to a nearby device…" in the right-click menu of the file managers
    # found (only that entry is added; Settings → Sharing can remove it)
    if command -v python3 >/dev/null; then
        run python3 -I "$CONFIG/quickshell/tessera/assets/scripts/file-manager-share.py" install >/dev/null ||
            warn "Couldn't add Send to a nearby device… to your file manager; Settings → Sharing can try again."
    fi
    return 0
}

# Turn a service on (and start it, when systemd is running)
has_unit() { [[ -n "$(systemctl list-unit-files "$1" --no-legend 2>/dev/null)" ]]; }
svc_on() {
    has_unit "$1.service" || has_unit "$1" || return 0
    if [[ -d /run/systemd/system ]]; then run sudo systemctl enable --now "$1"; else run sudo systemctl enable "$1"; fi
}

services() {
    local s
    # Networking: NetworkManager, unless something else already runs the
    # network (then only if you chose to switch: decide)
    if other_network >/dev/null; then
        if ! systemctl is-enabled --quiet NetworkManager 2>/dev/null; then
            if [[ $NETWORK != yes ]]; then
                warn "Your network stays with ${OTHER_NET:-its own service}: Tessera's Wi-Fi menus need NetworkManager (./install.sh --network=networkmanager)."
            else
                # (each unit by its own name: dhcpcd@eth0, not dhcpcd@*)
                local on=()
                mapfile -t on < <(systemctl list-units --type=service --state=active --plain --no-legend "${NET_UNITS[@]/%/.service}" 2>/dev/null | awk '{ print $1 }')
                for s in "${on[@]}"; do
                    [[ "$s" == iwd.service ]] && continue
                    systemctl is-enabled --quiet "$s" 2>/dev/null && run sudo systemctl disable "$s"
                done
                # iwd stays and NetworkManager drives it (instead of its own
                # wpa_supplicant fighting iwd for the Wi-Fi): saved networks are kept
                if systemctl is-active --quiet iwd; then
                    if [[ $DRY == 1 ]]; then
                        note "would write /etc/NetworkManager/conf.d/wifi_backend.conf (wifi.backend=iwd)"
                    else
                        sudo mkdir -p /etc/NetworkManager/conf.d &&
                            printf '# Written by the Tessera installer: NetworkManager uses iwd, which ran the Wi-Fi before\n[device]\nwifi.backend=iwd\n' |
                            sudo tee /etc/NetworkManager/conf.d/wifi_backend.conf >/dev/null
                    fi
                fi
                run sudo systemctl enable NetworkManager
            fi
        fi
    else
        svc_on NetworkManager || return 1
        # (iwd left on beside NetworkManager's own wpa_supplicant: both work
        # the same Wi-Fi card and fight over it; NetworkManager keeps it,
        # unless it was set to use iwd: tessera-root.py WIFI_SCRIPT)
        if systemctl is-enabled --quiet iwd 2>/dev/null || systemctl is-active --quiet iwd; then
            if ! NetworkManager --print-config 2>/dev/null | grep -Eq '^[[:space:]]*wifi\.backend[[:space:]]*=[[:space:]]*iwd'; then
                note "iwd ran beside NetworkManager's Wi-Fi: turned off (NetworkManager runs the Wi-Fi)"
                # (the root helper's own script: it gives the card back the
                # interface iwd takes away as it stops)
                run sudo /bin/sh -c "$(python3 -I -c 'import importlib.util,sys; s=importlib.util.spec_from_file_location("r", sys.argv[1]); m=importlib.util.module_from_spec(s); s.loader.exec_module(m); print(m.WIFI_SCRIPT)' "$ROOT/shell/assets/scripts/tessera-root.py")"
            fi
        fi
    fi
    svc_on bluetooth
    # mDNS: how phones and computers on the same network find this one by name
    # (Quick Share, LocalSend, printers); the package alone doesn't start it
    svc_on avahi-daemon
    # (not next to another power manager: they'd fight over the same settings)
    local pm
    if pm=$(power_manager); then
        note "Energy modes are left to $pm."
    elif ! feature_off power; then
        svc_on power-profiles-daemon
    fi
    case "$VIRT" in
        kvm|qemu) svc_on qemu-guest-agent ;;
        oracle) svc_on vboxservice ;;
        vmware) svc_on vmtoolsd ;;
    esac
    # File-name index for Spotlight's file search
    svc_on plocate-updatedb.timer
    # Sound runs per user (socket-activated)
    run systemctl --user enable pipewire.socket pipewire-pulse.socket wireplumber 2>/dev/null
    root_helper
    return 0
}

# Tessera's root helper (/usr/lib/tessera/tessera-root) and its polkit action and
# rule: the login screen's wallpaper, the fixes in System health and Sharing,
# and Quick Share's Wi-Fi links then run without a password; updates ask once,
# at the start. Software Update keeps it in step with this folder.
root_helper() {
    command -v pkexec >/dev/null || { warn "polkit isn't installed: Tessera will ask for your password for each fix"; return 0; }
    trust_built_ui
    run sudo /usr/bin/python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" setup "$ROOT/shell" || warn "Tessera's root helper wasn't installed: Software Update installs it next time"
    return 0
}

# A tessera-ui built here (Building Tessera, just before) trusted for the login
# screen in root's own record (tessera-root login-ui-trust, audit #95): routine
# root steps take a build of yours only once it's listed there. Ready-made
# (signed) builds need nothing; refused or skipped, the login screen keeps the
# one it had, or the QML one: it always starts
trust_built_ui() {
    local rec="$DATA/tessera/bin/tessera-ui.json"
    [[ -f $rec ]] && grep -q '"source": *"\(built\|built-tuned\|bundle-built\)"' "$rec" 2>/dev/null || return 0
    run sudo /usr/bin/python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" login-ui-trust ||
        warn "The tessera-ui built here isn't trusted for the login screen yet: sudo /usr/lib/tessera/tessera-root login-ui-trust"
    return 0
}

# Your keyring (passwords for apps) unlocked by your login password, with the
# login screen's PAM file (greetd's, or the console's): once, backed up first
# (.pre-tessera), only with gnome-keyring's PAM module installed
keyring_at_login() { # pam file
    [[ -f /usr/lib/security/pam_gnome_keyring.so ]] || return 0
    local new
    new=$(pam_with_keyring "$1") || return 0
    if [[ $DRY == 1 ]]; then
        note "would add unlocking the keyring at login to $1"
        return 0
    fi
    [[ -e "$1.pre-tessera" ]] || sudo cp -a "$1" "$1.pre-tessera" || return 0
    # (written beside, checked, then renamed into place: a tee straight
    # into the file left it empty or half-written when cut off, and the
    # console login is the last way in; audit #67. Only lines added: every
    # line of the file as it was must still be there)
    local tmp
    tmp="$(dirname "$1")/.$(basename "$1").tessera-new"
    if ! printf '%s\n' "$new" | sudo tee "$tmp" >/dev/null || [[ ! -s "$tmp" ]] || sudo diff "$1" "$tmp" | grep -q '^<'; then
        sudo rm -f "$tmp"
        warn "Keyring unlocking at login wasn't added to $1 (the new file didn't check out): $1 is as it was"
        return 0
    fi
    sudo chmod --reference="$1" "$tmp" && sudo chown --reference="$1" "$tmp" && sudo sync "$tmp" && sudo mv -f "$tmp" "$1" \
        && note "Your keyring unlocks with your login password ($1)" || sudo rm -f "$tmp"
}

# A quiet start, with the Tessera login screen: the boot splash's last frame
# held until the login screen draws (Plymouth quits with --retain-splash),
# and no boot messages on the console: quiet on the kernel's line (GRUB's
# /etc/default/grub, kept as .pre-tessera; other boot loaders: a note). tessera
# uninstall puts both back.
PLYMOUTH_DROPIN=/etc/systemd/system/plymouth-quit.service.d/tessera.conf
quiet_boot() {
    if command -v plymouth >/dev/null; then
        local dropin='# Tessera: the splash stays until the login screen draws (tessera uninstall removes this)
[Service]
ExecStart=
ExecStart=-/usr/bin/plymouth quit --retain-splash'
        if [[ $DRY == 1 ]]; then
            note "would write $PLYMOUTH_DROPIN"
        else
            sudo mkdir -p "${PLYMOUTH_DROPIN%/*}" && printf '%s\n' "$dropin" | sudo tee "$PLYMOUTH_DROPIN" >/dev/null
            sudo rm -f "$OLD_PLYMOUTH_DROPIN"
            sudo systemctl daemon-reload
        fi
    fi
    local grub=/etc/default/grub line
    if [[ ! -f $grub ]] || ! command -v grub-mkconfig >/dev/null; then
        grep -qw quiet /proc/cmdline || note "For a quiet start, add quiet to your boot loader's kernel line"
        return 0
    fi
    line=$(grep -E '^GRUB_CMDLINE_LINUX_DEFAULT=' "$grub" | tail -1)
    [[ -n $line ]] || return 0
    grep -qw quiet <<<"$line" && return 0
    if [[ $DRY == 1 ]]; then
        note "would add quiet to GRUB_CMDLINE_LINUX_DEFAULT in $grub and run grub-mkconfig"
        return 0
    fi
    [[ -e $grub.pre-tessera ]] || sudo cp -a "$grub" "$grub.pre-tessera" || return 0
    # (quoted either way: GRUB_CMDLINE_LINUX_DEFAULT='…' or "…")
    sudo sed -i -E "s/^(GRUB_CMDLINE_LINUX_DEFAULT=['\"]?)/\1quiet /" "$grub" || return 0
    if sudo grub-mkconfig -o /boot/grub/grub.cfg >/dev/null 2>&1; then
        note "Boot messages hidden (quiet in $grub)"
    else
        sudo cp -a "$grub.pre-tessera" "$grub"
        warn "grub-mkconfig failed: $grub is as it was"
    fi
}

GREETER_DONE=0 OLD_CONFIG=""
# (GREETER and OTHER_DM come from decide: another login screen is only
# replaced when you chose to)
login() {
    if [[ $GREETER == yes ]]; then
        # (pacman with its second chances here; the helper installs it otherwise)
        if ! pkg_installed greetd; then pac -S --needed --noconfirm greetd || return 1; fi
        # Its look, from your settings (the shell keeps it up to date after:
        # LoginScreen, through tessera-root login-look)
        local look
        # (features.py login-look: the same look Settings' "Set up the rest" sends)
        look=$(XDG_CONFIG_HOME="$CONFIG" python3 -I "$ROOT/shell/assets/scripts/features.py" login-look 2>/dev/null || true)
        [[ -n $look ]] || look='{"clockFace":"dynamic","clockRound":true,"clockWeight":640,"clockWidth":112,"look":"glass","materialStyle":"tonalSpot","mode":"dark","seed":"#6750A4","style":"look"}'
        # The switch itself is the root helper's, the same one Settings → Lock &
        # Login Screen uses: greetd's greeter user, the login screen's copy in
        # /usr/share/tessera (it can't read your home), /etc/greetd/config.toml
        # (kept as .pre-tessera), the keyring at login, the login manager before
        # off (kept in /etc/tessera/login-switch.json, and back by itself if
        # Tessera's fails at the next start) and greetd on
        if [[ $DRY == 1 ]]; then
            note "would run: sudo tessera-root login-switch on $ROOT/shell <your look>"
        else
            sudo /usr/bin/python3 -I "$ROOT/shell/assets/scripts/tessera-root.py" login-switch on "$ROOT/shell" "$look" >/dev/null || return 1
        fi
        old_names_install "${TESSERA_SYSTEM_ROOT:-}" "$DRY"
        if [[ -n "$OTHER_DM" && $DRY == 0 ]]; then
            printf '%s\n' "$OTHER_DM" >"$DATA/tessera/previous-login-manager" # (for tessera uninstall)
        fi
        # (a computer set to start to a console never starts a login screen)
        if [[ "$(systemctl get-default 2>/dev/null)" == multi-user.target ]]; then
            warn "This computer is set to start to a console, so the login screen won't show. To change that: sudo systemctl set-default graphical.target"
        fi
        quiet_boot
        GREETER_DONE=1
    elif [[ -z "$OTHER_DM" ]] && ! greetd_on; then
        # No login screen: start Hyprland when you log in on the first console,
        # from the file your login shell reads (bash, zsh, fish or sh)
        local profile
        profile=$(login_profile)
        if [[ -z "$profile" ]]; then
            warn "Your login shell isn't one Tessera can set up: run start-hyprland after you log in on a console."
        elif ! grep -q -e 'tessera: start Hyprland' -e "$OLD_LINE_MARK: start Hyprland" "$profile" 2>/dev/null; then
            note_link "$profile" "the line that starts Hyprland goes into"
            if [[ $DRY == 1 ]]; then
                note "would add starting Hyprland on tty1 to $profile"
            elif [[ $profile == *.fish ]]; then
                mkdir -p "$(dirname "$profile")"
                printf '%s\n' '# tessera: start Hyprland when logging in on the first console' \
                    'if status is-login; and test -z "$WAYLAND_DISPLAY"; and test "$XDG_VTNR" = 1; and command -q start-hyprland' \
                    '    exec start-hyprland' 'end' >"$profile"
            elif [[ $profile == *.nu ]]; then
                mkdir -p "$(dirname "$profile")"
                printf '%s\n' '' '# tessera: start Hyprland when logging in on the first console' \
                    'if ($env.WAYLAND_DISPLAY? | is-empty) and ($"($env.XDG_VTNR?)" == "1") and (which start-hyprland | is-not-empty) { exec start-hyprland }' >>"$profile"
            else
                printf '%s\n' '' '# tessera: start Hyprland when logging in on the first console' \
                    '[ -z "$WAYLAND_DISPLAY" ] && [ "$XDG_VTNR" = 1 ] && command -v start-hyprland >/dev/null && exec start-hyprland' >>"$profile"
            fi
            note "Log in on the first console (tty1) and Hyprland starts."
        fi
        keyring_at_login /etc/pam.d/login
    fi
    return 0
}

# ── Tessera's old name ──────────────────────────────────────────────────
# What an install from before the rename made under the old name moves to
# Tessera's before anything is written: your settings, data, Hyprland files
# and backups (migrate-names.py), root's backups and the login screen's
# entry (old-names.sh). Nothing is lost or written twice.
adopt_old_names() {
    if [[ $DRY == 1 ]]; then
        note "would move what's under Tessera's old name to Tessera's"
        old_names_install "${TESSERA_SYSTEM_ROOT:-}" 1 | sed 's/^/  /'
        return 0
    fi
    python3 -I "$ROOT/shell/assets/scripts/migrate-names.py" --no-checkout || true
    # Apple's wallpapers an older installer fetched (~/Pictures/Wallpapers/macOS):
    # only those exact files go; settings pointing at them go back to the built-in set
    python3 -I "$ROOT/shell/assets/scripts/apple-wallpapers.py" || true
    old_names_install "${TESSERA_SYSTEM_ROOT:-}" 0
    return 0
}

# ── Checks ──────────────────────────────────────────────────────────────
PASS=0 FAILS=0 WARNS=0
ok() { printf '  %s✓%s %s\n' "$GRN" "$R" "$*"; PASS=$((PASS + 1)); }
bad() { printf '  %s✗%s %s\n' "$RED" "$R" "$1"; [[ -n "${2:-}" ]] && printf '      %s→ %s%s\n' "$DIM" "$2" "$R"; FAILS=$((FAILS + 1)); }
meh() { printf '  %s!%s %s\n' "$YEL" "$R" "$1"; [[ -n "${2:-}" ]] && printf '      %s→ %s%s\n' "$DIM" "$2" "$R"; WARNS=$((WARNS + 1)); }
# The Rust shell's own state (launch-shell.sh writes it; qs log only has the
# QML shell's): the basic QML fallback's note, and a crash in tessera-ui's log
shell_health() {
    local state="${XDG_STATE_HOME:-$HOME/.local/state}/tessera" why log
    if [[ -s "$state/fallback" ]]; then
        why=$(head -1 "$state/fallback")
        meh "Running the basic QML fallback: ${why:-the Rust shell did not stay up}" "tessera logs shows why; tessera repair tries the Rust shell again"
    fi
    log="$state/tessera-ui.log"
    if [[ -f "$log" ]]; then
        why=$(grep -a -e 'panicked at' -e "can't draw" "$log" 2>/dev/null | tail -1 | sed 's/^tessera-ui: //' | cut -c1-160)
        [[ -n "$why" ]] && meh "The Rust shell logged a problem: $why" "tessera logs shows the rest"
    fi
    return 0
}

verify() {
    local hv qv c missing=()
    hv=$(hypr_version) qv=$(qs_version)
    version_ge "${hv:-0}" "$NEED_HYPRLAND" && ok "Hyprland $hv" || bad "Hyprland ${hv:-missing} (needs $NEED_HYPRLAND+)" "sudo pacman -Syu hyprland"
    if [[ -n "$hv" ]] && ! hypr_tested "$hv"; then
        meh "Hyprland $hv is newer than this Tessera is tested with ($HYPR_MAX)" "tessera update brings support once it's ready; until then the glass or some settings may not work"
    fi
    version_ge "${qv:-0}" "$NEED_QUICKSHELL" && ok "Quickshell $qv" || bad "Quickshell ${qv:-missing} (needs $NEED_QUICKSHELL+)" "$ROOT/tools/build-quickshell.sh (Tessera's own; or sudo pacman -Syu quickshell)"
    for c in hyprctl hypridle wpctl nmcli bluetoothctl grim slurp wl-copy cliphist playerctl brightnessctl notify-send python3 curl jq; do
        command -v "$c" >/dev/null || missing+=("$c")
    done
    [[ ${#missing[@]} == 0 ]] && ok "Core tools" || bad "Missing: ${missing[*]}" "run the installer again (it installs them)"
    missing=()
    for c in qalc rg plocate pdftoppm swappy matugen tesseract wf-recorder magick; do command -v "$c" >/dev/null || missing+=("$c"); done
    [[ ${#missing[@]} == 0 ]] && ok "Feature tools (conversions, search, Quick Preview, markup, app colours)" || meh "Some features are off; missing: ${missing[*]}"
    # Tessera's quick-look browser (tessera-web, WebKitGTK 6): optional. Without
    # it links, Search the web and Wi-Fi sign-in pages open in your browser
    if [[ -x "$DATA/tessera/bin/tessera-web" ]] && { pkg-config --exists webkitgtk-6.0 2>/dev/null || compgen -G "/usr/lib*/libwebkitgtk-6.0.so*" >/dev/null; }; then
        ok "Quick-look browser (tessera-web)"
    else
        note "Links open in your browser (Tessera's quick-look browser needs webkitgtk-6.0: run the installer again, or tessera update)"
    fi
    # Shell files, shaders
    if [[ -f "$CONFIG/quickshell/tessera/shell.qml" ]]; then
        local frag qsb
        frag=$(find -L "$CONFIG/quickshell/tessera" -name '*.frag' -o -name '*.vert' | wc -l)
        qsb=$(find -L "$CONFIG/quickshell/tessera" -name '*.qsb' | wc -l)
        (( qsb >= frag && frag > 0 )) && ok "Shell installed, $qsb shaders compiled" || bad "Shaders aren't compiled ($qsb of $frag)" "tessera rebuild"
    else
        bad "The shell isn't installed in $CONFIG/quickshell/tessera" "run the installer again"
    fi
    # Glass plugin built for this Hyprland
    local so="$DATA/tessera/tessera-glass.so"
    if [[ -f "$so" ]] && [[ -n "$(nm -D "$so" 2>/dev/null | grep -E "pluginInit|PLUGIN_INIT")" ]]; then
        if [[ "$(cat "$DATA/tessera/tessera-glass.built-for" 2>/dev/null)" == "$hv" ]]; then
            # (the same version isn't enough: Hyprland refuses it after an update
            # of one of its libraries too, 24 Dec)
            if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null && [[ "$(timeout 3 hyprctl plugin list 2>/dev/null)" == *"no plugins loaded"* ]]; then
                meh "The glass plugin is built, but this session's Hyprland hasn't loaded it" "tessera rebuild, then log out and back in"
            else
                ok "Glass plugin built for Hyprland $hv"
            fi
        else
            meh "The glass plugin was built for another Hyprland version" "tessera rebuild (until then glass looks frosted)"
        fi
    else
        meh "The glass plugin isn't built (glass looks frosted)" "tessera rebuild"
    fi
    # Hyprland config: Hyprland checks it itself
    if [[ -f "$CONFIG/hypr/hyprland.lua" ]]; then
        local out raw rc
        # (no core file: a crash here is reported below, not left as a dump;
        # 22 Nov: Hyprland 0.57 crashed on the check every time, with no error
        # printed, and this said "checks out")
        raw=$(ulimit -c 0; hypr --verify-config --config "$CONFIG/hypr/hyprland.lua" 2>&1) && rc=0 || rc=$?
        out=$(printf '%s\n' "$raw" | grep -viE '^\s*$|welcome|hyprland ver|config ok|verifying|built from' || true)
        if (( rc >= 128 )); then
            bad "Hyprland crashed while checking its config (signal $((rc - 128)))" "Run Software Update; if it stays, report it (Settings → Report a Bug)"
        elif echo "$out" | grep -qiE 'error|cannot|failed|traceback|unknown'; then
            bad "The Hyprland config has errors" "$(echo "$out" | grep -iE 'error|cannot|failed|unknown' | head -2 | tr '\n' ' ')"
        else
            ok "Hyprland config checks out"
        fi
    else
        bad "No Hyprland config in $CONFIG/hypr" "run the installer again"
    fi
    if [[ -f "$CONFIG/hypr/tessera/from-your-old-config.lua" ]]; then
        note "Settings from your old Hyprland config are in $CONFIG/hypr/tessera/from-your-old-config.lua, turned off (remove \"-- \" to use one)"
    fi
    # Fonts, icons, services
    # (no grep -q in these pipelines: it stops reading early, and pipefail
    # would count the writer's broken pipe as a failure)
    [[ -n "$(fc-list : family 2>/dev/null | grep -i '^Inter')" ]] && ok "Inter font" || bad "The Inter font is missing" "sudo pacman -S inter-font"
    # (an icon theme is optional: without one, the apps' own icons, styled by Tessera)
    icons=""
    for t in Colloid Tela-circle Numix-Circle Flat-Remix-Blue-Light Papirus; do
        [[ -d /usr/share/icons/$t || -d "$DATA/icons/$t" ]] && icons+="${icons:+, }$t"
    done
    [[ -n $icons ]] || icons="the apps' own, styled by Tessera"
    ok "App icons: $icons"
    systemctl is-enabled --quiet NetworkManager 2>/dev/null && ok "NetworkManager on" || meh "NetworkManager isn't on (Wi-Fi menus won't work)" "sudo systemctl enable --now NetworkManager"
    systemctl is-enabled --quiet bluetooth 2>/dev/null && ok "Bluetooth service on" || meh "Bluetooth service isn't on" "sudo systemctl enable --now bluetooth"
    systemctl is-enabled --quiet avahi-daemon 2>/dev/null && ok "mDNS (avahi) on" || meh "avahi-daemon isn't on (phones on the same Wi-Fi won't find this computer)" "sudo systemctl enable --now avahi-daemon"
    # Login
    if systemctl is-enabled --quiet greetd 2>/dev/null; then
        if [[ -f /usr/share/tessera/shell/greeter.qml && -f /usr/share/tessera/greeter.lua ]] && id greeter >/dev/null 2>&1 && grep -q tessera /etc/greetd/config.toml 2>/dev/null; then
            ok "Tessera login screen (greetd)"
        elif [[ -f $OLD_LOGIN_SHARE/shell/greeter.qml ]] && grep -q "$OLD_LOGIN_SHARE/" /etc/greetd/config.toml 2>/dev/null; then
            meh "The login screen is the one installed under Tessera's old name (it works)" "./install.sh --only=login"
        else
            bad "greetd is on but the Tessera login screen isn't set up" "run the installer again"
        fi
    elif [[ -n "$(other_login_manager)" ]]; then
        ok "Login screen: $(other_login_manager | sed 's/@.*//') (choose Hyprland there)"
    elif grep -q -e 'tessera: start Hyprland' -e "$OLD_LINE_MARK: start Hyprland" "$(login_profile)" /dev/null 2>/dev/null; then
        ok "Hyprland starts when you log in on tty1"
    else
        meh "Nothing starts Hyprland at login" "start it with: start-hyprland"
    fi
    # Inside a running Tessera session: the live parts
    if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null; then
        hyprctl tessera-glass ping 2>/dev/null | grep -q tessera-glass && ok "Glass plugin loaded in Hyprland" || meh "The glass plugin isn't loaded in this session" "tessera rebuild --load"
        # (the Rust shell, tessera-ui --standalone, is the shell since it became
        # the default; only the QML one was looked for, so every install said
        # it wasn't running: 19 Nov)
        if pgrep -af '(^|/)(tessera-shell|qs|quickshell) ' | grep -qi -e tessera || pgrep -af '(^|/)tessera-ui .*--standalone' >/dev/null; then
            ok "The Tessera shell is running"
        else
            bad "The Tessera shell isn't running" "tessera repair"
        fi
        local qlog
        qlog=$(timeout 5 qs log -c tessera -t 400 2>/dev/null)
        if grep -q "Failed to load configuration" <<<"$qlog"; then
            bad "The shell reported an error" "$(grep -m1 -A1 'Failed to load' <<<"$qlog" | tail -1)"
        fi
    fi
    # Another setup's programs that start with the session (a bar, a
    # notification or idle daemon, a polkit agent: conflicts.py)
    local unit
    while IFS= read -r unit; do
        [[ -n "$unit" ]] && meh "$unit starts with your session too, and does a job Tessera does" "systemctl --user disable --now $unit"
    done < <(python3 -I "$ROOT/shell/assets/scripts/conflicts.py" units 2>/dev/null)
    if [[ -n "${HYPRLAND_CONFIG:-}" && "$(realpath -m "$HYPRLAND_CONFIG")" != "$(realpath -m "$CONFIG/hypr/hyprland.lua")" ]]; then
        bad "HYPRLAND_CONFIG makes Hyprland read $HYPRLAND_CONFIG, not Tessera's config" "take HYPRLAND_CONFIG out of your shell's or session's settings"
    fi
    shell_health
    printf '\n  %s%d passed%s' "$GRN" "$PASS" "$R"
    (( WARNS > 0 )) && printf ', %s%d to look at%s' "$YEL" "$WARNS" "$R"
    (( FAILS > 0 )) && printf ', %s%d failed%s' "$RED" "$FAILS" "$R"
    printf '\n'
    (( FAILS == 0 ))
}

# ── Run ─────────────────────────────────────────────────────────────────
if [[ $VERIFY_ONLY == 1 ]]; then
    printf '%sTessera check%s\n' "$B" "$R"
    verify
    exit $?
fi

if [[ $ONLY == login ]]; then
    printf '%sTessera login screen%s\n' "$B" "$R"
    VIRT=$(systemd-detect-virt --vm 2>/dev/null || true)
    VIRT=${VIRT:-none}
    OTHER_DM=$(other_login_manager) GREETER=yes
    say "  Settings from $CONFIG/tessera$([[ -n "$OTHER_DM" ]] && echo "; ${OTHER_DM%@*} is turned off (tessera uninstall turns it back on)")"
    ask "Switch to the Tessera login screen?" y || { say "Nothing changed."; exit 0; }
    adopt_old_names
    mkdir -p "$DATA/tessera"
    # (the root helper, which turns the login screen before back on if
    # Tessera's fails at the next start)
    root_helper
    login || die "The login screen couldn't be set up (see above)"
    say "${GRN}Done.${R} Restart to begin at the Tessera login screen."
    exit 0
fi

cat <<EOF

${B}Tessera${R}  A glass desktop for Hyprland

This sets up Tessera on $(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME"):
  • takes a snapshot first, when snapper or Timeshift is set up
  • installs Hyprland, Quickshell and everything Tessera uses (pacman; updates the system)
  • what this computer's hardware is missing, if you like (firmware, drivers)
  • Tessera's features, all in one go: fingerprint and face unlock, Quick Share, the login
    screen, the desktop look and more (only what this computer can use)
  • builds the glass plugin and shaders for this machine
  • installs the shell and its Hyprland config (yours is backed up first)
  • sets up the login screen, services and, if you like, apps and icons
  • checks that everything works
First the questions, then the whole plan; nothing changes until you say start.
EOF
[[ $DRY == 1 || $PLAN_ONLY == 1 ]] && say "${YEL}Nothing will change.${R}"
say ""
decide
show_plan
[[ $PLAN_ONLY == 1 ]] && exit 0
[[ -n "$UI_BLOCKED" ]] && die "tessera-ui can't be built here: $UI_BLOCKED. Nothing changed$([[ "$(uname -m)" == x86_64 ]] && echo " (--ui-source=auto downloads it ready-made)")."
say ""
ask "Start?" y || { say "Nothing changed."; exit 0; }

# The steps, and how much of the bar each one is (the screen's plan:
# packages and the builds take most of the time)
screen_start "Checking your system" 2 "Safety snapshot" 2 "Installing packages" 30 "AUR helper" 3 \
    "Pointer and app style (optional)" 4 "Emoji styles (optional)" 2 "Icon themes (optional)" 2 "For this computer (optional)" 4 \
    "Building Tessera" 34 "Installing Tessera" 5 "Your settings" 1 "Desktop look" 1 \
    "Starting services" 4 "Features" 6 "Login" 6
adopt_old_names
step "Checking your system" preflight
step "Safety snapshot" snapshot optional
step "Installing packages" install_packages
step "AUR helper" install_aur_helper optional
step "Pointer and app style (optional)" aur_extras optional
step "Emoji styles (optional)" emoji_extras optional
step "Icon themes (optional)" icon_themes optional
step "For this computer (optional)" hardware optional
step "Building Tessera" build optional
step "Installing Tessera" install_files
step "Your settings" settings optional
step "Desktop look" desktop_look optional
step "Starting services" services optional
step "Features" features_step optional
step "Login" login optional
screen_stop
printf '\n%s[✓]%s %sChecking the result%s\n' "$BLU" "$R" "$B" "$R"
if [[ $DRY == 1 ]]; then
    note "Skipped in a dry run."
    [[ $SCREEN_WANTED == 1 ]] && note "What each step would run: $LOG"
    exit 0
fi
verify
result=$?
if [[ -n "$OLD_CONFIG" ]]; then
    printf '\n%s\n' "$OLD_CONFIG" | sed 's/^/  /'
fi
if (( ${#FEAT_FAILED[@]} )); then
    printf '\n%sFeatures to finish%s (everything else is set up)\n' "$B" "$R"
    for f in "${FEAT_FAILED[@]}"; do printf '  %s!%s %s\n' "$YEL" "$R" "${f#*:}"; done
fi

printf '\n%s%s%s\n' "$B" "$([[ $result == 0 ]] && echo "Tessera is ready." || echo "Tessera is installed, with problems above.")" "$R"
cat <<EOF
  • Restart to begin$([[ $GREETER_DONE == 1 ]] && echo " at the Tessera login screen" || ([[ -n "$OTHER_DM" ]] && echo ", and pick Hyprland at your login screen" || echo ": log in on tty1 and Hyprland starts")).
  • Super+/ lists the keyboard shortcuts; Super+, opens Settings.
  • The ${B}tessera${R} command: tessera doctor (check), tessera update, tessera rebuild, tessera repair, tessera uninstall.
  • Log: $LOG
EOF
if [[ $result == 0 ]] && ask "Restart now?" n; then
    sudo systemctl reboot
fi
exit $result
