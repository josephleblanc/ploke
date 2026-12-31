# the judges, two at a time: five.sh <name>
N=$1; X=target/debug/xtask
cargo build --locked -p xtask 2>&1 | grep -A9 "^error" && exit 1
$X compare-rustc --types > tmp_run/$N-types.txt 2>&1 & $X compare-rustc --bodies > tmp_run/$N-bodies.txt 2>&1 & wait
$X compare-rustc --impls > tmp_run/$N-impls.txt 2>&1; echo "impls $?"
$X compare-rustc --methods > tmp_run/$N-methods.txt 2>&1; echo "methods $?"
$X count-calls . > tmp_run/$N-calls.txt 2>&1 ; echo "calls $?"
bash tmp_run/sum.sh $N; for f in impls methods; do echo "== $f"; tail -5 tmp_run/$N-$f.txt | cut -c1-400; done
