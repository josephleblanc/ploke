K=~/bin-drops
cargo build --release --locked -p xtask 2>&1 | grep -A9 "^error"; cp target/release/xtask $K/xtask-after
rm -rf $K/keep; mkdir -p $K/keep/crates; cp -r crates/ingest/syn_parser/src $K/keep/crates/src; cp -r xtask $K/keep/xtask
patch -s -p1 < tmp_run/before.patch; cp $K/keep/xtask/src/read_packages.rs xtask/src/; cp $K/keep/xtask/src/read_packages/*.rs xtask/src/read_packages/
cargo build --release --locked -p xtask 2>&1 | grep -A9 "^error"; cp target/release/xtask $K/xtask-before
rm -rf crates/ingest/syn_parser/src xtask; cp -r $K/keep/crates/src crates/ingest/syn_parser/src; cp -r $K/keep/xtask xtask
rm -rf ~/packages; $K/xtask-before read-packages --full --out ~/packages/before > $K/before.txt 2>&1; tail -1 $K/before.txt | cut -c1-300
$K/xtask-after read-packages --full --out ~/packages/after --against ~/packages/before > $K/after.txt 2>&1; echo "exit $?"; tail -11 $K/after.txt | cut -c1-260
du -sh ~/packages; df -h / | tail -1; perl tmp_run/gone.pl > tmp_run/gone-full.txt; grep -v " .*:" tmp_run/gone-full.txt | head -60
for i in 1 2; do for n in before after; do bash -c "time $K/xtask-$n count-calls ." > $K/round 2>&1 & P=$!; M=0; while kill -0 $P 2>/dev/null; do for q in $(pgrep -f "xtask-$n count-calls"); do m=$(grep VmHWM /proc/$q/status 2>/dev/null | tr -dc 0-9); [ "${m:-0}" -gt $M ] && M=$m; done; sleep 0.3; done; echo "$n $(grep 'real\|user' $K/round | tr '\n' ' ') peak $((M/1024)) MB"; done; done
