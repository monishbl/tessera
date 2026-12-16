#!/bin/bash
# waits for both builds, then captures old (arenas 6,7) and new (arenas 8,9) at once
C=~/tessera-verify/cmp
until grep -q ALL-DONE $C/build-status.log; do sleep 20; done
grep -q FAILED $C/build-status.log && { echo "BUILD FAILED"; exit 1; }
export TESSERA_SANDBOX_RENDER_NODE=/dev/dri/renderD128 TESSERA_NO_BOX=1 TV_USERCFG=$C/config.json
mkdir -p $C/empty/qml
for n in old new; do
  bin=$(find $C/$n/stage -name tessera-ui -type f -perm -u+x | head -1); echo "$n bin: $bin"
  [[ $n == old ]] && ar=6 || ar=8
  (cd $C/$n && tools/visual-compare.sh --bin "$bin" --qml-ref $C/$n --reuse-qml $C/empty --sets 1 --rust-arenas $ar --out $C/shots-$n --wall $C/wall.jpg > $C/capture-$n.log 2>&1; echo "[$(date +%T)] $n captured") &
  sleep 30
done
wait
for n in old new; do (cd $C/$n && tools/visual-compare.sh --bin "$(find $C/$n/stage -name tessera-ui -type f -perm -u+x | head -1)" --qml-ref $C/$n --reuse-qml $C/empty --sets 1 --rust-arenas $([[ $n == old ]] && echo 6 || echo 8) --out $C/shots-$n --wall $C/wall.jpg --fill >> $C/capture-$n.log 2>&1) & done; wait
rm -rf $C/report; mkdir -p $C/report/qml $C/report/rust
cp $C/shots-old/rust/*.png $C/report/qml/; cp $C/shots-new/rust/*.png $C/report/rust/; cp $C/wall.jpg $C/report/
python3 -I $C/new/tools/visual-report.py $C/report $C/new/tools/visual-scenes.txt
echo CAPTURE-DONE
