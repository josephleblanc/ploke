D=~/bin-drops; nproc
run() { DUMP=filter_map RAYON_NUM_THREADS=$1 $D/sf-new $D/pgw x 2>/dev/null > $D/dd-$1-$2.txt; }
for i in $(seq 1 24); do run 1 $i & run 4 $i & [ $((i%3)) = 0 ] && wait; done; wait
for t in 1 4; do md5sum $D/dd-$t-*.txt | cut -d' ' -f1 | sort | uniq -c; done
