K=~/bin-drops
for i in 1 2 3 4 5; do for n in old new; do /usr/bin/env bash -c "time $K/$n ." > $K/round 2>&1; echo "$n $(grep '^all' $K/round | cut -d'|' -f2) user $(grep '^user' $K/round)"; done; done
cargo build --release --locked -p xtask 2>&1 | grep -A9 "^error"; cp target/release/xtask $K/xtask-after
rm -rf $K/keep; mkdir -p $K/keep/crates; cp -r crates/ingest/syn_parser/src $K/keep/crates/src; cp -r xtask $K/keep/xtask
patch -s -p1 < tmp_run/before.patch; cargo build --release --locked -p xtask 2>&1 | grep -A9 "^error"; cp target/release/xtask $K/xtask-before
rm -rf crates/ingest/syn_parser/src xtask; cp -r $K/keep/crates/src crates/ingest/syn_parser/src; cp -r $K/keep/xtask xtask
cmp $K/xtask-before $K/xtask-after | head -1; df -h / | tail -1
rm -rf ~/packages; $K/xtask-before read-packages --out ~/packages/before > $K/before.txt 2>&1; tail -4 $K/before.txt | cut -c1-400
$K/xtask-after read-packages --out ~/packages/after --against ~/packages/before > $K/after.txt 2>&1; echo "exit $?"; cp $K/after.txt tmp_run/packages-after.txt; tail -60 $K/after.txt | cut -c1-260
