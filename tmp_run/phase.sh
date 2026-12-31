W=$PWD; K=~/bin-drops; rm -f $K/y-*
rm -rf ~/rb; mkdir ~/rb; tar xzf tmp_run/d79691885.tar.gz -C ~/rb; cp tmp_run/cc-r79.rs ~/rb/xtask/src/count_calls.rs
cd ~/rb; CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/p-d7
rm ~/r62/target; rm -rf ~/rb; cp -r ~/r62 ~/rb; ln -s $W/target ~/r62/target; cp $W/tmp_run/cc-r62.rs ~/rb/xtask/src/count_calls.rs
cd ~/rb; CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/p-62
cd ~/r62; for n in d7 62; do echo "== $n"; bash $W/tmp_run/mem.sh $K/p-$n /dev/shm/p-$n .; grep PHASE /dev/shm/p-$n; RAYON_NUM_THREADS=1 bash $W/tmp_run/mem.sh $K/p-$n /dev/shm/p1-$n .;  done
