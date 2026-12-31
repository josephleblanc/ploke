W=$PWD; K=~/bin-drops; cargo fmt -p xtask -- --check | head -20
for p in "62bce99f9 r62 62" "d79691885 r79 d7"; do set -- $p
  rm -rf ~/rb; mkdir ~/rb; tar xzf tmp_run/$1.tar.gz -C ~/rb; cp tmp_run/cn-$2.rs ~/rb/xtask/src/count_calls.rs || exit 1; cd ~/rb
  CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/c-$3
  cd ~/r62; bash $W/tmp_run/mem.sh $K/c-$3 $W/tmp_run/rnd/cn-$3 .; sed -n 1,5p $W/tmp_run/rnd/cn-$3; cd $W
done
rm -rf ~/rb; cd ~/r62; ls ~/.cache/ploke/std ~/std-folder; cat ~/std-folder | head -3
