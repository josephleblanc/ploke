cargo build --locked -p xtask 2>&1 | grep -A9 "^error"
(time target/debug/xtask compare-rustc --bodies) > tmp_run/$1-bodies.txt 2>&1; echo "bodies exit $?"
