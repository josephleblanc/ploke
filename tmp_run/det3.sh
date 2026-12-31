D=~/bin-drops; cargo build --locked -p syn_parser --example show_faults 2>&1 | grep -E "^error" -A9; cp target/debug/examples/show_faults $D/sf-new
rm -f $D/dd-*; run() { DUMP=filter_map RAYON_NUM_THREADS=$1 $D/sf-new $D/pgw x 2>/dev/null > $D/dd-$1-$2.txt; }
run 1 1 & run 1 2 & wait; for i in $(seq 1 18); do run 4 $i & [ $((i%3)) = 0 ] && wait; done; wait
for t in 1 4; do md5sum $D/dd-$t-*.txt | cut -d' ' -f1 | sort | uniq -c; done
