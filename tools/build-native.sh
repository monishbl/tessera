#!/usr/bin/env bash
# Tessera's Rust programs, where the shell starts them from
# ($XDG_DATA_HOME/tessera/bin): tessera-events (native/tessera-events), the
# one process that follows the system for the shell (logind, udev, sound,
# network, badges…), and tessera-ui (native/tessera-ui), the interface in
# Rust. Without them the shell runs its older watchers and draws everything
# in QML.
#
# How they get there is Settings' rust.uiSource, through one entry point
# (tools/native-install.py, which the updater uses too; docs/releases.md):
#   auto        (the default) the signed ready-made build for this exact
#               version, for this processor; built here when there's none
#               (your own edits, no network, a version not built yet)
#   build       built here, for this processor's level (x86-64-v3 or generic)
#   buildTuned  built here, for this processor only (-C target-cpu=native)
#
#   tools/build-native.sh [--ui]   as rust.uiSource says (--ui: when built
#                                  here, tessera-ui too, even before Settings
#                                  uses it; it takes several minutes)
#   tools/build-native.sh --build  build here, for this processor's level
#   tools/build-native.sh --tuned  build here, for this processor only
#   tools/build-native.sh --stage DIR [--tuned] [--ui]
#       native-install.py's builder: builds and copies the programs into DIR
#       (installs nothing). Needs rust (cargo); crates come from crates.io, at
#       the versions in Cargo.lock.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ "${1:-}" == --stage ]]; then
    STAGE="${2:?--stage needs a folder}"
    shift 2
    TUNED=0 UI=0
    for a in "$@"; do
        case "$a" in
            --tuned) TUNED=1 ;;
            --ui) UI=1 ;;
        esac
    done
    command -v cargo >/dev/null || {
        echo "cargo not found. On Arch it comes with the rust package."
        exit 1
    }
    # rustup with no toolchain chosen (as Arch's package leaves it), or one
    # too old for this version (native-install.py's second try sets
    # TESSERA_RUST_UPDATE): the newest stable, for this build only; which
    # one is your default isn't changed (23 Dec: the update just failed)
    if command -v rustup >/dev/null && { [[ "${TESSERA_RUST_UPDATE:-}" == 1 ]] || ! cargo --version >/dev/null 2>&1; }; then
        echo "Getting the Rust compiler (rustup, stable)"
        rustup toolchain install stable --profile minimal --no-self-update || {
            echo "error: rustup couldn't get the Rust compiler. Check the connection, or run: rustup default stable"
            exit 1
        }
        export RUSTUP_TOOLCHAIN=stable
    fi
    # Where cargo works: TESSERA_CARGO_TARGET (native-install.py: the build
    # cache, one folder per variant, outside the checkout, kept between
    # updates), else each crate's own target folder. The profile:
    # TESSERA_CARGO_PROFILE ("local": thin LTO, minutes instead of the
    # release profile's long link) when the crate has it, else release.
    # Tuned builds get their own target folder, so switching back and forth
    # doesn't rebuild everything each time
    sfx=""
    if [[ $TUNED == 1 ]]; then
        export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-cpu=native"
        sfx="/tuned"
    fi
    profile_of() { # crate dir -> the profile to build with
        local p="${TESSERA_CARGO_PROFILE:-release}"
        [[ $p == release ]] || grep -q "^\[profile\.$p\]" "$1/Cargo.toml" || p=release
        echo "$p"
    }
    target_of() { # crate dir -> its target folder
        if [[ -n "${TESSERA_CARGO_TARGET:-}" ]]; then echo "$TESSERA_CARGO_TARGET"; else echo "$1/target$sfx"; fi
    }
    mkdir -p "$STAGE"
    # Each build through tools/build-progress.py: how far it is, the crate
    # it's on, the time (and how long is left, after a first build), live;
    # $XDG_STATE_HOME/tessera/build-progress.json and build.log for the
    # installer and Software Update. Plain cargo when python3 isn't there.
    # Gentle (22 Nov: an update's build made the laptop stutter for its
    # whole length): the desktop comes first. Its own cgroup gets CPU only
    # when nothing else wants it (CPUWeight=idle) and the disk last; past
    # 55% of the memory it's slowed and reclaimed, not your apps; half the
    # cores (and no more than one job per 3 GB), lowest nice and idle I/O
    # where there's no systemd. Longer on a busy machine, smooth while it
    # runs. TESSERA_BUILD_GENTLE=0: all of it, full speed.
    gentle=()
    if [[ "${TESSERA_BUILD_GENTLE:-1}" != 0 ]]; then
        cores=$(nproc 2>/dev/null || echo 2)
        mem_kb=$(awk '/^MemTotal:/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)
        jobs=$(( cores / 2 ))
        (( mem_kb > 0 && jobs > mem_kb / 3145728 )) && jobs=$(( mem_kb / 3145728 ))
        (( jobs >= 1 )) || jobs=1
        # (native-install.py's second try after running out of memory)
        [[ "${TESSERA_BUILD_JOBS:-}" =~ ^[1-9][0-9]*$ ]] && jobs="$TESSERA_BUILD_JOBS"
        export CARGO_BUILD_JOBS="$jobs"
        if [[ -n "${XDG_RUNTIME_DIR:-}" ]] && command -v systemd-run >/dev/null \
            && systemd-run --user --scope --quiet --collect -p CPUWeight=idle true >/dev/null 2>&1; then
            gentle=(systemd-run --user --scope --quiet --collect -p CPUWeight=idle -p IOWeight=1)
            (( mem_kb > 0 )) && gentle+=(-p "MemoryHigh=$(( mem_kb * 55 / 100 ))K")
        fi
        gentle+=(nice -n 19)
        command -v ionice >/dev/null && gentle+=(ionice -c 3)
    fi
    cargo_build() { # label title final cargo-args…
        local label="$1" title="$2" final="$3"
        shift 3
        if command -v python3 >/dev/null && [[ -f "$ROOT/tools/build-progress.py" ]]; then
            "${gentle[@]}" python3 -I "$ROOT/tools/build-progress.py" cargo --label "$label" --title "$title" --final "$final" -- cargo build "$@"
        else
            "${gentle[@]}" cargo build --quiet "$@"
        fi
    }
    CRATE="$ROOT/native/tessera-events"
    P=$(profile_of "$CRATE") T=$(target_of "$CRATE")
    cargo_build tessera-events tessera-events tessera-events --profile "$P" --locked --manifest-path "$CRATE/Cargo.toml" --target-dir "$T"
    cp "$T/$P/tessera-events" "$STAGE/tessera-events"
    [[ $UI == 1 ]] || exit 0
    # tessera-ui: its first build takes several minutes (Slint, link-time
    # optimisation). A failed one still installs tessera-events
    UI_CRATE="$ROOT/native/tessera-ui"
    P=$(profile_of "$UI_CRATE") T=$(target_of "$UI_CRATE")
    if cargo_build tessera-ui "the shell" tessera-ui --profile "$P" --locked --manifest-path "$UI_CRATE/Cargo.toml" --target-dir "$T" --bin tessera-ui; then
        cp "$T/$P/tessera-ui" "$STAGE/tessera-ui"
    else
        # (nothing after it: build-progress.json keeps why, which
        # native-install.py reads to say it and to try again)
        echo "tessera-ui didn't build"
        exit 0
    fi
    # tessera-web (Tessera's quick-look browser, native/tessera-ui/web): with
    # tessera-ui when WebKitGTK 6 is there to build against; optional, so one
    # that doesn't build never stops the rest (native-install.py's OPTIONAL).
    # Without it links open in your browser.
    if pkg-config --exists webkitgtk-6.0 2>/dev/null; then
        if cargo_build tessera-web "the quick-look browser" tessera-web --profile "$P" --locked --manifest-path "$UI_CRATE/Cargo.toml" --target-dir "$T" -p tessera-web --bin tessera-web; then
            cp "$T/$P/tessera-web" "$STAGE/tessera-web"
        else
            echo "tessera-web didn't build (links open in your browser)"
        fi
    else
        echo "tessera-web skipped: webkitgtk-6.0 isn't installed (links open in your browser)"
    fi
    exit 0
fi
# (folders under Tessera's old name move over first, never both: migrate-names.py)
python3 -I "$ROOT/shell/assets/scripts/migrate-names.py" --no-checkout || true
args=()
for a in "$@"; do
    case "$a" in
        --build) args+=(--mode build) ;;
        --tuned) args+=(--mode buildTuned) ;;
        --source=auto|--source=build|--source=buildTuned) args+=(--mode "${a#*=}") ;;
        --ui) args+=(--ui) ;;
        *) echo "Unknown option: $a (see the top of $0)"; exit 2 ;;
    esac
done
exec python3 -I "$ROOT/tools/native-install.py" install "${args[@]}"
