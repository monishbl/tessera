#!/bin/bash
# one.sh <old|new> <glob> [outdir]: capture matching scenes on that side
C=~/tessera-verify/cmp; n=$1; g=$2; out=${3:-$C/one-nv-$n}
export TESSERA_SANDBOX_RENDER_NODE=/dev/dri/renderD129 TESSERA_NO_BOX=1 TV_USERCFG=$C/config.json
[[ $n == old ]] && ar=6 || ar=8
bin=$(find $C/$n/stage -name tessera-ui -type f -perm -u+x | head -1)
cd $C/$n && tools/visual-compare.sh --bin "$bin" --qml-ref $C/$n --reuse-qml $C/empty --sets 1 --rust-arenas $ar --out $out --wall $C/wall.jpg --only "$g" 2>&1 | tail -5
