#!/bin/bash
# versus.sh <rounds> <bin name>... : ploke with one and four threads, and rust-analyzer, by turns.
r=$1; shift
ra="rust-analyzer analysis-stats --no-sysroot --no-test --skip-lowering --skip-inference --skip-mir-stats --skip-data-layout --skip-const-eval --disable-build-scripts --disable-proc-macros"
for p in semver-1.0.27 syn-2.0.100 tokio-1.52.3; do
  for i in $(seq $r); do
    for b in "$@"; do for t in 1 4; do
      echo "$p $b t$t $(RAYON_NUM_THREADS=$t ~/pace-bin/$b time ~/pace-in/$p 1 | tr '\n' ' ')"
    done; done
    [ -n "$NORA" ] || { $ra ~/pace-in/$p > ~/ra.log 2>&1; [ $i = 1 ] && cat ~/ra.log; echo "$p ra $(grep -E 'Item Tree|Database|Total|Collection|metadata' ~/ra.log | tr '\n' ' ')"; }
  done
done
