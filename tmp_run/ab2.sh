W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops
export PLOKE_XTASK_STD=$HOME/.cache/ploke/std
for b in in2 af; do (cd ~/r62; $K/c-$b make-std-record | tail -1; for i in 1 2; do bash $W/tmp_run/mem.sh $K/c-$b $O/cs-$b . --uses /dev/shm/us-$b; done); sed -n 1,5p $O/cs-$b; done
perl tmp_run/moved.pl /dev/shm/us-af /dev/shm/us-in2 | cut -c1-260 | head -30
cp /dev/shm/us-in2 /dev/shm/us-af ~/ 2>/dev/null
bash tmp_run/tt.sh
