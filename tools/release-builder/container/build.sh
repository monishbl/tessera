#!/bin/bash
# Builds one exact commit in a container, on the build machine (24 Dec).
#   build.sh <commit> [build|test|image]    BASE holds repo.git (pushed to over ssh), and what this makes:
#   src/ (a clean checkout), cargo/ and target/ (kept, so the next build is short), out/<commit>/
# It never signs and never publishes. Limits (the machine's own work comes first):
#   TESSERA_CPUS (12)  TESSERA_MEM (12g)  one build at a time
set -euo pipefail
BASE=${TESSERA_BUILDER:-$HOME/tessera-builder} C=${1:?commit} WHAT=${2:-build} IMG=tessera-builder:latest
HERE=$(dirname "$(realpath "$0")") CPUS=${TESSERA_CPUS:-12} MEM=${TESSERA_MEM:-12g}
cd "$BASE"; exec 9>lock; flock 9
if [[ $WHAT == image ]]; then
    exec docker build --pull --cpu-period 100000 --cpu-quota $((CPUS * 100000)) --memory 8g -t $IMG - < "$HERE/Dockerfile"
fi
C=$(git -C repo.git rev-parse --verify "$C^{commit}")
mkdir -p cargo ctarget "out/$C"
[[ -e csrc/.git ]] || git clone -q --shared repo.git csrc
git -C csrc fetch -q origin "+refs/heads/*:refs/remotes/origin/*"
# (exactly the commit: nothing left over from the last one)
git -C csrc checkout -q --force --detach "$C"; git -C csrc clean -qfdx
run() { # name command: no privileges, only these folders
    docker run --rm --name "tessera-$1" --cpus "$CPUS" --cpu-shares 256 --memory "$MEM" --memory-swap "$MEM" --pids-limit 4096 \
        --cap-drop ALL --security-opt no-new-privileges -v "$PWD/csrc:/src" -v "$PWD/repo.git:$PWD/repo.git:ro" -v "$PWD/cargo:/cargo" \
        -v "$PWD/ctarget:/target" -v "$PWD/out/$C:/out" -e CARGO_HOME=/cargo -e CARGO_BUILD_JOBS="$CPUS" -e RUSTFLAGS="-C target-cpu=x86-64-v3" \
        -e TESSERA_BUILD_GENTLE=0 -e TESSERA_CARGO_PROFILE="${TESSERA_PROFILE:-local}" -e TESSERA_BUILD_VARIANT=x86-64-v3 -e TESSERA_BUILD_KIND=local \
        -e TESSERA_BUILD_CHANNEL="${TESSERA_CHANNEL:-beta}" -e TESSERA_BUILD_COMMIT="$C" -e TESSERA_CARGO_TARGET=/target -e CARGO_TARGET_DIR=/target \
        $IMG bash -c "$2"
}
t0=$SECONDS
case $WHAT in
build)
    run build 'tools/build-native.sh --stage /out --ui && make -s -C hypr/plugin/tessera-glass && cp hypr/plugin/tessera-glass/tessera-glass.so /out/ &&
        { pacman -Q hyprland hyprgraphics glibc webkitgtk-6.0 rust; /out/tessera-ui --version; } > /out/built-with.txt'
    (cd "out/$C" && sha256sum tessera-* > SHA256SUMS && cat built-with.txt SHA256SUMS) ;;
test) run test 'cd native/tessera-ui && cargo test --workspace --locked --no-fail-fast' ;;
*) echo "build, test or image"; exit 2 ;;
esac
echo "$WHAT ${C:0:8}: $((SECONDS - t0)) s"
