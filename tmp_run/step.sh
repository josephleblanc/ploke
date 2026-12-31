N=$1; mkdir -p tmp_run ~/bin-drops
cargo fmt -p syn_parser -p xtask
cargo build --locked -p xtask > ~/bin-drops/build.log 2>&1 || { grep -A12 "^error" ~/bin-drops/build.log | head -80; exit 1; }
grep -A5 "^warning: unus" ~/bin-drops/build.log
rm -f tmp_run/$N-*
(time TYPES_FILE=tmp_run/$N-hashes.txt target/debug/xtask count-calls . --uses ~/bin-drops/$N-uses.txt) > tmp_run/$N-calls.txt 2>&1
rm -f ~/bin-drops/$N-uses.txt
(time target/debug/xtask compare-rustc --types) > tmp_run/$N-types.txt 2>&1; echo "types exit $?" 
(time target/debug/xtask compare-rustc --bodies) > tmp_run/$N-bodies.txt 2>&1; echo "bodies exit $?"
tail -9 tmp_run/$N-calls.txt | cut -c1-300; tail -8 tmp_run/$N-types.txt; tail -12 tmp_run/$N-bodies.txt
df -h / | tail -1
