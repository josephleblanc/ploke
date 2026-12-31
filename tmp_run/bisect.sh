W=$PWD; K=~/bin-drops; rm -rf ~/r62 ~/rb; mkdir -p ~/r62; tar xzf tmp_run/62bce99f9.tar.gz -C ~/r62; ln -s $W/target ~/r62/target
which perf
for h in 6701707fa d83067291 6b515ac8a fff6d7afe c747b77c9; do
  rm -rf ~/rb; cp -r ~/r62 ~/rb; rm ~/rb/target; cd ~/rb; patch -s -p1 -E < $W/tmp_run/p-$h.patch || echo "patch $h"
  CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/y-$h
  cd ~/r62; bash $W/tmp_run/mem.sh $K/y-$h /dev/shm/y-$h .
done
bash $W/tmp_run/mem.sh $K/x-62 /dev/shm/y-62 .; df -h / | tail -1
