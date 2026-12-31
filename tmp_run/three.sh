# all three comparisons at the same time: three.sh <name>
N=$1
cargo build --locked -p xtask > ~/bin-drops/build.log 2>&1 || { grep -A12 "^error" ~/bin-drops/build.log | head -60; exit 1; }
rm -f tmp_run/$N-*
(time target/debug/xtask count-calls .) > tmp_run/$N-calls.txt 2>&1 &
(time target/debug/xtask compare-rustc --types) > tmp_run/$N-types.txt 2>&1 &
wait %2; echo "types exit $?"
(time target/debug/xtask compare-rustc --bodies) > tmp_run/$N-bodies.txt 2>&1; echo "bodies exit $?"
wait; echo "calls done"
tail -7 tmp_run/$N-types.txt; df -h / | tail -1
