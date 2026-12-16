#!/bin/bash
# builds old then new, one at a time
for n in old new; do
  d=~/tessera-verify/cmp/$n; cd $d || exit 1
  echo "[$(date +%T)] $n: glass plugin"; make -s -C hypr/plugin/tessera-glass >$d/plugin.log 2>&1 || echo "$n PLUGIN FAILED"
  echo "[$(date +%T)] $n: tessera-ui"
  CARGO_TARGET_DIR=$HOME/tessera-verify/cmp/target-$n nice -n 10 tools/build-native.sh --stage $d/stage --ui >$d/build.log 2>&1 && echo "[$(date +%T)] $n BUILT" || echo "[$(date +%T)] $n BUILD FAILED"
done
echo ALL-DONE
