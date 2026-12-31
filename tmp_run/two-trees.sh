W=$PWD; K=~/bin-drops
for h in 62bce99f9 d79691885; do n=${h:0:2}; rm -rf ~/r$n; mkdir -p ~/r$n; tar xzf tmp_run/$h.tar.gz -C ~/r$n
  cd ~/r$n
  for f in "" f; do
    [ "$f" = f ] && { cp xtask/src/count_calls.rs ~/keep-cc.rs; perl $W/tmp_run/faultpatch.pl < ~/keep-cc.rs > xtask/src/count_calls.rs; }
    CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/x-$n$f; ls -la $K/x-$n$f
  done
  cp ~/keep-cc.rs xtask/src/count_calls.rs; cd $W; df -h / | tail -1
done
