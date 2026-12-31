# usage: check-step.sh <name>
N=$1; mkdir -p tmp_run ~/bin-drops
cargo build --locked -p xtask > ~/bin-drops/build.log 2>&1 && cargo build --locked --release -p syn_parser --example type_memory >> ~/bin-drops/build.log 2>&1 || { grep -A12 "^error" ~/bin-drops/build.log | head -80; exit 1; }
rm -f tmp_run/$N-*
(time TYPES_FILE=tmp_run/$N-hashes.txt target/debug/xtask count-calls . --uses ~/bin-drops/$N-uses.txt) > tmp_run/$N-calls.txt 2>&1
md5sum < ~/bin-drops/$N-uses.txt > tmp_run/$N-uses.md5
(time target/debug/xtask compare-rustc --types) > tmp_run/$N-types.txt 2>&1; echo "types exit $?" 
(time target/debug/xtask compare-rustc --bodies) > tmp_run/$N-bodies.txt 2>&1
target/release/examples/type_memory . > tmp_run/$N-memory.txt 2>&1
tail -3 tmp_run/$N-memory.txt; df -h / | tail -1
