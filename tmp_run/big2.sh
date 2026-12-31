# big2.sh <name>: as big.sh, and ploke with the record of std
n=$1; W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops
bash tmp_run/big.sh $n
(cd ~/r62 && $K/c-$n make-std-record > $O/mk-$n 2>&1; $K/c-$n with-std count-calls . --uses /dev/shm/uses-$n-std > $O/cs-$n 2>&1); sed -n 1,5p $O/cs-$n; tail -3 $O/mk-$n
