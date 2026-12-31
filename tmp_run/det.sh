cargo build --locked -p xtask 2>&1 | grep -E "^error" -A9
for i in 1 2 3 4 5 6 7 8; do target/debug/xtask compare-rustc --bodies petgraph-0.8.3 > ~/bin-drops/pb$i.txt 2>&1 & [ $((i%2)) = 0 ] && wait; done; grep -h "same .* in a list" ~/bin-drops/pb?.txt | cut -c1-90
