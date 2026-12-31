N=$1; shift
cargo build --locked -p xtask > ~/bin-drops/build.log 2>&1 || { grep -A12 "^error" ~/bin-drops/build.log | head -80; exit 1; }
(time timeout 900 target/debug/xtask compare-rustc --types "$@") > tmp_run/$N-types.txt 2>&1; echo "types exit $?"
