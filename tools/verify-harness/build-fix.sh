#!/bin/bash
d=~/tessera-verify/cmp/new; cd $d
echo "[$(date +%T)] build"
CARGO_TARGET_DIR=$HOME/tessera-verify/cmp/target-new nice -n 10 tools/build-native.sh --stage $d/stage --ui >$d/build.log 2>&1; grep -q "error: could not compile" $d/build.log && false || echo "[$(date +%T)] BUILT" || { echo "[$(date +%T)] BUILD FAILED"; tail -30 $d/build.log; }
echo "[$(date +%T)] tests"
cd native/tessera-ui && CARGO_TARGET_DIR=$HOME/tessera-verify/cmp/target-test nice -n 10 cargo test -q -p tessera-core -p tessera-menubar -p tessera-notifications -p tessera-network -p tessera-settings -p tessera-screentools 2>&1 | grep -E 'test result|FAILED|panicked|error(\[|:)' | head -40
echo FIX-DONE
